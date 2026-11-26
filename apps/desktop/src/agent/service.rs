use super::{
    diagnosis,
    dispatcher::{self, Dispatcher},
    memory,
};
use crate::{
    models,
    research::{local, review},
    storage::chat::ChatStore,
};
use kagent_core::{
    agent::{
        research::{self, LocalResearch},
        research_loop::{AgentRun, Phase},
        workflow::WorkflowPlan,
        AgentServices,
    },
    chat::{ChatTurn, Conversation, Plan},
    monitor::{FleetMonitor, HostStatus},
};
use serde_json::Value;
use std::collections::BTreeMap;

type ResearchProgress<'a> = dyn Fn(&AgentRun, Phase) + Sync + 'a;

pub struct DesktopAgent<'a> {
    pub max_iterations: Option<u32>,
    pub progress: Option<&'a ResearchProgress<'a>>,
    pub store: &'a ChatStore,
    pub projects: &'a crate::projects::ProjectStore,
    pub session_id: Option<i64>,
    pub fleet: &'a FleetMonitor,
    pub routes: &'a Dispatcher,
    pub model_selection: Option<&'a models::ModelSelection>,
    pub console: crate::servers::local_console::Scope<'a>,
}

mod papers;
#[cfg(test)]
mod tests;

impl DesktopAgent<'_> {
    pub(crate) fn report_progress(&self, run: &AgentRun, phase: Phase) {
        if let Some(notify) = self.progress {
            notify(run, phase);
        }
    }
}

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
    async fn local_research(
        &self,
        question: &str,
        request_id: Option<&str>,
    ) -> Result<Option<ChatTurn>, String> {
        if let Some(command) = research::paper_command(question) {
            return papers::handle(self, question, request_id, command)
                .await
                .map(Some);
        }
        if let Some(LocalResearch::LiteratureReview(query)) = research::parse(question) {
            let id = request_id.ok_or("迭代调研需要有效的请求编号，请刷新对话后重新发送。")?;
            return review::handle(self, id, question, &query).await.map(Some);
        }
        local::handle(question, self.store, self.console).await
    }
    async fn receipt_query(&self, question: &str) -> Result<Option<ChatTurn>, String> {
        if let Some(query) = kagent_core::agent::intervention::trace_query(question) {
            let (task, step) = query?;
            let (revision, mut chat) = self.store.load().await?;
            let (report, sources) = super::plans::trace(self.store, task, step).await?;
            let turn = chat.record_plan_report(question, report, sources);
            self.store.save(revision, chat).await?;
            return Ok(Some(turn));
        }
        if diagnosis::is_diagnosis(question) {
            return diagnosis::diagnose(question, self.store).await.map(Some);
        }
        if dispatcher::asks_job_report(question) {
            return dispatcher::report(question, self.store).await.map(Some);
        }
        Ok(None)
    }
    async fn export_report(
        &self,
        task: Option<&str>,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::export_chat(
            self.store,
            self.projects,
            self.console.project,
            task,
            question,
            request,
            self.session_id,
        )
        .await
    }
    async fn submit_mixed(
        &self,
        id: &str,
        question: &str,
        plan: kagent_core::agent::mixed::MixedPlan,
    ) -> Result<ChatTurn, String> {
        super::plans::submit(self, id, question, plan).await
    }
    async fn answer_clarification(
        &self,
        task: &str,
        revision: i64,
        answer: &str,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::validate_answer(answer)?;
        self.store
            .decision_answer_chat(
                task.into(),
                revision,
                answer.into(),
                question.into(),
                request.into(),
            )
            .await
    }
    async fn intervene(
        &self,
        command: kagent_core::agent::intervention::Intervention<'_>,
        question: &str,
        request: &str,
    ) -> Result<ChatTurn, String> {
        super::plans::validate_control(command.text)?;
        self.store
            .intervene_chat(
                command.task.into(),
                command.revision,
                command.action,
                command.text.into(),
                question.into(),
                request.into(),
            )
            .await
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
    async fn propose(
        &self,
        question: &str,
        context: Value,
    ) -> Result<Option<(Plan, AgentRun)>, String> {
        let selected = self.store.model_for_turn(self.model_selection).await?;
        if selected.provider == models::catalog::ModelProvider::Local {
            return Ok(None);
        }
        let context = memory::augment_context(question, context, self.store).await?;
        let run = AgentRun::single_decision(super::settings::load(self.store).await?);
        Ok(models::propose(question, context, &selected, || {
            self.report_progress(&run, Phase::Thinking)
        })
        .await?
        .map(|plan| (plan, run)))
    }
}
