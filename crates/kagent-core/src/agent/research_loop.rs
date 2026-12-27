//! Bounded decisions over public bibliographic metadata for one explicit user query.
//! The host advances the source offset and bounds each fetch. The caller binds the query and filters.
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, future::Future, ops::RangeInclusive};

mod batches;
pub use batches::{BatchResult, SearchBatch};
mod citation_markup;
pub mod coverage;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    pub max_iterations: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_search_pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_sources: Option<u32>,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            max_iterations: 10,
            max_search_pages: None,
            max_context_sources: None,
        }
    }
}

impl AgentSettings {
    pub fn validate(self) -> Result<Self, String> {
        if self.max_iterations == 0 {
            return Err("每次任务的最大迭代次数须为正整数。".into());
        }
        if self.max_search_pages == Some(0) {
            return Err("每次调研的检索页数上限须为正整数。".into());
        }
        if self.max_context_sources == Some(0) {
            return Err("每轮模型可见的来源数上限须为正整数。".into());
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Completed,
    Checkpoint,
    UserStopped,
    IterationLimit,
    SearchPageLimit,
    EvidenceExhausted,
    InsufficientEvidence,
    ToolError,
    ModelError,
    LocalOnly,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct AgentRun {
    pub iterations: u32,
    pub max_iterations: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_search_pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_sources: Option<u32>,
    pub tool_calls: u32,
    pub stop_reason: StopReason,
}

impl AgentRun {
    pub fn single_decision(settings: AgentSettings) -> Self {
        Self {
            iterations: 1,
            max_iterations: settings.max_iterations,
            max_search_pages: None,
            max_context_sources: None,
            tool_calls: 0,
            stop_reason: StopReason::Completed,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Citation {
    pub title: String,
    pub details: String,
    pub doi_url: String,
}

pub struct Page {
    pub records: Vec<Citation>,
    /// Source positions covered, including duplicate or unusable records.
    pub advanced_by: u64,
    pub has_more: bool,
    pub empty_result: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    ReadNext {},
    Finish { summary: String },
}

/// The host pairs the model's reply with the bibliography it sent for that decision.
pub struct DecisionReceipt {
    pub decision: Decision,
    pub visible_sources: Vec<SynthesisSource>,
}

pub struct DecisionError {
    pub attempted: bool,
    pub message: String,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Thinking,
    Searching,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchToolStatus {
    Succeeded,
    Stopped,
    NoResults,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationDirection {
    References,
    CitedBy,
}

/// A verified citation link between two one-based IDs in the same bibliography.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct SourceRelation {
    pub seed: usize,
    pub related: usize,
    pub direction: RelationDirection,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SynthesisSource {
    pub id: usize,
    pub level: String,
    #[serde(default)]
    pub text_truncated: bool,
}

/// Adapters that actually returned this one-based bibliography entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SourceProviders {
    pub id: usize,
    pub providers: Vec<String>,
}

impl SourceProviders {
    pub fn single(id: usize, provider: &str) -> Self {
        Self {
            id,
            providers: vec![provider.to_owned()],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PubmedSource {
    pub id: usize,
    pub pmid: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PubmedBibliography {
    pub project: Option<String>,
    pub sources: Vec<PubmedSource>,
}

impl PubmedBibliography {
    /// Build a one-to-one map from IDs actually supplied by literature adapters.
    pub fn new(project: Option<&str>, mut sources: Vec<PubmedSource>) -> Option<Self> {
        sources.retain(|s| s.id > 0 && valid_pmid(&s.pmid));
        sources.sort_unstable_by(|a, b| (a.id, &a.pmid).cmp(&(b.id, &b.pmid)));
        sources.dedup();
        let mut seen = HashSet::new();
        let mut ambiguous_ids = HashSet::new();
        for pair in sources.windows(2) {
            if pair[0].id == pair[1].id {
                ambiguous_ids.insert(pair[0].id);
            }
        }
        let mut ambiguous_pmids = HashSet::new();
        for source in &sources {
            if !seen.insert(&source.pmid) {
                ambiguous_pmids.insert(source.pmid.clone());
            }
        }
        sources.retain(|s| !ambiguous_ids.contains(&s.id) && !ambiguous_pmids.contains(&s.pmid));
        (!sources.is_empty()).then(|| Self {
            project: project.map(str::to_owned),
            sources,
        })
    }

    pub fn pmid(&self, id: usize) -> Option<&str> {
        let mut entries = self.sources.iter().filter(|s| s.id == id);
        let source = entries.next()?;
        (id > 0
            && valid_pmid(&source.pmid)
            && entries.next().is_none()
            && !self
                .sources
                .iter()
                .any(|other| other.id != id && other.pmid == source.pmid))
        .then_some(source.pmid.as_str())
    }
}

pub fn valid_pmid(id: &str) -> bool {
    (1..=9).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PubmedRead {
    pub bibliography_request_id: String,
    pub source_id: usize,
    pub pmid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceLevel {
    Bibliography,
    Abstract,
    FulltextExcerpt,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WispStudyLocation {
    pub library_id: String,
    pub paper_id: String,
    pub page: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SourceEvidence {
    pub id: usize,
    pub title: String,
    pub level: EvidenceLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wisp_study: Option<WispStudyLocation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FacetCheck {
    pub question: String,
    /// One-based IDs within this search receipt, independent of manuscript numbering.
    pub source_ids: Vec<usize>,
    pub failed_indexes: usize,
    pub pending_indexes: usize,
    pub more_pages: bool,
}

impl FacetCheck {
    pub fn incomplete(&self) -> bool {
        self.failed_indexes > 0
            || self.pending_indexes > 0
            || (self.source_ids.is_empty() && self.more_pages)
    }
}

/// A host-observed page request. One-based positions, no query text or URLs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FacetCall {
    pub turn: u32,
    pub tool: String,
    pub facet: usize,
    pub page: u32,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FacetTrace {
    pub lineage: String,
    pub turns: u32,
    pub complete: bool,
    pub calls: Vec<FacetCall>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CitationEvidence {
    pub project: Option<String>,
    pub sources: Vec<SourceEvidence>,
    /// Exact host-generated suffix listing hits across the full bibliography.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facet_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<FacetCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facet_trace: Option<FacetTrace>,
    /// Interpretations from this answer, with quotes matched to the stored sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<ClaimReview>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimReview {
    pub text: String,
    #[serde(default)]
    pub conditions: String,
    pub evidence: Vec<ClaimQuote>,
    pub missing_source_ids: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimQuote {
    pub source_id: usize,
    pub relation: ClaimRelation,
    pub quote: String,
    /// Exact subclaim within a compound sentence. Empty in legacy receipts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub atom: String,
    #[serde(default)]
    pub condition: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimRelation {
    Supports,
    Contradicts,
}

/// A dataset search groups potentially many stable source IDs under each
/// public topic. Selecting a few URLs for display does not change the task.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatasetGroup {
    pub label: String,
    pub ids: Vec<usize>,
    pub next_datacite_page: u32,
    /// Exact unfiltered DataCite query associated with the saved offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datacite_query: Option<String>,
    /// Absolute target when the user asked for more in each direction
    /// and the starting counts may differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<usize>,
}

/// A group can have both successful and failed requests in one search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatasetOutcome {
    pub succeeded: bool,
    pub failed: bool,
}

/// Work left at the current repository when a turn runs out of pages.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatasetCursor {
    pub repository: String,
    /// Zero-based group index and consecutive unmatched pages, in fetch order.
    pub pending: std::collections::VecDeque<(usize, u8)>,
    /// One outcome per original group, scoped to this interrupted search.
    pub outcomes: Vec<DatasetOutcome>,
}

/// Host-owned record for the original, one-based result number. The model
/// receives a separate, bounded projection without locators or addresses.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatasetRecord {
    pub id: usize,
    pub title: String,
    pub locator: String,
    pub url: String,
}

// Only a missing field denotes a legacy receipt. An explicit null must not
// silently enable recovery from the rendered answer.
fn read_dataset_records<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<Vec<DatasetRecord>>, D::Error> {
    Vec::deserialize(de).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatasetSearch {
    pub groups: Vec<DatasetGroup>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_dataset_records"
    )]
    pub records: Option<Vec<DatasetRecord>>,
    pub repository: Option<String>,
    pub omics: bool,
    pub per_topic: bool,
    pub minimum: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<DatasetCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ResearchToolActivity {
    pub label: String,
    pub status: ResearchToolStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub database_searches: Vec<DatabaseSearch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_providers: Vec<SourceProviders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pubmed_bibliography: Option<PubmedBibliography>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pubmed_read: Option<PubmedRead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_search: Option<DatasetSearch>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_continue: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_project: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_relations: Vec<SourceRelation>,
    /// Host observations supplied to the model that produced the accepted answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesis_sources: Option<Vec<SynthesisSource>>,
    /// Source material recorded by the host, independent of generated answer text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<CitationEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Topic,
    Citations,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchStatus {
    Planned,
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DatabaseSearch {
    pub database: String,
    pub label: String,
    pub kind: SearchKind,
    pub status: SearchStatus,
    pub pages_read: u32,
    pub returned: usize,
    pub added: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial_history: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batches: Vec<SearchBatch>,
    #[serde(default, skip_serializing_if = "batches::is_zero")]
    pub omitted_batches: usize,
}

impl DatabaseSearch {
    pub fn planned(database: &str, label: &str, kind: SearchKind) -> Self {
        Self {
            database: database.to_owned(),
            label: label.to_owned(),
            kind,
            status: SearchStatus::Planned,
            pages_read: 0,
            returned: 0,
            added: 0,
            reason: None,
            partial_history: false,
            batches: Vec::new(),
            omitted_batches: 0,
        }
    }

    pub fn page(&mut self, returned: usize) {
        self.settle_batch(BatchResult::Succeeded { returned });
        self.pages_read += 1;
        self.returned += returned;
        self.status = SearchStatus::Succeeded;
        self.reason = None;
    }

    pub fn begin(&mut self) {
        self.status = SearchStatus::Planned;
        self.reason = None;
    }

    pub fn stop(&mut self, status: SearchStatus, reason: &str) {
        let reason = batches::display_text(reason, 512);
        self.settle_batch(if status == SearchStatus::Failed {
            BatchResult::Failed {
                reason: reason.clone(),
            }
        } else {
            BatchResult::Interrupted {
                reason: reason.clone(),
            }
        });
        self.status = status;
        self.reason = Some(reason);
    }
}

impl ResearchToolActivity {
    pub fn search(&mut self, database: &str, label: &str, kind: SearchKind) -> &mut DatabaseSearch {
        let position = self
            .database_searches
            .iter()
            .position(|s| s.database == database && s.kind == kind)
            .unwrap_or_else(|| {
                self.database_searches
                    .push(DatabaseSearch::planned(database, label, kind));
                self.database_searches.len() - 1
            });
        &mut self.database_searches[position]
    }
}

pub trait ResearchTools: Sync {
    fn tool_label(&self) -> &str;
    fn provider_id(&self) -> Option<&'static str> {
        None
    }
    fn search_parameters(&self, _remaining: Option<usize>) -> Option<(&str, String)> {
        None
    }
    fn coverage(&self) -> coverage::Coverage {
        coverage::Coverage::default()
    }
    fn progress(&self, run: &AgentRun, phase: Phase);
    fn database_progress(&self, _search: &DatabaseSearch, _active: bool) {}
    fn decide(
        &self,
        run: &AgentRun,
        records: &[Citation],
        has_more: bool,
    ) -> impl Future<Output = Result<DecisionReceipt, DecisionError>> + Send;
    fn fetch(
        &self,
        page: u32,
        offset: u64,
        remaining: Option<usize>,
    ) -> impl Future<Output = Result<Page, String>> + Send;
}

pub struct ResearchOutcome {
    pub run: AgentRun,
    pub answer: String,
    pub source_urls: Vec<String>,
    pub research_tool: Option<ResearchToolActivity>,
}

/// The model protocol reserves square brackets for one-based IDs in its source window.
pub fn cites_sources_in(summary: &str, ids: RangeInclusive<usize>) -> bool {
    cites_known_sources(summary, |id| ids.contains(&id))
}

pub fn cites_known_sources(summary: &str, visible: impl Fn(usize) -> bool) -> bool {
    citation_markup::cites_known_sources(summary, visible)
}

pub async fn run_research(
    tools: &impl ResearchTools,
    settings: AgentSettings,
    uses_model: bool,
) -> Result<ResearchOutcome, String> {
    let settings = settings.validate()?;
    let mut run = AgentRun {
        max_iterations: settings.max_iterations,
        max_search_pages: settings.max_search_pages,
        max_context_sources: settings.max_context_sources,
        iterations: 0,
        tool_calls: 0,
        stop_reason: StopReason::LocalOnly,
    };
    let mut sources: Vec<Citation> = Vec::new();
    let mut seen_dois = HashSet::new();
    let mut has_more = true;
    let mut tool_status = None;
    let mut database_search = tools
        .provider_id()
        .map(|id| DatabaseSearch::planned(id, tools.tool_label(), SearchKind::Topic));
    let mut synthesis_sources = None;
    let requested = tools.coverage();
    let maximum = requested.max_sources.unwrap_or(usize::MAX);
    let mut offset = 0_u64;
    let mut pages_without_new_records = 0;
    let (reason, message) = loop {
        let unmet = sources.len() < requested.min_sources || run.tool_calls < requested.min_pages;
        let stop_search = if sources.len() >= maximum {
            Some((StopReason::Completed, "已达到要求的书目数量。"))
        } else if !has_more {
            Some((StopReason::EvidenceExhausted, "本次可用书目已读完。"))
        } else if pages_without_new_records >= 3 {
            Some((
                StopReason::EvidenceExhausted,
                "连续三页没有新增可用书目，已停止翻页。",
            ))
        } else if run
            .max_search_pages
            .is_some_and(|limit| run.tool_calls >= limit)
        {
            Some((StopReason::SearchPageLimit, "已达到本次检索页数上限。"))
        } else {
            None
        };
        if sources.is_empty() {
            if let Some((reason, note)) = stop_search {
                break (reason, note.to_owned());
            }
        }
        if uses_model && run.iterations == run.max_iterations {
            break (
                StopReason::IterationLimit,
                "已达到本次迭代上限，已取得的书目见下方。".to_owned(),
            );
        }
        // When only the summary decision is left, the ordinary survey has a
        // bounded target. Explicit, potentially very large requests still
        // require model decisions to authorize further pages.
        let reserve_summary = requested == coverage::Coverage::survey()
            && run.tool_calls > 0
            && unmet
            && run.max_iterations - run.iterations == 1;
        let advance = stop_search.is_none() && (pages_without_new_records > 0 || reserve_summary);
        if uses_model && !advance {
            run.iterations += 1;
            match tools.decide(&run, &sources, stop_search.is_none()).await {
                Ok(DecisionReceipt {
                    decision: Decision::ReadNext {},
                    ..
                }) => (),
                Ok(DecisionReceipt {
                    decision: Decision::Finish { .. },
                    ..
                }) if stop_search.is_none()
                    && unmet
                    && (requested.min_sources > 0 || requested.min_pages > 1) => {}
                Ok(DecisionReceipt {
                    decision: Decision::Finish { summary },
                    visible_sources,
                }) => {
                    if sources.is_empty() || summary.trim().is_empty() || summary.len() > 8192 {
                        break (
                            StopReason::ModelError,
                            "模型未基于已取得的书目提供有效总结。".into(),
                        );
                    }
                    if !cites_known_sources(&summary, |id| {
                        (1..=sources.len()).contains(&id)
                            && visible_sources.iter().any(|source| source.id == id)
                    }) {
                        break (
                            StopReason::ModelError,
                            "模型小结需要引用本轮模型上下文中可见的来源编号。".into(),
                        );
                    }
                    synthesis_sources = Some(visible_sources);
                    let mut answer = format!("基于书目元数据的调研小结\n{}", summary.trim());
                    if let Some((reason, note)) =
                        stop_search.filter(|_| unmet || pages_without_new_records >= 3)
                    {
                        answer.push_str(&format!("\n\n{note}已收录 {} 篇。", sources.len()));
                        break (reason, answer);
                    }
                    break (StopReason::Completed, answer);
                }
                Err(error) => {
                    if !error.attempted {
                        run.iterations -= 1;
                    }
                    break (
                        StopReason::ModelError,
                        format!("模型决策中断：{}", error.message),
                    );
                }
            }
        }
        if let Some((reason, note)) = stop_search {
            break (reason, note.to_owned());
        }
        let page_index = run.tool_calls;
        run.tool_calls += 1;
        tools.progress(&run, Phase::Searching);
        let remaining = requested
            .max_sources
            .map(|max| max.saturating_sub(sources.len()));
        if let Some(search) = &mut database_search {
            if let Some((query, filters)) = tools.search_parameters(remaining) {
                search.begin_batch(u64::from(page_index) + 1, query, Some(filters));
            } else {
                search.begin();
            }
            tools.database_progress(search, true);
        }
        let page = match tools.fetch(page_index, offset, remaining).await {
            Ok(page) => {
                if let Some(search) = &mut database_search {
                    search.page(page.records.len());
                }
                tool_status = Some(if sources.is_empty() && page.records.is_empty() {
                    ResearchToolStatus::NoResults
                } else {
                    ResearchToolStatus::Succeeded
                });
                page
            }
            Err(error) => {
                if let Some(search) = &mut database_search {
                    search.stop(SearchStatus::Failed, &error);
                    tools.database_progress(search, false);
                }
                tool_status = Some(ResearchToolStatus::Failed);
                break (StopReason::ToolError, format!("书目检索中断：{error}"));
            }
        };
        let previous_count = sources.len();
        offset = offset.saturating_add(page.advanced_by);
        for citation in page.records {
            if seen_dois.insert(citation.doi_url.to_ascii_lowercase()) {
                sources.push(citation);
                if sources.len() == maximum {
                    break;
                }
            }
        }
        has_more = page.has_more;
        if let Some(search) = &mut database_search {
            search.added += sources.len() - previous_count;
            tools.database_progress(search, false);
        }
        pages_without_new_records = if sources.len() == previous_count {
            pages_without_new_records + 1
        } else {
            0
        };
        if sources.is_empty() && (!uses_model || !has_more) {
            break (
                StopReason::EvidenceExhausted,
                "本次查询未取得含有效题名和 DOI 的书目。".into(),
            );
        }
        if !uses_model {
            break (
                StopReason::LocalOnly,
                "本地模式已完成一次 Crossref 检索。选择模型后可进行迭代调研。".into(),
            );
        }
    };
    run.stop_reason = reason;
    let mut answer = message;
    if !sources.is_empty() {
        answer.push_str("\n\nCrossref 书目来源");
        for (index, source) in sources.iter().enumerate() {
            answer.push_str(&format!("\n\n[{}] {}\n", index + 1, source.title));
            if !source.details.is_empty() {
                answer.push_str(&source.details);
                answer.push('\n');
            }
            answer.push_str(&format!("DOI：{}", source.doi_url));
        }
    }
    let source_providers = tools
        .provider_id()
        .map(|provider| {
            (1..=sources.len())
                .map(|id| SourceProviders::single(id, provider))
                .collect()
        })
        .unwrap_or_default();
    Ok(ResearchOutcome {
        run,
        answer,
        source_urls: sources.into_iter().map(|item| item.doi_url).collect(),
        research_tool: tool_status.map(|status| ResearchToolActivity {
            database_searches: database_search.into_iter().collect(),
            source_providers,
            pubmed_bibliography: None,
            pubmed_read: None,
            dataset_search: None,
            label: tools.tool_label().into(),
            status,
            source_relations: Vec::new(),
            synthesis_sources,
            source_evidence: None,
            can_continue: false,
            continuation_project: None,
        }),
    })
}
