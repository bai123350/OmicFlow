//! Project only the active task. ModelContext trims optional dialogue later,
//! so adding history cannot reduce the number of records in this projection.
use super::*;
use crate::research::byte_prefix;

const SOURCE_BYTES: usize = 6144;

impl Window {
    fn summary_in_scope(
        &self,
        chat: &Conversation,
        turn: &ChatTurn,
        project: Option<&str>,
    ) -> bool {
        if turn.action != Action::Research || turn.mode != "model" {
            return false;
        }
        let binding = turn
            .request_id
            .as_deref()
            .and_then(|id| chat.review_binding(id))
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        matches!(
            binding.as_ref().and_then(Value::as_array).map(Vec::as_slice),
            Some([tag, p, origin, _, _])
                if tag == "literature-summary" && *p == json!(project) && *origin == self.origin
        )
    }

    /// Rank only records already authorized for this selection. A direction
    /// ordinal is a hint for the title window, never a source ID or a filter.
    fn prioritize_directions(&mut self, text: &str) {
        let Some(task) = &self.task else { return };
        let ordinals = crate::research::numbers::counts(text)
            .into_iter()
            .filter(|(start, end, _)| {
                let tail = text[*end..]
                    .trim_start()
                    .trim_start_matches('个')
                    .trim_start();
                text[..*start].trim_end().ends_with('第')
                    && ["方向", "研究方向", "主题"]
                        .iter()
                        .any(|label| tail.starts_with(label))
            })
            .collect::<Vec<_>>();
        let mut ranks = std::collections::HashMap::new();
        for (i, group) in task.groups.iter().enumerate() {
            let label = group.label.trim().to_ascii_lowercase();
            let named = text.find(&label).filter(|_| !label.is_empty());
            let ordinal = ordinals.iter().find(|(_, _, n)| *n == i + 1).map(|v| v.0);
            let Some(position) = named.into_iter().chain(ordinal).min() else {
                continue;
            };
            // When comparing directions, expose one title from each before
            // admitting another from the same direction.
            for (rank, id) in group.ids.iter().enumerate() {
                let key = (rank, position);
                let entry = ranks.entry(*id).or_insert(key);
                *entry = (*entry).min(key);
            }
        }
        if !ranks.is_empty() {
            self.records.sort_by_key(|r| {
                ranks
                    .get(&r.id)
                    .copied()
                    .unwrap_or((usize::MAX, usize::MAX))
            });
        }
    }

    pub(super) fn project(
        &mut self,
        chat: &Conversation,
        project: Option<&str>,
        limit: Option<u32>,
        text: &str,
    ) -> Option<Value> {
        let count = self.records.len();
        let mut fields = json!({
            "count": count, "kind": if self.datasets {"datasets"} else {"references"},
            "records": []
        });
        if self.awaiting_clarification {
            fields["awaiting_clarification"] = true.into();
        }
        if let Some(task) = &self.task {
            let directions: Vec<_> = task
                .groups
                .iter()
                .map(|group| {
                    let mut direction =
                        json!({"topic":group.label,"count":group.ids.len(),"visible_ids":[]});
                    if let Some(target) = group.minimum {
                        direction["minimum"] = target.into();
                    }
                    direction
                })
                .collect();
            fields["dataset_task"] = json!({
                "directions":directions,"minimum":task.minimum,"per_topic":task.per_topic,
                "status":self.status
            });
            if let Some(id) = task
                .repository
                .as_deref()
                .filter(|id| datasets::SOURCES.iter().any(|s| s.id == *id))
            {
                fields["dataset_task"]["repository"] = id.into();
            }
        }
        let mut remaining = SOURCE_BYTES.checked_sub(fields.to_string().len())?;
        if count == 0 {
            return self.task.as_ref().map(|_| fields);
        }
        self.prioritize_directions(text);
        let mut visible = Vec::new();
        for row in self.records.iter().take(limit.unwrap_or(u32::MAX) as usize) {
            let title = byte_prefix(&row.title, 1024);
            let mut item = json!({"id":row.id,"title":title});
            if self.datasets {
                item["link_kind"] = if row
                    .urls
                    .iter()
                    .any(|u| datasets::geo::accession(u).is_some())
                {
                    "geo"
                } else if row.urls.iter().all(|u| u.starts_with("https://doi.org/")) {
                    "doi"
                } else {
                    "repository"
                }
                .into();
            }
            if title.len() < row.title.len() {
                item["title_truncated"] = true.into();
            }
            let groups = self
                .task
                .iter()
                .flat_map(|t| &t.groups)
                .enumerate()
                .filter_map(|(i, g)| g.ids.contains(&row.id).then_some(i))
                .collect::<Vec<_>>();
            let bytes = item.to_string().len() + 1 + groups.len() * (row.id.to_string().len() + 1);
            let Some(left) = remaining.checked_sub(bytes) else {
                break;
            };
            remaining = left;
            for i in groups {
                fields["dataset_task"]["directions"][i]["visible_ids"]
                    .as_array_mut()?
                    .push(row.id.into());
            }
            visible.push(item);
        }
        if visible.is_empty() {
            return None;
        }
        self.records.truncate(visible.len());
        // Present the admitted subset in receipt order, keeping IDs stable.
        self.records.sort_by_key(|row| row.id);
        visible.sort_by_key(|row| row["id"].as_u64());
        fields["records"] = visible.into();
        let same_selection = chat
            .research_focus()
            .is_none_or(|f| f.origin == self.origin && f.selection == self.selection);
        if same_selection && self.records.len() == count {
            if let Some((turn, message)) = chat
                .source_discussion(crate::session_context::dialogue())
                .filter(|(t, _)| {
                    t.agent_run.is_some()
                        && (replay_in_project(chat, t, project)
                            || self.summary_in_scope(chat, t, project))
                })
            {
                let discussion = json!({
                    "question":byte_prefix(&turn.user,480),
                    "reply":byte_prefix(message,1600)
                });
                if discussion.to_string().len() + 16 <= remaining {
                    fields["discussion"] = discussion;
                }
            }
        }
        Some(fields)
    }
}
