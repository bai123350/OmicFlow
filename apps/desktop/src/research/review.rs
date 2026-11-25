use super::{crossref, preferences::LiteratureSettings};
use crate::{
    agent::{service::DesktopAgent, settings},
    models::{self, catalog::ModelProvider, ModelSelection},
    servers::local_console::Source,
};
use kagent_core::{
    agent::research_loop::{
        run_research, AgentRun, Citation, Decision, DecisionError, Page, Phase, ResearchTools,
    },
    chat::ChatTurn,
};
use serde_json::json;

struct LiteratureReview<'a, 'b> {
    query: &'a str,
    agent: &'a DesktopAgent<'b>,
    selected: ModelSelection,
    filters: LiteratureSettings,
}

impl ResearchTools for LiteratureReview<'_, '_> {
    fn progress(&self, run: &AgentRun, phase: Phase) {
        self.agent.report_progress(run, phase);
    }

    async fn decide(
        &self,
        run: &AgentRun,
        records: &[Citation],
        has_more: bool,
    ) -> Result<Decision, DecisionError> {
        // Transfer only public metadata from this run. Keep file paths, reports, memory,
        // and other projects' tool observations outside this model conversation.
        let observations: Vec<_> = records
            .iter()
            .enumerate()
            .map(|(index, source)| {
                json!({
                    "id": index + 1, "title": source.title.chars().take(180).collect::<String>(),
                    "details": source.details.chars().take(120).collect::<String>()
                })
            })
            .collect();
        let context = json!({
            "iteration": run.iterations,
            "max_iterations": run.max_iterations,
            "has_more": has_more,
            "filters": self.filters,
            "sources": observations,
        });
        models::research_decision(self.query, context, &self.selected, || {
            self.progress(run, Phase::Thinking)
        })
        .await
    }

    async fn fetch(&self, page: u8) -> Result<Page, String> {
        let operation = self.agent.console.start(
            Source::Research,
            &format!("Crossref · 调研「{}」· 第 {} 页", self.query, page + 1),
        )?;
        let result = crossref::search_page(self.query, &self.filters, page).await;
        match &result {
            Ok(page) => {
                operation.finish(Ok(&format!("取得 {} 条含 DOI 的书目", page.records.len())))
            }
            Err(error) => operation.finish(Err(error)),
        }
        result
    }
}

pub(crate) async fn handle(
    agent: &DesktopAgent<'_>,
    request_id: &str,
    question: &str,
    query: &str,
) -> Result<ChatTurn, String> {
    if models::contains_provider_key(query) {
        return Err("检索词包含凭据，请移除后重新发送。".into());
    }
    let _running = agent.store.start_review(request_id)?;
    let binding = json!([
        agent.console.project,
        agent.max_iterations,
        agent.model_selection
    ])
    .to_string();
    let (revision, mut conversation) = agent.store.load().await?;
    if let Some(turn) = conversation.cached_review(request_id, &binding, question)? {
        return Ok(turn);
    }
    let settings = settings::for_review(agent.store, agent.max_iterations).await?;
    let tools = LiteratureReview {
        query,
        agent,
        selected: agent.store.model_for_turn(agent.model_selection).await?,
        filters: LiteratureSettings::load(agent.store).await?,
    };
    let outcome = run_research(
        &tools,
        settings,
        tools.selected.provider != ModelProvider::Local,
    )
    .await?;
    let turn = conversation.record_literature_review(request_id, binding, question, outcome);
    agent.store.save(revision, conversation).await?;
    Ok(turn)
}
