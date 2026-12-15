use super::{crossref, preferences::LiteratureSettings};
use crate::{
    agent::service::DesktopAgent,
    models::{self, catalog::ModelProvider, ModelSelection},
    servers::local_console::Source,
};
use kagent_core::{
    agent::research_loop::{
        coverage::Coverage, run_research, AgentRun, Citation, DecisionError, DecisionReceipt, Page,
        Phase, ResearchTools, SynthesisSource,
    },
    chat::ChatTurn,
};
use serde::Serialize;
use serde_json::json;

struct LiteratureReview<'a, 'b> {
    query: &'a str,
    question: &'a str,
    agent: &'a DesktopAgent<'b>,
    selected: ModelSelection,
    filters: LiteratureSettings,
    coverage: Coverage,
}

#[derive(Debug, PartialEq, Serialize)]
struct Observation<'a> {
    #[serde(flatten)]
    source: SynthesisSource,
    title: &'a str,
    details: &'a str,
    providers: [&'static str; 1],
}

fn excerpt(text: &str, characters: usize) -> &str {
    match text.char_indices().nth(characters) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

// Leave room in the model request for the instructions, query, filters and provider envelope.
// The observations themselves are JSON inside a provider message string.
fn recent_sources(records: &[Citation], max_sources: Option<u32>) -> Vec<Observation<'_>> {
    let mut remaining = models::MAX_REQUEST_BYTES - 6 * 1024;
    let mut sources = Vec::new();
    let count = max_sources.map_or(records.len(), |limit| limit as usize);
    for (index, source) in records.iter().enumerate().rev().take(count) {
        let title = excerpt(&source.title, 180);
        let details = excerpt(&source.details, 120);
        let observation = Observation {
            providers: ["crossref"],
            source: SynthesisSource {
                id: index + 1,
                level: "题录".into(),
                text_truncated: title.len() < source.title.len()
                    || details.len() < source.details.len(),
            },
            title,
            details,
        };
        // Measure both layers of JSON escaping, including the array separator.
        let size = json!(json!(observation).to_string()).to_string().len() + 1;
        let Some(left) = remaining.checked_sub(size) else {
            break;
        };
        sources.push(observation);
        remaining = left;
    }
    sources.reverse();
    sources
}

impl LiteratureReview<'_, '_> {
    fn page_filters(&self, remaining: Option<usize>) -> LiteratureSettings {
        let mut filters = self.filters.clone();
        if let Some(remaining) = remaining.and_then(|n| u8::try_from(n).ok()) {
            filters.rows = filters.rows.min(remaining);
        }
        filters
    }
}

impl ResearchTools for LiteratureReview<'_, '_> {
    fn search_parameters(&self, remaining: Option<usize>) -> Option<(&str, String)> {
        Some((self.query, self.page_filters(remaining).description()))
    }

    fn provider_id(&self) -> Option<&'static str> {
        Some("crossref")
    }
    fn tool_label(&self) -> &str {
        "Crossref"
    }

    fn coverage(&self) -> Coverage {
        self.coverage
    }

    fn progress(&self, run: &AgentRun, phase: Phase) {
        self.agent.report_progress(
            run,
            phase,
            matches!(phase, Phase::Searching).then_some(self.tool_label()),
        );
    }

    fn database_progress(
        &self,
        search: &kagent_core::agent::research_loop::DatabaseSearch,
        active: bool,
    ) {
        crate::servers::local_console::trace::database_searches(
            std::slice::from_ref(search),
            active.then_some((search.database.as_str(), search.kind)),
        );
    }

    async fn decide(
        &self,
        run: &AgentRun,
        records: &[Citation],
        has_more: bool,
    ) -> Result<DecisionReceipt, DecisionError> {
        // Transfer only public metadata from this run. Keep file paths, reports, memory,
        // and other projects' tool observations outside this model conversation.
        let observations = recent_sources(records, run.max_context_sources);
        let context = json!({
            "iteration": run.iterations,
            "max_iterations": run.max_iterations,
            "pages_read": run.tool_calls,
            "max_search_pages": run.max_search_pages,
            "minimum_sources": self.coverage.min_sources,
            "maximum_sources": self.coverage.max_sources,
            "minimum_pages": self.coverage.min_pages,
            "has_more": has_more,
            "filters": self.filters,
            "source_count": records.len(),
            "sources": observations,
        });
        let decision = models::research_decision(self.question, context, &self.selected, || {
            self.progress(run, Phase::Thinking)
        })
        .await?;
        Ok(DecisionReceipt {
            decision,
            visible_sources: observations.into_iter().map(|row| row.source).collect(),
        })
    }

    async fn fetch(
        &self,
        page: u32,
        offset: u64,
        remaining: Option<usize>,
    ) -> Result<Page, String> {
        let filters = self.page_filters(remaining);
        let operation = self.agent.console.start(
            Source::Research,
            &format!(
                "Crossref · 调研「{}」· 第 {} 页",
                self.query,
                u64::from(page) + 1
            ),
        )?;
        let result = crossref::search_window(self.query, &filters, offset).await;
        match &result {
            Ok(page) if page.empty_result => {
                operation.no_results(&crossref::format_search(page, &filters))
            }
            Ok(page) => operation.finish(Ok(&crossref::format_search(page, &filters))),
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
    let mut settings = agent.run_settings().await?;
    if super::coverage::first_page_only(query) {
        settings.max_search_pages = Some(1);
    }
    let coverage = super::coverage::from_question(query, true);
    let tools = LiteratureReview {
        query: query_terms(query)?,
        question,
        agent,
        selected: agent.store.model_for_turn(agent.model_selection).await?,
        filters: LiteratureSettings::load(agent.store).await?,
        coverage,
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

// Strip standalone control clauses at the boundaries. Keep commas and all
// internal wording in the bibliographic subject itself.
fn query_terms(query: &str) -> Result<&str, String> {
    let boundary = [',', '，', ';', '；'];
    let mut subject = query.trim();
    while let Some((clause, rest)) = subject.split_once(boundary) {
        if !control_clause(clause) {
            break;
        }
        subject = rest.trim_start();
    }
    while let Some((rest, clause)) = subject.rsplit_once(boundary) {
        if !control_clause(clause) {
            break;
        }
        subject = rest.trim_end();
    }
    if subject.is_empty() || control_clause(subject) {
        return Err("请在检索数量之外提供文献主题。".into());
    }
    Ok(subject)
}

fn control_clause(clause: &str) -> bool {
    let lower = clause
        .trim()
        .trim_end_matches(['。', '.', '!', '！'])
        .to_lowercase();
    let clause = lower
        .trim()
        .strip_prefix("请")
        .unwrap_or(lower.trim())
        .trim_start();
    let directive = ["不要", "别", "不能", "do not ", "don't ", "not "]
        .iter()
        .find_map(|prefix| clause.strip_prefix(prefix))
        .unwrap_or(clause);
    if super::coverage::FIRST_PAGE_CONTROLS.contains(&directive) {
        return true;
    }
    let amounts = super::numbers::counts(clause);
    let (start, end) = match amounts.as_slice() {
        [(start, end, _)] => (*start, *end),
        [(start, a, _), (b, end, _)] => {
            let middle = clause[*a..*b].trim();
            let separator = super::coverage::paper_unit(middle).unwrap_or(middle).trim();
            if !matches!(
                separator,
                "-" | "–" | "—" | "~" | "～" | "至" | "到" | "to" | "and"
            ) {
                return false;
            }
            (*start, *end)
        }
        _ => return false,
    };
    let Some(after) = super::coverage::paper_unit(&clause[end..]) else {
        return false;
    };
    matches!(
        clause[..start].trim(),
        "" | "只要"
            | "只需"
            | "仅要"
            | "取"
            | "返回"
            | "至少"
            | "最多"
            | "至多"
            | "不超过"
            | "不少于"
            | "only"
            | "at most"
            | "at least"
            | "up to"
            | "limit to"
            | "return"
            | "just"
            | "between"
    ) && matches!(
        after.trim(),
        "" | "文献" | "论文" | "文章" | "以内" | "以上" | "以下" | "or more" | "or fewer"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_controls_leave_the_topic_and_its_internal_punctuation_intact() {
        for (request, terms) in [
            ("liver cancer，只要 7 篇", "liver cancer"),
            ("肝癌，5 篇至 7 篇", "肝癌"),
            (
                "liver cancer; between five and seven papers",
                "liver cancer",
            ),
            ("肝癌，不要只看第一页", "肝癌"),
            ("只要 7 篇，肝癌，PD-1 治疗；只看第一页", "肝癌，PD-1 治疗"),
            (
                "colorectal, liver cancer; at least two papers",
                "colorectal, liver cancer",
            ),
            (
                "Phase 2 studies, advanced liver cancer",
                "Phase 2 studies, advanced liver cancer",
            ),
            ("肝癌，只要 7 篇肿瘤代谢研究", "肝癌，只要 7 篇肿瘤代谢研究"),
        ] {
            assert_eq!(query_terms(request).unwrap(), terms);
        }
        assert!(query_terms("只要 7 篇；只看第一页").is_err());
    }

    #[test]
    fn long_reviews_keep_global_ids_and_the_newest_page_in_the_request() {
        let records: Vec<_> = (1..=150)
            .map(|n| Citation {
                title: format!("{n} {}", "🧬".repeat(180)),
                details: "\\\"".repeat(120),
                doi_url: format!("https://doi.org/10.1234/{n}"),
            })
            .collect();
        assert_eq!(recent_sources(&records[..3], None)[0].source.id, 1);
        let window = recent_sources(&records, None);
        assert!(window.len() >= 20 && window.len() < records.len());
        let first = records.len() - window.len() + 1;
        for (index, source) in window.iter().enumerate() {
            assert_eq!(source.source.id, first + index);
            assert!(source.source.text_truncated);
        }
        let wire_content = json!(json!({"sources":window}).to_string()).to_string();
        assert!(wire_content.len() < models::MAX_REQUEST_BYTES);
        assert_eq!(recent_sources(&records, Some(150)), window);
        assert_eq!(
            recent_sources(&records, Some(2)),
            window[window.len() - 2..]
        );
    }

    #[test]
    fn receipt_fields_match_the_outbound_metadata_and_actual_character_boundaries() {
        let records: Vec<_> = [(180, 120), (181, 8), (10, 121)]
            .into_iter()
            .map(|(title, details)| Citation {
                title: "题".repeat(title),
                details: "Ⓠ".repeat(details),
                doi_url: "https://doi.org/10.1234/metadata".into(),
            })
            .collect();
        let scope = recent_sources(&records, None);
        let sent = json!(scope);
        for (index, source) in scope.iter().enumerate() {
            assert_eq!(source.source.id, index + 1);
            assert_eq!(source.source.text_truncated, index != 0);
            assert_eq!(sent[index]["id"], source.source.id);
            assert_eq!(sent[index]["level"], "题录");
            assert_eq!(sent[index]["providers"], json!(["crossref"]));
            assert_eq!(sent[index]["text_truncated"], source.source.text_truncated);
        }
        assert_eq!(sent[1]["title"].as_str().unwrap().chars().count(), 180);
        assert_eq!(sent[2]["details"].as_str().unwrap().chars().count(), 120);
    }
}
