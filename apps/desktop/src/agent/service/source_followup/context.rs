//! Project only the active task. ModelContext trims optional dialogue later,
//! so adding history cannot reduce the number of records in this projection.
use super::*;
use crate::research::byte_prefix;

const SOURCE_BYTES: usize = 6144;

impl Window {
    pub(super) fn project(
        &mut self,
        chat: &Conversation,
        project: Option<&str>,
        limit: Option<u32>,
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
                "directions":directions,"minimum":task.minimum,"per_topic":task.per_topic
            });
        }
        let mut remaining = SOURCE_BYTES.saturating_sub(fields.to_string().len());
        let mut visible = Vec::new();
        for row in self.records.iter().take(limit.unwrap_or(u32::MAX) as usize) {
            let title = byte_prefix(&row.title, 1024);
            let mut item = json!({"id":row.id,"title":title});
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
        fields["records"] = visible.into();
        let same_selection = chat
            .research_focus()
            .is_none_or(|f| f.origin == self.origin && f.selection == self.selection);
        if same_selection && self.records.len() == count {
            if let Some((turn, message)) = chat
                .history()
                .last()
                .filter(|t| replay_in_project(chat, t, project) && t.agent_run.is_some())
                .zip(chat.source_discussion())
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
