use super::{crossref, preferences::LiteratureSettings};
use crate::{
    agent::{service::DesktopAgent, settings},
    models::{self, catalog::ModelProvider, ModelSelection},
    servers::local_console::Source,
};
use kagent_core::{
    agent::research_loop::{
        cites_sources_in, run_research, AgentRun, Citation, Decision, DecisionError, Page, Phase,
        ResearchTools,
    },
    chat::ChatTurn,
};
use serde_json::{json, Value};

struct LiteratureReview<'a, 'b> {
    query: &'a str,
    agent: &'a DesktopAgent<'b>,
    selected: ModelSelection,
    filters: LiteratureSettings,
}

// Leave room in the model request for the instructions, query, filters and provider envelope.
// The observations themselves are JSON inside a provider message string.
fn recent_sources(records: &[Citation], max_sources: Option<u32>) -> Vec<Value> {
    let mut remaining = models::MAX_REQUEST_BYTES - 6 * 1024;
    let mut sources = Vec::new();
    let count = max_sources.map_or(records.len(), |limit| limit as usize);
    for (index, source) in records.iter().enumerate().rev().take(count) {
        let observation = json!({
            "id": index + 1, "title": source.title.chars().take(180).collect::<String>(),
            "details": source.details.chars().take(120).collect::<String>()
        });
        // Measure both layers of JSON escaping, including the array separator.
        let size = json!(observation.to_string()).to_string().len() + 1;
        let Some(left) = remaining.checked_sub(size) else {
            break;
        };
        sources.push(observation);
        remaining = left;
    }
    sources.reverse();
    sources
}

impl ResearchTools for LiteratureReview<'_, '_> {
    fn tool_label(&self) -> &str {
        "Crossref"
    }

    fn progress(&self, run: &AgentRun, phase: Phase) {
        self.agent.report_progress(
            run,
            phase,
            matches!(phase, Phase::Searching).then_some(self.tool_label()),
        );
    }

    async fn decide(
        &self,
        run: &AgentRun,
        records: &[Citation],
        has_more: bool,
    ) -> Result<Decision, DecisionError> {
        // Transfer only public metadata from this run. Keep file paths, reports, memory,
        // and other projects' tool observations outside this model conversation.
        let observations = recent_sources(records, run.max_context_sources);
        let first_visible = records.len() - observations.len() + 1;
        let context = json!({
            "iteration": run.iterations,
            "max_iterations": run.max_iterations,
            "pages_read": run.tool_calls,
            "max_search_pages": run.max_search_pages,
            "has_more": has_more,
            "filters": self.filters,
            "source_count": records.len(),
            "sources": observations,
        });
        let decision = models::research_decision(self.query, context, &self.selected, || {
            self.progress(run, Phase::Thinking)
        })
        .await?;
        if let Decision::Finish { summary } = &decision {
            if first_visible > 1 && !cites_sources_in(summary, first_visible..=records.len()) {
                return Err(DecisionError {
                    attempted: true,
                    message: "小结需要引用本轮模型上下文中可见的来源编号。".into(),
                });
            }
        }
        Ok(decision)
    }

    async fn fetch(&self, page: u32) -> Result<Page, String> {
        let operation = self.agent.console.start(
            Source::Research,
            &format!(
                "Crossref · 调研「{}」· 第 {} 页",
                self.query,
                u64::from(page) + 1
            ),
        )?;
        let result = crossref::search_page(self.query, &self.filters, page).await;
        match &result {
            Ok(page) if page.empty_result => {
                operation.no_results(&crossref::format_search(page, &self.filters))
            }
            Ok(page) => operation.finish(Ok(&crossref::format_search(page, &self.filters))),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_reviews_keep_global_ids_and_the_newest_page_in_the_request() {
        let records: Vec<_> = (1..=150)
            .map(|n| Citation {
                title: format!("{n} {}", "🧬".repeat(180)),
                details: "\\\"".repeat(120),
                doi_url: format!("https://doi.org/10.1234/{n}"),
            })
            .collect();
        assert_eq!(recent_sources(&records[..3], None)[0]["id"], 1);
        let window = recent_sources(&records, None);
        assert!(window.len() >= 20 && window.len() < records.len());
        let first = records.len() - window.len() + 1;
        for (index, source) in window.iter().enumerate() {
            assert_eq!(source["id"], first + index);
        }
        assert!(cites_sources_in("[150]", first..=150));
        assert!(!cites_sources_in("[1]", first..=150));
        let wire_content = json!(json!({"sources":window}).to_string()).to_string();
        assert!(wire_content.len() < models::MAX_REQUEST_BYTES);
        assert_eq!(recent_sources(&records, Some(150)), window);
        assert_eq!(
            recent_sources(&records, Some(2)),
            window[window.len() - 2..]
        );
    }
}
