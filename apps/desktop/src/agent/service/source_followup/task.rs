//! One resolver for discussion, replay, explanation, summary and continuation.
//! A cursor never grants ownership: re-check the bound receipt on every read.
use super::*;
use kagent_core::chat::Action;
use std::borrow::Cow;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Kind {
    #[default]
    Any,
    Datasets,
    Papers,
}

impl Kind {
    pub(super) fn from_question(text: &str) -> Self {
        if text.contains("数据集") || text.contains("dataset") {
            Self::Datasets
        } else if ["论文", "文章", "书目", "文献", "paper", "article"]
            .iter()
            .any(|word| text.contains(word))
            || text.match_indices('第').any(|(start, _)| {
                // 第 2 篇 identifies a paper even when the active list is datasets.
                selection::group(&text[start..])
                    .is_some_and(|(_, tail)| text[start..text.len() - tail.len()].contains('篇'))
            })
        {
            Self::Papers
        } else {
            Self::Any
        }
    }

    fn accepts(self, turn: &ChatTurn) -> bool {
        match self {
            Self::Any => true,
            Self::Datasets => dataset_search(turn),
            Self::Papers => !dataset_search(turn),
        }
    }

    pub(super) fn lookup(self, text: &str) -> Lookup {
        Lookup {
            kind: self,
            joint_only: false,
            include_reads: false,
            historical: [
                "之前",
                "前面的",
                "原始检索结果",
                "原始清单",
                "最初的检索结果",
                "原来的检索结果",
                "previous",
            ]
            .iter()
            .any(|term| text.contains(term)),
        }
    }
}

#[derive(Default)]
pub(super) struct Lookup {
    pub(super) joint_only: bool,
    kind: Kind,
    historical: bool,
    pub(super) include_reads: bool,
}

pub(super) struct Resolved<'a> {
    pub history: Cow<'a, Conversation>,
    pub index: usize,
    pub selection: Option<Vec<usize>>,
    pub awaiting_clarification: bool,
}

impl Resolved<'_> {
    pub fn turn(&self) -> &ChatTurn {
        &self.history.history()[self.index]
    }

    pub fn is_discovery(&self) -> bool {
        self.turn().mode == "study_discovery"
    }

    pub fn records(&self, project: Option<&str>, original: bool) -> Option<Vec<SummarySource>> {
        let mut rows = reference_sources(&self.history, self.turn(), project)?;
        if let Some(ids) = self.selection.as_ref().filter(|_| !original) {
            rows.retain(|r| ids.contains(&r.id));
            if rows.len() != ids.len() {
                return None;
            }
        }
        Some(rows)
    }
}

fn receipt(chat: &Conversation, turn: &ChatTurn) -> bool {
    turn.mode != "replay"
        && turn.request_id.as_ref().is_some_and(|id| {
            !chat
                .review_binding(id)
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .is_some_and(|v| v[0] == "literature-summary")
        })
        && turn
            .research_tool
            .as_ref()
            .is_some_and(|tool| tool.pubmed_read.is_none())
}

/// Explicit references may re-open an older result. Implicit references
/// require an active cursor or, on old snapshots, an adjacent result.
pub(super) async fn resolve<'a>(
    agent: &DesktopAgent<'_>,
    chat: &'a Conversation,
    lookup: Lookup,
    depth: usize,
) -> Result<Option<Resolved<'a>>, String> {
    if depth == 0 {
        return Ok(None);
    }
    let project = agent.console.project;
    let focus = chat.research_focus();
    let candidate = |history: &Conversation, t: &ChatTurn| {
        // A study owns its results outside the chat bibliography. Stop here
        // unless the user explicitly requested a previous chat search.
        if t.mode == "study_discovery" {
            return !lookup.historical
                && t.request_id
                    .as_deref()
                    .and_then(|id| history.review_binding(id))
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .is_some_and(|v| {
                        v[0] == "study_discovery"
                            && v[1].as_str() == project
                            && agent.session_id.is_none_or(|id| v[2].as_i64() == Some(id))
                    });
        }
        !lookup.joint_only
            && receipt(history, t)
            && lookup.kind.accepts(t)
            && belongs_to_project(history, t, project)
    };
    if let Some(focus) = focus {
        let history = if chat
            .history()
            .iter()
            .any(|t| t.request_id.as_ref() == Some(&focus.origin))
        {
            Cow::Borrowed(chat)
        } else {
            Cow::Owned(
                agent
                    .store
                    .active_research_context(agent.session_id, focus, lookup.include_reads)
                    .await?,
            )
        };
        let turns = history.history();
        if let Some(index) = turns
            .iter()
            .rposition(|t| t.request_id.as_ref() == Some(&focus.origin))
        {
            let turn = &turns[index];
            if candidate(&history, turn) {
                return Ok(Some(Resolved {
                    history,
                    index,
                    selection: focus.selection.clone(),
                    awaiting_clarification: focus.awaiting_clarification,
                }));
            }
        }
        if depth == 1 {
            return Ok(None);
        }
    }
    // A failed request for links has no addresses to tie it to any receipt.
    // An active, explicitly empty selection was already handled above.
    let anchored_replay = |history: &Conversation, turn: &ChatTurn| {
        !turn.source_urls.is_empty() && replay_in_project(history, turn, project)
    };
    // Inspect the full transcript only when we must discover an older
    // receipt without a matching cursor (legacy sessions or another kind).
    let need_archive = !chat.history().iter().any(|turn| candidate(chat, turn))
        && (depth == usize::MAX
            || chat
                .history()
                .iter()
                .rev()
                .take(depth)
                .any(|t| anchored_replay(chat, t)));
    let history = if need_archive {
        Cow::Owned(agent.store.active_transcript(agent.session_id).await?)
    } else {
        Cow::Borrowed(chat)
    };
    let turns = history.history();
    let Some(index) = turns.iter().rposition(|t| candidate(&history, t)) else {
        return Ok(None);
    };
    let turn = &turns[index];
    // Legacy replays lack an origin ID. Never infer their parent across
    // another receipt, even when the two bibliographies share URLs.
    let end = turns[index + 1..]
        .iter()
        .position(|t| receipt(&history, t))
        .map_or(turns.len(), |offset| index + 1 + offset);
    let start = index.max(turns.len().saturating_sub(depth));
    let anchor = turns
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .rev()
        .find(|t| t.request_id == turn.request_id || anchored_replay(&history, t));
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let mut selection = None;
    if anchor.mode == "replay" {
        let urls = &anchor.source_urls;
        if urls.iter().any(|url| !turn.source_urls.contains(url)) {
            return Ok(None);
        }
        let Some(rows) = reference_sources(&history, turn, project) else {
            return Ok(None);
        };
        selection = Some(
            rows.iter()
                .filter(|r| r.urls.iter().any(|u| urls.contains(u)))
                .map(|r| r.id)
                .collect(),
        );
    }
    Ok(Some(Resolved {
        history,
        index,
        selection,
        awaiting_clarification: false,
    }))
}

pub(in crate::agent::service) async fn active_origin<'a>(
    agent: &DesktopAgent<'_>,
    chat: &'a Conversation,
    depth: usize,
) -> Result<Option<(Cow<'a, Conversation>, usize)>, String> {
    if depth == 0 {
        return Ok(None);
    }
    // Older snapshots may have a quota clarification without a cursor.
    let corrections = chat
        .history()
        .iter()
        .rev()
        .take(depth)
        .take_while(|t| {
            matches!(t.action, Action::Discuss | Action::Clarify)
                && super::super::automatic::datasets::is_quota_refinement(&t.user)
        })
        .count();
    Ok(
        resolve(agent, chat, Lookup::default(), depth.min(corrections + 1))
            .await?
            .filter(|r| !r.is_discovery())
            .map(|r| (r.history, r.index)),
    )
}
