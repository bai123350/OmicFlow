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
    fn accepts(self, turn: &ChatTurn) -> bool {
        match self {
            Self::Any => true,
            Self::Datasets => dataset_search(turn),
            Self::Papers => !dataset_search(turn),
        }
    }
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

fn receipt(turn: &ChatTurn) -> bool {
    turn.mode != "replay"
        && turn.request_id.is_some()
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
    kind: Kind,
    depth: usize,
) -> Result<Option<Resolved<'a>>, String> {
    if depth == 0 {
        return Ok(None);
    }
    let project = agent.console.project;
    let focus = chat.research_focus();
    let candidate =
        |t: &ChatTurn| receipt(t) && kind.accepts(t) && belongs_to_project(chat, t, project);
    let need_archive = focus.is_some_and(|f| {
        !chat
            .history()
            .iter()
            .any(|t| t.request_id.as_ref() == Some(&f.origin))
    }) || (!chat.history().iter().any(candidate)
        && (depth == usize::MAX
            || chat
                .history()
                .iter()
                .rev()
                .take(depth)
                .any(|t| replay_in_project(chat, t, project))));
    let history = if need_archive {
        Cow::Owned(agent.store.active_transcript(agent.session_id).await?)
    } else {
        Cow::Borrowed(chat)
    };
    let turns = history.history();
    if let Some(focus) = focus {
        if let Some(index) = turns
            .iter()
            .rposition(|t| t.request_id.as_ref() == Some(&focus.origin))
        {
            let turn = &turns[index];
            if receipt(turn) && kind.accepts(turn) && belongs_to_project(&history, turn, project) {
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
    let Some(index) = turns
        .iter()
        .rposition(|t| receipt(t) && kind.accepts(t) && belongs_to_project(&history, t, project))
    else {
        return Ok(None);
    };
    let turn = &turns[index];
    let anchor = turns[index..]
        .iter()
        .rev()
        .take(depth)
        .find(|t| t.request_id == turn.request_id || replay_in_project(&history, t, project));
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

pub(in crate::agent::service) async fn active_origin(
    agent: &DesktopAgent<'_>,
    chat: &Conversation,
    depth: usize,
) -> Result<Option<(Conversation, usize)>, String> {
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
    Ok(resolve(agent, chat, Kind::Any, depth.min(corrections + 1))
        .await?
        .map(|r| (r.history.into_owned(), r.index)))
}
