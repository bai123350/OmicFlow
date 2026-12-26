use super::{
    citations::LiteratureSearch, comparison, coverage::Coverage, outcome,
    retrieval::SearchProgress, ContinuationIntent, Delivery, Origin, Retrieved, SynthesisChecks,
};
use crate::storage::chat::{ChatStore, ReviewWrites};
use kagent_core::{
    agent::research_loop::{AgentRun, SearchKind, SearchStatus, StopReason},
    chat::Conversation,
};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Retrieval,
    AbstractReview,
    Synthesis,
}

/// Every page and the final receipt replace the same request in the original
/// transcript. Until final delivery, the saved bibliography is directly resumable.
pub(super) struct PageCheckpoint<'a> {
    pub store: &'a ChatStore,
    pub writes: &'a ReviewWrites,
    pub chat: &'a Conversation,
    pub id: &'a str,
    pub binding: &'a str,
    pub project: Option<&'a str>,
    pub question: &'a str,
    pub origin: Option<&'a Origin>,
    pub skipped_secondary: Option<(&'a str, &'a str)>,
    pub requested: Coverage,
}

impl PageCheckpoint<'_> {
    pub(super) fn delivery_is_next(
        &self,
        count: usize,
        progress: &SearchProgress,
        stage: Stage,
    ) -> bool {
        let reached_limit = self.requested.max_sources.is_some_and(|n| count >= n);
        let target_reached =
            reached_limit || (stage != Stage::Retrieval && count >= self.requested.min_sources);
        let pending_requests = progress
            .subquestions
            .as_ref()
            .is_some_and(|plan| plan.has_pending_requests());
        !progress.can_continue()
            || (target_reached
                && !progress.needs_topic_check()
                && (!pending_requests || reached_limit))
    }

    pub(super) async fn save(
        &self,
        fetched: &Retrieved,
        progress: &SearchProgress,
        search: &LiteratureSearch,
        run: &AgentRun,
        stage: Stage,
    ) -> Result<(), String> {
        fetched.publish_searches(None);
        let Some(origin) = self.origin else {
            return Ok(());
        };
        if !progress.has_started() {
            return Ok(());
        }
        let count = fetched.evidence.len();
        let pending_delivery = self.delivery_is_next(count, progress, stage);
        let intent = if !pending_delivery {
            ContinuationIntent::Search
        } else if stage == Stage::AbstractReview {
            ContinuationIntent::ReviewAbstracts
        } else {
            ContinuationIntent::Synthesize
        };
        let mut partial = fetched.clone();
        if let (Some((index, reason)), Some(tool)) =
            (self.skipped_secondary, &mut partial.research_tool)
        {
            tool.search(index, comparison::index_label(index), SearchKind::Topic)
                .stop(SearchStatus::Skipped, reason);
        }
        let cursor = json!({
            "status": "ready",
            "origin": origin,
            "state": {
                "collected": partial, "progress": progress, "search": search,
                "outstanding": self.requested, "pending_delivery": pending_delivery,
                "pending_abstract_review": intent == ContinuationIntent::ReviewAbstracts
            }
        });
        partial.prepare_bibliography(search, self.project);
        if let Some(plan) = &progress.subquestions {
            super::capture_source_evidence(&mut partial, self.project);
            plan.record(&mut partial, self.project);
        }
        if let Some(tool) = partial.research_tool.as_mut() {
            tool.can_continue = true;
            tool.continuation_project = self.project.map(str::to_owned);
        }
        let receipt = outcome(
            AgentRun {
                stop_reason: StopReason::Checkpoint,
                ..*run
            },
            Ok(Delivery::Checkpoint(intent)),
            partial,
            None,
            Vec::new(),
            SynthesisChecks::default(),
        );
        let mut chat = self.chat.clone();
        chat.record_paper_reading(self.id, self.binding.to_owned(), self.question, receipt);
        chat.remember_literature_cursor(self.project, self.id, cursor);
        self.writes.save(self.store, chat, false).await
    }
}
