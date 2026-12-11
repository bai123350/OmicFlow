use crate::{agent::service::ContinuationIntent, storage::chat::ChatStore};
use kagent_core::chat::{ChatTurn, Conversation};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct ChatReceipt {
    #[serde(flatten)]
    turn: ChatTurn,
    #[serde(skip_serializing_if = "Option::is_none")]
    continuation_intent: Option<ContinuationIntent>,
}

impl ChatReceipt {
    pub(crate) fn from_history(
        turn: &ChatTurn,
        chat: &Conversation,
        project: Option<&str>,
    ) -> Self {
        let mut turn = turn.clone();
        crate::research::citation_evidence::scope_history(chat, &mut turn, project);
        Self::new(turn, Some(chat), project)
    }

    pub(crate) async fn sent(turn: ChatTurn, store: &ChatStore, project: Option<&str>) -> Self {
        let snapshot = if turn
            .research_tool
            .as_ref()
            .is_some_and(|tool| tool.can_continue)
        {
            store.load().await.ok()
        } else {
            None
        };
        Self::new(turn, snapshot.as_ref().map(|(_, chat)| chat), project)
    }

    fn new(turn: ChatTurn, chat: Option<&Conversation>, project: Option<&str>) -> Self {
        let continuation_intent = chat.and_then(|chat| {
            let id = turn.request_id.as_deref()?;
            let tool = turn.research_tool.as_ref()?;
            if !tool.can_continue
                || tool.continuation_project.as_deref() != project
                || !turn.action.is_local_research()
                || turn.mode == "replay"
                || chat.history().last()?.request_id.as_deref() != Some(id)
            {
                return None;
            }
            ContinuationIntent::from_cursor(chat.literature_cursor_for_receipt(project, id)?)
        });
        Self {
            turn,
            continuation_intent,
        }
    }
}
