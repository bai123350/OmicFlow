use crate::{
    agent::service::ContinuationIntent, projects::literature_summary, research::citation_evidence,
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::research_loop::EvidenceLevel,
    chat::{ChatTurn, Conversation},
};
use serde::Serialize;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
struct DeskSource {
    id: usize,
    title: String,
    level: EvidenceLevel,
    urls: Vec<String>,
}

#[derive(Serialize)]
struct DeskLiterature {
    project: String,
    sources: Vec<DeskSource>,
}

fn scope_literature(
    turn: &mut ChatTurn,
    chat: Option<&Conversation>,
    project: Option<&str>,
    belongs: bool,
) -> Option<DeskLiterature> {
    turn.research_tool.as_ref()?;
    // A just-sent projectless turn does not need a stored binding. History
    // always supplies the transcript, even if no project is open.
    if chat.is_none() && project.is_none() {
        return None;
    }
    let Some(chat) = chat.filter(|_| belongs) else {
        for row in &mut turn.research_tool.as_mut()?.database_searches {
            row.batches.clear();
            row.omitted_batches = 0;
            row.reason = None;
        }
        return None;
    };
    // Links on the desk are anchored to a particular turn, never to a title
    // or a source number alone. Reuse the report's ownership and URL checks.
    let project = project?;
    turn.request_id.as_ref()?;
    let sources = literature_summary::sources_for_turn(chat, turn, Some(project))?
        .into_iter()
        .map(|source| DeskSource {
            id: source.id,
            title: source.title,
            level: citation_evidence::level(&source.level),
            urls: source.urls,
        })
        .collect();
    Some(DeskLiterature {
        project: project.to_owned(),
        sources,
    })
}

#[derive(Serialize)]
pub(crate) struct ChatReceipt {
    #[serde(flatten)]
    turn: ChatTurn,
    #[serde(skip_serializing_if = "Option::is_none")]
    continuation_intent: Option<ContinuationIntent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    desk_literature: Option<DeskLiterature>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    summary_out_of_scope: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    joint_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim_assessment: Option<literature_summary::ClaimAssessment>,
}

impl ChatReceipt {
    pub(crate) fn from_history(
        turn: &ChatTurn,
        chat: &Conversation,
        project: Option<&str>,
    ) -> Self {
        let mut turn = turn.clone();
        citation_evidence::scope_history(chat, &mut turn, project);
        Self::new(turn, Some(chat), project)
    }

    pub(crate) async fn sent(turn: ChatTurn, store: &ChatStore, project: Option<&str>) -> Self {
        let snapshot = if turn.mode == "replay"
            || turn
                .research_tool
                .as_ref()
                .is_some_and(|tool| tool.can_continue || project.is_some())
        {
            store.load().await.ok()
        } else {
            None
        };
        Self::new(turn, snapshot.as_ref().map(|(_, chat)| chat), project)
    }

    fn new(mut turn: ChatTurn, chat: Option<&Conversation>, project: Option<&str>) -> Self {
        let mut joint_origin = None;
        if turn.mode == "replay" {
            if let Some(fields) = turn
                .request_id
                .as_deref()
                .and_then(|id| chat?.review_binding(id))
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .filter(|entry| entry[0] == "joint-links")
            {
                // The local replay step duplicates the answer verbatim,
                // including links that can be withdrawn at any time.
                turn.execution_trace = None;
                if project.is_none() || fields[1].as_str() != project {
                    turn.answer = "请在原项目中查看这次联合检索的历史回执。".into();
                    turn.source_urls.clear();
                } else if !turn.source_urls.is_empty() {
                    joint_origin = fields[3].as_str().map(str::to_owned);
                }
            }
        }
        // A chat session can be reopened from a different project. Scope the
        // extra details on this projection only, leaving the saved turn intact.
        if let Some(trace) = &mut turn.execution_trace {
            for step in &mut trace.steps {
                if step
                    .dispatch
                    .as_ref()
                    .is_some_and(|d| d.project.as_deref() != project)
                {
                    step.dispatch = None;
                }
            }
        }
        let belongs =
            chat.is_none_or(|c| literature_summary::belongs_to_project(c, &turn, project));
        // A legacy receipt without an explicit binding may still have a
        // frozen summary. Only suppress reads for a known scope mismatch.
        let summary_out_of_scope = !belongs
            && turn
                .request_id
                .as_deref()
                .is_some_and(|id| chat.and_then(|c| c.review_binding(id)).is_some());
        let desk_literature = scope_literature(&mut turn, chat, project, belongs);
        let claim_assessment = if desk_literature.is_some() || (project.is_none() && belongs) {
            literature_summary::assess(&turn, project)
        } else {
            None
        };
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
            desk_literature,
            summary_out_of_scope,
            joint_origin,
            claim_assessment,
        }
    }
}
