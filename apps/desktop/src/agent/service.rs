use super::{
    diagnosis,
    dispatcher::{self, Dispatcher},
    memory,
};
use crate::{models, research::local, storage::chat::ChatStore};
use kagent_core::{
    agent::{workflow::WorkflowPlan, AgentServices},
    chat::{ChatTurn, Conversation, Plan},
    monitor::{FleetMonitor, HostStatus},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub struct DesktopAgent<'a> {
    pub store: &'a ChatStore,
    pub fleet: &'a FleetMonitor,
    pub routes: &'a Dispatcher,
    pub model_selection: Option<&'a models::ModelSelection>,
    pub console: crate::servers::local_console::Scope<'a>,
}

#[cfg(test)]
mod tests;

impl AgentServices for DesktopAgent<'_> {
    fn snapshots(&self) -> BTreeMap<String, HostStatus> {
        self.fleet.all_snapshots()
    }
    async fn load(&self) -> Result<(i64, Conversation), String> {
        self.store.load().await
    }
    async fn save(&self, revision: i64, conversation: Conversation) -> Result<(), String> {
        self.store.save(revision, conversation).await
    }
    async fn memory(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        memory::handle(question, self.store).await
    }
    async fn local_research(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        local::handle(question, self.store, self.console).await
    }
    async fn receipt_query(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        if diagnosis::is_diagnosis(question) {
            return diagnosis::diagnose(question, self.store).await.map(Some);
        }
        if dispatcher::asks_job_report(question) {
            return dispatcher::report(question, self.store).await.map(Some);
        }
        Ok(None)
    }
    async fn dispatch(
        &self,
        id: &str,
        question: &str,
        plan: Result<WorkflowPlan, String>,
    ) -> Result<ChatTurn, String> {
        self.routes
            .submit(plan, id, question, self.store, self.fleet)
            .await
    }
    async fn propose(&self, question: &str, context: Value) -> Result<Option<Plan>, String> {
        let selected = self.store.model_for_turn(self.model_selection).await?;
        let context = memory::augment_context(question, context, self.store).await?;
        models::propose(question, context, &selected).await
    }
}
