use super::{
    checkpoint::Stage,
    citations::{tracing_requested, LiteratureSearch},
    coverage::Coverage,
    *,
};
use crate::models::literature_paging::{decide, PageAction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

const MAX_PAGES_WITHOUT_NEW_RECORDS: usize = 3;

pub(super) async fn revise_pubmed(
    agent: &DesktopAgent<'_>,
    pages: &mut pubmed::SearchPages<'_>,
    model: &ModelSelection,
    run: &mut AgentRun,
    after_empty: bool,
) -> bool {
    let query = pages.query();
    if run.iterations >= run.max_iterations
        || !query.allows_reformulation()
        || (!after_empty && !query.needs_translation())
        || agent.store.model_for_turn(Some(model)).await.is_err()
    {
        return false;
    }
    let terms = models::reformulate_search(
        "pubmed",
        query.original(),
        after_empty.then(|| query.terms()),
        model,
        || {
            run.iterations += 1;
            agent.report_progress(run, Phase::Thinking, None);
        },
    )
    .await;
    terms
        .ok()
        .flatten()
        .is_some_and(|terms| pages.apply_reformulation(terms).is_ok())
}

pub(super) struct Page {
    pub arxiv_abstracts: BTreeMap<String, String>,
    pub records: Vec<Evidence>,
    pub total: Option<u64>,
    pub has_more: bool,
}

impl Page {
    pub(super) fn single(records: Vec<Evidence>) -> Self {
        Self {
            arxiv_abstracts: Default::default(),
            records,
            total: None,
            has_more: false,
        }
    }
}

/// The next upstream page index and the unconsumed tail of the last page.
/// Update them together only after a successful fetch has delivered its rows.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct SearchProgress {
    #[serde(flatten)]
    pub primary: IndexCursor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<comparison::IndexComparison>,
    #[serde(default)]
    primary_pages_without_new: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subquestions: Option<subquestions::Plan>,
    #[serde(
        default,
        alias = "primary_first_page_error",
        skip_serializing_if = "Option::is_none"
    )]
    pub primary_page_error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct IndexCursor {
    pub next_page: u32,
    pub has_more: bool,
    pub pending: Vec<Evidence>,
    pub last_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source_terms: Option<String>,
    pub pubmed_cursor: Option<pubmed::SearchCursor>,
}

impl Default for IndexCursor {
    fn default() -> Self {
        Self {
            next_page: 0,
            has_more: true,
            pending: Vec::new(),
            last_total: None,
            pubmed_cursor: None,
            source_terms: None,
        }
    }
}

impl SearchProgress {
    pub(super) fn has_started(&self) -> bool {
        if let Some(plan) = &self.subquestions {
            return plan.started();
        }
        self.primary.next_page > 0 || self.primary_page_error.is_some()
    }

    pub(super) fn can_continue(&self) -> bool {
        if let Some(plan) = &self.subquestions {
            return plan.started() && (plan.available(None) || plan.pending_citations());
        }
        self.has_started()
            && (self.primary_available(self.primary.next_page > 0)
                || self.failed_secondary_first_page()
                || self.comparison.as_ref().is_some_and(|c| c.resumable()))
    }

    pub(super) fn failed_secondary_first_page(&self) -> bool {
        self.subquestions.is_none()
            && self.primary.next_page > 0
            && self
                .comparison
                .as_ref()
                .is_some_and(comparison::IndexComparison::failed_first_page)
    }

    fn primary_available(&self, retry_failed_primary: bool) -> bool {
        (self.primary_page_error.is_none() || retry_failed_primary) && self.primary.available()
    }

    fn alternative_after_duplicate_pages(&self) -> Option<&str> {
        self.comparison
            .as_ref()
            .filter(|index| {
                self.primary_pages_without_new >= MAX_PAGES_WITHOUT_NEW_RECORDS
                    && index.can_continue()
            })
            .map(comparison::IndexComparison::label)
    }

    fn stop_reason(&self, reason: StopReason) -> StopReason {
        if matches!(
            reason,
            StopReason::Completed | StopReason::EvidenceExhausted
        ) && self.primary_page_error.is_some()
        {
            StopReason::ToolError
        } else {
            reason
        }
    }

    pub(super) fn secondary_available(&self) -> bool {
        if let Some(plan) = &self.subquestions {
            return self.comparison.as_ref().is_some_and(|c| !c.paused())
                && plan.available(Some(true));
        }
        self.comparison
            .as_ref()
            .is_some_and(|c| c.pending() || c.can_continue())
    }

    pub(super) fn comparison_pending(&self) -> bool {
        if let Some(plan) = &self.subquestions {
            return self.comparison.as_ref().is_some_and(|c| !c.paused())
                && plan.pending_secondary();
        }
        self.comparison
            .as_ref()
            .is_some_and(comparison::IndexComparison::pending)
    }

    /// Completing a source quota can still leave an index or a failed facet without a first receipt.
    pub(super) fn needs_topic_check(&self) -> bool {
        self.comparison_pending()
            || self.failed_secondary_first_page()
            || self
                .subquestions
                .as_ref()
                .is_some_and(subquestions::Plan::needs_first_page_retry)
    }
}

impl IndexCursor {
    // Use the same resolved terms as fetch, including translations, retries
    // and publication windows that were fixed when the search started.
    fn receipt_parameters(&self, call: &Call<'_>) -> (String, Option<String>) {
        let mut query = match call {
            Call::PubmedSearch(pages, _) => pages
                .request_query()
                .unwrap_or_else(|_| "检索式无效".into()),
            Call::Source(_, topic, _) => self.source_terms.as_deref().unwrap_or(topic).to_owned(),
            Call::Custom(_, topic) | Call::WispStudy(_, topic) => (*topic).to_owned(),
            _ => call.input(),
        };
        if models::contains_provider_key(&query) {
            query = "〔已隐藏凭据〕".into();
        }
        let filters = match call {
            Call::Source(_, _, years) => years
                .description()
                .map(|value| format!("{} · {value}", years.label())),
            _ => None,
        };
        (query, filters)
    }

    pub(super) async fn prepare_source_terms(
        &mut self,
        call: &Call<'_>,
        agent: &DesktopAgent<'_>,
        model: &ModelSelection,
        run: &mut AgentRun,
    ) {
        let Call::Source(source, topic, _) = call else {
            return;
        };
        // An existing page offset always uses the exact terms of its first page.
        if self.next_page != 0
            || self.source_terms.is_some()
            || topic.is_ascii()
            || !comparison::is_paper_index(source.id)
        {
            return;
        }
        let Ok(query) = pubmed::Query::new(topic) else {
            return;
        };
        if query.terms() != *topic && pubmed::valid_search_terms(query.terms()) {
            self.source_terms = Some(query.terms().to_owned());
        } else if query.needs_translation()
            && run.max_iterations.saturating_sub(run.iterations) > 1
            && agent.store.model_for_turn(Some(model)).await.is_ok()
        {
            self.source_terms = models::reformulate_search(source.id, topic, None, model, || {
                run.iterations += 1;
                agent.report_progress(run, Phase::Thinking, None);
            })
            .await
            .ok()
            .flatten();
        }
    }

    pub(super) async fn fetch(
        &self,
        call: &mut Call<'_>,
        count: usize,
        report: impl Fn(&str),
    ) -> Result<Page, String> {
        if let (Some(terms), Call::Source(source, _, years)) = (&self.source_terms, &*call) {
            if !pubmed::valid_search_terms(terms) {
                return Err("保存的英文检索词不符合公开检索规则。".into());
            }
            report(&format!("英文检索词 · {terms}"));
            Call::Source(source, terms, *years)
                .fetch(self.next_page, count, report)
                .await
        } else {
            call.fetch(self.next_page, count, report).await
        }
    }

    pub(super) fn available(&self) -> bool {
        self.has_more || !self.pending.is_empty()
    }

    pub(super) fn accept(&mut self, page: Page, call: &Call<'_>) {
        self.has_more = page.has_more && self.next_page < u32::MAX;
        self.next_page = self.next_page.saturating_add(1);
        self.last_total = page.total;
        self.pending = page.records;
        if let Call::PubmedSearch(pages, _) = call {
            self.pubmed_cursor = Some(pages.cursor());
        }
    }

    pub(super) fn take_records(
        &mut self,
        evidence: &mut Vec<Evidence>,
        search: &mut LiteratureSearch,
        maximum: usize,
    ) -> Vec<usize> {
        let mut ids = Vec::new();
        for record in std::mem::take(&mut self.pending) {
            match search.add_bounded(evidence, record, [], maximum) {
                Ok(Some(id)) if !ids.contains(&id) => ids.push(id),
                Err(record) => self.pending.push(record),
                _ => {}
            }
        }
        ids
    }
}

struct PageProgress {
    requested: Coverage,
    pages_read: u32,
    pages_fetched: u32,
    initial_citation_pages: u32,
    new_sources: usize,
    total: Option<u64>,
    has_more: bool,
    next_is_buffered: bool,
    next_uses_comparison: bool,
    allows_openalex_citations: bool,
    explore_citations: bool,
}

enum Next {
    Page(usize),
    Finish(StopReason, Option<String>),
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Retrieved {
    // Private to this retrieval. Do not place additional text in the model
    // observations, pagination cursor or ordinary follow-up evidence.
    #[serde(skip)]
    pub arxiv_abstracts: BTreeMap<String, String>,
    pub evidence: Vec<Evidence>,
    pub research_tool: Option<ResearchToolActivity>,
    #[serde(skip)]
    pub note: Option<String>,
    pub kept_sources: Vec<usize>,
}

impl Retrieved {
    pub(super) fn collect_passages(&mut self, mut page: Page) -> Page {
        let mut total: usize = self.arxiv_abstracts.values().map(String::len).sum();
        for (url, text) in std::mem::take(&mut page.arxiv_abstracts) {
            if total + text.len() <= crate::storage::passages::BYTES
                && !self.arxiv_abstracts.contains_key(&url)
            {
                total += text.len();
                self.arxiv_abstracts.insert(url, text);
            }
        }
        page
    }
    pub(super) fn prepare_bibliography(
        &mut self,
        search: &LiteratureSearch,
        project: Option<&str>,
    ) {
        if let Some(tool) = self.research_tool.as_mut() {
            tool.source_providers = self
                .evidence
                .iter()
                .enumerate()
                .filter(|(_, row)| !row.providers.is_empty())
                .map(|(index, row)| SourceProviders {
                    id: index + 1,
                    providers: row.providers.clone(),
                })
                .collect();
            tool.pubmed_bibliography = search.pubmed_bibliography(project, &self.evidence);
        }
    }

    pub(super) fn topic_search(
        &mut self,
        database: Option<(&str, &str)>,
    ) -> Option<&mut DatabaseSearch> {
        let (id, label) = database?;
        Some(
            self.research_tool
                .as_mut()?
                .search(id, label, SearchKind::Topic),
        )
    }

    pub(super) fn publish_searches(&self, active: Option<(&str, SearchKind)>) {
        if let Some(tool) = &self.research_tool {
            crate::servers::local_console::trace::database_searches(
                &tool.database_searches,
                active,
            );
        }
    }

    pub(super) fn begin_topic(&mut self, call: &Call<'_>, cursor: &IndexCursor) {
        if let Some((id, label)) = call.topic_database() {
            if let Some(row) = self.topic_search(Some((id, label))) {
                let (query, filters) = cursor.receipt_parameters(call);
                row.begin_batch(u64::from(cursor.next_page) + 1, &query, filters);
                self.publish_searches(Some((id, SearchKind::Topic)));
            }
        }
    }

    pub(super) fn admit_topic(
        &mut self,
        call: &Call<'_>,
        cursor: &IndexCursor,
        buffered: bool,
        added: usize,
    ) {
        if let Some(row) = self.topic_search(call.topic_database()) {
            row.added += added;
            if buffered {
                let (query, filters) = cursor.receipt_parameters(call);
                row.cached_batch(u64::from(cursor.next_page), &query, filters, added);
            }
        }
    }

    pub(super) fn append_note(&mut self, note: &str) {
        if let Some(previous) = &mut self.note {
            previous.push('\n');
            previous.push_str(note);
        } else {
            self.note = Some(note.to_owned());
        }
    }

    fn update_kept_sources(&mut self, selected: Vec<usize>, visible: &[usize], limit: Option<u32>) {
        let eligible: HashSet<_> = visible.iter().chain(&self.kept_sources).copied().collect();
        let mut seen = HashSet::new();
        if limit.is_none_or(|n| selected.len() <= n as usize)
            && selected
                .iter()
                .all(|id| eligible.contains(id) && seen.insert(*id))
        {
            self.kept_sources = selected;
        }
    }

    pub(super) fn relations(&self) -> &[kagent_core::agent::research_loop::SourceRelation] {
        self.research_tool
            .as_ref()
            .map_or(&[], |tool| tool.source_relations.as_slice())
    }

    pub(super) async fn collect(
        &mut self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        question: &str,
        allows_openalex_citations: bool,
        survey: bool,
        model: &ModelSelection,
        run: &mut AgentRun,
        requested: Coverage,
        primary_enabled: bool,
        evidence_depth: synthesis_evidence::Depth,
        checkpoint: &mut SearchProgress,
        search: &mut LiteratureSearch,
        saved: &checkpoint::PageCheckpoint<'_>,
    ) -> Result<(), String> {
        // Once the secondary is exhausted, a later turn can retry a committed
        // primary offset without spending the same turn's failover budget on it.
        let retry_failed_primary = checkpoint.primary_page_error.is_some()
            && checkpoint.primary.next_page > 0
            && !checkpoint.secondary_available();
        let mut status = if let Some(error) = checkpoint
            .primary_page_error
            .as_ref()
            .filter(|_| !retry_failed_primary)
        {
            self.note = Some(error.clone());
            ResearchToolStatus::Failed
        } else {
            ResearchToolStatus::Succeeded
        };
        if let Some(activity) = &mut self.research_tool {
            activity.status = status;
            activity.synthesis_sources = None;
            activity.can_continue = false;
            activity.continuation_project = None;
        }
        if requested
            .max_sources
            .is_some_and(|n| self.evidence.len() >= n)
            && !checkpoint.needs_topic_check()
        {
            run.stop_reason = checkpoint.stop_reason(StopReason::Completed);
            return Ok(());
        }
        let initial_citation_pages = search.citation_pages();
        let first_count = match call {
            Call::PubmedSearch(_, count) => *count,
            _ => pubmed::PAGE_SIZE,
        };
        let maximum = requested.max_sources.unwrap_or(usize::MAX);
        let mut count = first_count.min(maximum.saturating_sub(self.evidence.len()));
        // Leave space in a small requested bibliography for an observation
        // from the second index. A one-page budget is entirely for the primary.
        let first_maximum = if checkpoint.primary.next_page == 0
            && checkpoint.comparison_pending()
            && run.max_search_pages != Some(1)
        {
            maximum.saturating_sub(1).max(1)
        } else {
            maximum
        };
        count = count.min(first_maximum);
        let label = call.label();
        let tool = self
            .research_tool
            .get_or_insert_with(|| ResearchToolActivity {
                database_searches: Vec::new(),
                source_providers: Vec::new(),
                pubmed_bibliography: None,
                pubmed_read: None,
                dataset_search: None,
                label: label.into(),
                status: ResearchToolStatus::Succeeded,
                source_relations: Vec::new(),
                synthesis_sources: None,
                source_evidence: None,
                can_continue: false,
                continuation_project: None,
            });
        let partial_history = checkpoint.has_started() && tool.database_searches.is_empty();
        let database = call.topic_database();
        if let Some((id, title)) = database {
            let row = tool.search(id, title, SearchKind::Topic);
            row.partial_history |= partial_history;
            if !primary_enabled && checkpoint.primary.available() {
                row.stop(SearchStatus::Skipped, "主库已关闭，跳过本次检索。");
            }
        }
        if let Some(index) = &checkpoint.comparison {
            let row = tool.search(index.index(), index.label(), SearchKind::Topic);
            row.partial_history |= partial_history;
            if index.paused() {
                row.stop(SearchStatus::Skipped, "补充库已关闭，跳过本次检索。");
            }
        }
        if let Some((index, reason)) = saved.skipped_secondary {
            tool.search(index, comparison::index_label(index), SearchKind::Topic)
                .stop(SearchStatus::Skipped, reason);
        }
        self.publish_searches(None);
        if checkpoint.subquestions.is_some() {
            return subquestions::collect(
                agent,
                call,
                question,
                model,
                run,
                requested,
                evidence_depth,
                checkpoint,
                search,
                self,
                saved,
            )
            .await;
        }
        let mut pages_read: u32 = 0;
        let mut pages_fetched: u32 = 0;
        let explore_citations = survey || tracing_requested(question);
        let mut consecutive_empty_pages = 0;
        let mut primary_stalled = checkpoint.alternative_after_duplicate_pages().is_some();
        if !checkpoint.has_started() {
            checkpoint
                .primary
                .prepare_source_terms(call, agent, model, run)
                .await;
        }
        let preflight = match call {
            Call::PubmedSearch(pages, _)
                if !checkpoint.has_started() && pages.query().needs_translation() =>
            {
                revise_pubmed(agent, pages, model, run, false).await;
                true
            }
            Call::Source(..) => true,
            _ => false,
        };
        let mut retried_zero_results = false;
        let (reason, note) = loop {
            let primary_available = primary_enabled
                && !primary_stalled
                && checkpoint.primary_available(retry_failed_primary);
            if !primary_enabled && !checkpoint.secondary_available() {
                break (StopReason::EvidenceExhausted, None);
            }
            if !primary_available && checkpoint.comparison.as_ref().is_some_and(|c| c.paused()) {
                break (StopReason::EvidenceExhausted, None);
            }
            let started = checkpoint.has_started();
            let pending = checkpoint
                .comparison
                .as_mut()
                .filter(|c| started && c.should_read_next(primary_available, &checkpoint.primary));
            let added = if let Some(comparison) = pending {
                let remote_page = !comparison.buffered();
                if remote_page
                    && run.max_search_pages.is_some_and(|limit| {
                        pages_fetched
                            .saturating_add(search.citation_pages() - initial_citation_pages)
                            >= limit
                    })
                {
                    let step = if comparison.pending() {
                        "补充检索尚未执行"
                    } else {
                        "仍有下一批题录可继续检索"
                    };
                    if comparison.pending() {
                        if let Some(row) =
                            self.topic_search(Some((comparison.index(), comparison.label())))
                        {
                            row.stop(SearchStatus::Skipped, "已达到本次检索页数上限。");
                        }
                    }
                    break (
                        StopReason::SearchPageLimit,
                        Some(format!(
                            "已达到本次检索页数上限，{} {step}。",
                            comparison.label()
                        )),
                    );
                }
                let size = if comparison.pending() {
                    pubmed::PAGE_SIZE
                } else {
                    count
                };
                let result = comparison
                    .collect(
                        call,
                        checkpoint.primary.source_terms.as_deref(),
                        agent,
                        model,
                        run,
                        search,
                        self,
                        maximum,
                        size,
                        evidence_depth.minimum_abstracts().is_some(),
                    )
                    .await;
                let added = match result {
                    Ok(Some(added)) => added,
                    Ok(None) => {
                        if let Some(row) =
                            self.topic_search(Some((comparison.index(), comparison.label())))
                        {
                            row.stop(SearchStatus::Skipped, "补充库已关闭，跳过本次检索。");
                        }
                        self.publish_searches(None);
                        continue;
                    }
                    Err(message) => {
                        if let Some(row) =
                            self.topic_search(Some((comparison.index(), comparison.label())))
                        {
                            row.stop(SearchStatus::Failed, &message);
                        }
                        self.publish_searches(None);
                        if comparison.pending() || comparison.can_continue() || !primary_available {
                            status = ResearchToolStatus::Failed;
                            break (StopReason::ToolError, Some(message));
                        }
                        self.note = Some(message);
                        0
                    }
                };
                pages_fetched += u32::from(remote_page);
                pages_read += 1;
                let secondary_available = comparison.can_continue();
                let secondary_label = comparison.label();
                saved
                    .save(self, checkpoint, search, run, Stage::Retrieval)
                    .await?;
                if added == 0 && !primary_available && secondary_available {
                    consecutive_empty_pages += 1;
                    if consecutive_empty_pages >= MAX_PAGES_WITHOUT_NEW_RECORDS {
                        break (
                            StopReason::EvidenceExhausted,
                            Some(format!(
                                "{} 连续 {consecutive_empty_pages} 批未取得新题录。",
                                secondary_label
                            )),
                        );
                    }
                } else {
                    consecutive_empty_pages = 0;
                }
                if self.evidence.is_empty() && !primary_available && !secondary_available {
                    if checkpoint.primary_page_error.is_some() {
                        break (
                            StopReason::ToolError,
                            Some(format!("{secondary_label} 未返回匹配题录。")),
                        );
                    }
                    status = ResearchToolStatus::NoResults;
                    break (
                        StopReason::EvidenceExhausted,
                        Some("两个文献索引均未返回匹配题录。".into()),
                    );
                }
                added
            } else {
                let buffered = !checkpoint.primary.pending.is_empty();
                if !buffered && !checkpoint.primary.has_more {
                    break (
                        StopReason::EvidenceExhausted,
                        Some("已读完当前来源的匹配题录。".into()),
                    );
                }
                let page_index = checkpoint.primary.next_page;
                let page_number = u64::from(page_index) + 1;
                let command = if buffered {
                    format!("{label} · 补入第 {page_index} 批剩余题录")
                } else if page_index == 0 {
                    label.to_owned()
                } else {
                    format!("{label} · 第 {page_number} 批")
                };
                let op = match agent.console.start(Source::Research, &command) {
                    Ok(op) => op,
                    Err(error) => {
                        if let Some(row) = self.topic_search(database) {
                            row.stop(SearchStatus::Skipped, &error);
                        }
                        status = ResearchToolStatus::Failed;
                        break (StopReason::ToolError, Some(error));
                    }
                };
                op.append(&call.input());
                if page_index > 0 || preflight || retried_zero_results {
                    if let Err(error) = call.recheck_source(agent).await {
                        if let Some(row) = self.topic_search(database) {
                            row.stop(SearchStatus::Skipped, &error);
                        }
                        op.finish(Err(&error));
                        status = ResearchToolStatus::Failed;
                        break (StopReason::ToolError, Some(error));
                    }
                }
                if !buffered {
                    self.begin_topic(call, &checkpoint.primary);
                    run.tool_calls += 1;
                    pages_fetched = pages_fetched.saturating_add(1);
                    agent.report_progress(run, Phase::Searching, Some(&command));
                    let page = match checkpoint
                        .primary
                        .fetch(call, count, |message| op.append(message))
                        .await
                    {
                        Ok(page) => {
                            if let Some(row) = self.topic_search(database) {
                                row.page(page.records.len());
                            }
                            page
                        }
                        Err(error) => {
                            if let Some(row) = self.topic_search(database) {
                                row.stop(SearchStatus::Failed, &error);
                            }
                            self.publish_searches(None);
                            op.finish(Err(&error));
                            status = ResearchToolStatus::Failed;
                            if !checkpoint.secondary_available() {
                                break (StopReason::ToolError, Some(error));
                            }
                            // Continue the comparison within the same page budget.
                            // The failed request did not advance the primary cursor.
                            let note = format!("{command}未完成。{error}");
                            checkpoint.primary_page_error = Some(note.clone());
                            self.note = Some(note);
                            if let Call::PubmedSearch(pages, _) = call {
                                checkpoint.primary.pubmed_cursor = Some(pages.cursor());
                            }
                            continue;
                        }
                    };
                    if page_index == 0
                        && page.total == Some(0)
                        && page.records.is_empty()
                        && !retried_zero_results
                        && checkpoint.comparison.is_none()
                        && run
                            .max_search_pages
                            .is_none_or(|limit| pages_fetched < limit)
                    {
                        if let Call::PubmedSearch(pages, _) = call {
                            self.publish_searches(None);
                            if revise_pubmed(agent, pages, model, run, true).await {
                                retried_zero_results = true;
                                op.no_results("原检索式没有匹配题录，使用调整后的检索词重试。");
                                continue;
                            }
                        }
                    }
                    checkpoint.primary_page_error = None;
                    checkpoint.primary.accept(self.collect_passages(page), call);
                }
                pages_read = pages_read.saturating_add(1);
                let previous = self.evidence.len();
                let admission_limit = if checkpoint.comparison_pending() {
                    first_maximum
                } else {
                    maximum
                };
                checkpoint
                    .primary
                    .take_records(&mut self.evidence, search, admission_limit);
                let has_more = checkpoint.primary.available();
                let collected = self.evidence.len();
                let added = collected - previous;
                if !buffered && checkpoint.comparison.is_some() {
                    checkpoint.primary_pages_without_new = if added == 0 {
                        checkpoint
                            .primary_pages_without_new
                            .saturating_add(1)
                            .min(MAX_PAGES_WITHOUT_NEW_RECORDS)
                    } else {
                        0
                    };
                }
                self.admit_topic(call, &checkpoint.primary, buffered, added);
                saved
                    .save(self, checkpoint, search, run, Stage::Retrieval)
                    .await?;
                if added == 0 {
                    if let Some(index) = checkpoint.alternative_after_duplicate_pages() {
                        primary_stalled = true;
                        consecutive_empty_pages = 0;
                        op.no_results(&format!("主库连续 {MAX_PAGES_WITHOUT_NEW_RECORDS} 批没有新增题录，下一批改查 {index}。"));
                        continue;
                    }
                    if checkpoint
                        .comparison
                        .as_ref()
                        .is_some_and(|index| index.should_read_next(has_more, &checkpoint.primary))
                    {
                        op.no_results("本批未取得新的可用题录。");
                        continue;
                    }
                    consecutive_empty_pages += 1;
                    if has_more {
                        let reached_limit = run.max_search_pages.is_some_and(|max| {
                            pages_fetched
                                .saturating_add(search.citation_pages() - initial_citation_pages)
                                >= max
                        });
                        let note = if reached_limit {
                            format!("已达到本次检索页数上限，收录 {collected} 篇。")
                        } else if consecutive_empty_pages >= MAX_PAGES_WITHOUT_NEW_RECORDS {
                            format!("连续 {consecutive_empty_pages} 批未取得新的题录，已收录 {collected} 篇。")
                        } else {
                            op.no_results("本批没有新的可用题录，继续读取下一批。");
                            continue;
                        };
                        op.no_results(&format!("本批没有新的可用题录。{note}"));
                        if collected == 0 {
                            status = ResearchToolStatus::NoResults;
                        }
                        let reason = if reached_limit {
                            StopReason::SearchPageLimit
                        } else {
                            StopReason::EvidenceExhausted
                        };
                        break (reason, Some(note));
                    }
                    let message = if previous > 0 {
                        format!("本批没有新的题录，已保留 {previous} 篇。")
                    } else if let Call::PubmedSearch(pages, _) = call {
                        pages.query().empty_message()
                    } else {
                        "文献工具没有返回匹配资料。".into()
                    };
                    op.no_results(&message);
                    if previous == 0 {
                        status = ResearchToolStatus::NoResults;
                    }
                    break (StopReason::EvidenceExhausted, Some(message));
                }
                consecutive_empty_pages = 0;
                let mut coverage = format!("本批新增 {added} 条，累计取得 {collected} 条");
                if let Some(total) = checkpoint.primary.last_total {
                    coverage.push_str(&format!("，检索共匹配 {total} 条"));
                }
                if collected < requested.min_sources {
                    coverage.push_str(&format!(
                        "，距离本次检索目标 {} 篇还差 {} 篇",
                        requested.min_sources,
                        requested.min_sources - collected
                    ));
                } else if has_more && pages_read < requested.min_pages {
                    coverage.push_str(&format!("，主题调研需至少核对 {} 批", requested.min_pages));
                }
                op.append(&coverage);
                for (index, row) in self.evidence[previous..].iter().enumerate() {
                    op.append(&row.console_output(previous + index + 1));
                }
                op.finish(Ok(""));
                if checkpoint.comparison_pending() {
                    continue;
                }
                added
            };
            let primary_available = primary_enabled
                && !primary_stalled
                && checkpoint.primary_available(retry_failed_primary);
            let next_secondary = checkpoint
                .comparison
                .as_ref()
                .filter(|c| c.should_read_next(primary_available, &checkpoint.primary));
            let progress = PageProgress {
                requested,
                pages_read,
                pages_fetched,
                initial_citation_pages,
                new_sources: added,
                total: match next_secondary {
                    Some(c) => c.total(),
                    None => checkpoint.primary.last_total,
                },
                has_more: primary_available || next_secondary.is_some(),
                next_is_buffered: (primary_available && !checkpoint.primary.pending.is_empty())
                    || next_secondary.is_some_and(|c| c.buffered()),
                next_uses_comparison: next_secondary.is_some(),
                allows_openalex_citations,
                explore_citations,
            };
            match self
                .review_page(
                    agent, call, run, question, model, progress, search, checkpoint, saved,
                )
                .await
            {
                Next::Page(size) => count = size.min(maximum - self.evidence.len()),
                Next::Finish(reason, note) => {
                    if reason == StopReason::ToolError {
                        status = ResearchToolStatus::Failed;
                    }
                    break (reason, note);
                }
            }
        };
        run.stop_reason = checkpoint.stop_reason(reason);
        let note = if self.evidence.len() < requested.min_sources {
            let target = if requested == Coverage::survey() {
                "本次主题调研的默认初筛目标为"
            } else {
                "本次至少需要"
            };
            let shortfall = format!(
                "{target} {} 篇，实际收录 {} 篇。",
                requested.min_sources,
                self.evidence.len()
            );
            Some(match note {
                Some(reason) => format!("{reason}{shortfall}"),
                None => shortfall,
            })
        } else {
            note
        };
        if let Some(note) = note {
            self.append_note(&note);
        }
        if !primary_enabled && checkpoint.primary.available() {
            self.append_note(&format!("{label} 已关闭，重新启用后可从原位置继续。"));
        }
        if let Some(comparison) = checkpoint.comparison.as_ref().filter(|c| c.paused()) {
            self.append_note(&format!(
                "{} 已关闭，已跳过本轮补充检索。重新启用后可继续。",
                comparison.label()
            ));
        }
        if let Some(tool) = &mut self.research_tool {
            tool.status = status;
        }
        Ok(())
    }

    pub(super) async fn review_facet_citations(
        &mut self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        model: &ModelSelection,
        run: &mut AgentRun,
        question: &str,
        requested: Coverage,
        topic_pages: u32,
        initial_citation_pages: u32,
        search: &mut LiteratureSearch,
        checkpoint: &SearchProgress,
        saved: &checkpoint::PageCheckpoint<'_>,
    ) -> (StopReason, Option<String>) {
        let progress = PageProgress {
            requested,
            pages_read: topic_pages,
            pages_fetched: topic_pages,
            initial_citation_pages,
            new_sources: 0,
            total: None,
            has_more: false,
            next_is_buffered: false,
            next_uses_comparison: false,
            allows_openalex_citations: true,
            explore_citations: true,
        };
        match self
            .review_page(
                agent, call, run, question, model, progress, search, checkpoint, saved,
            )
            .await
        {
            Next::Finish(reason, note) => (reason, note),
            Next::Page(_) => unreachable!("this phase only reviews citation candidates"),
        }
    }

    async fn review_page(
        &mut self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        run: &mut AgentRun,
        question: &str,
        model: &ModelSelection,
        mut progress: PageProgress,
        search: &mut LiteratureSearch,
        checkpoint: &SearchProgress,
        saved: &checkpoint::PageCheckpoint<'_>,
    ) -> Next {
        let requested = progress.requested;
        loop {
            let comparison = checkpoint.comparison.as_ref();
            let collected = self.evidence.len();
            let at_maximum = requested.max_sources.is_some_and(|n| collected >= n);
            let needs_more =
                collected < requested.min_sources || progress.pages_read < requested.min_pages;
            let citation_pages = search.citation_pages() - progress.initial_citation_pages;
            let pages_used = progress.pages_fetched.saturating_add(citation_pages);
            let remaining_pages = run
                .max_search_pages
                .unwrap_or(u32::MAX)
                .saturating_sub(pages_used);
            let capped = remaining_pages == 0
                && !progress.next_is_buffered
                && (progress.has_more || citation_pages > 0);
            let can_read_next = progress.has_more && !capped && !at_maximum;
            let end_of_pages = || {
                if at_maximum {
                    Next::Finish(StopReason::Completed, None)
                } else if capped {
                    Next::Finish(
                        StopReason::SearchPageLimit,
                        Some(format!("已达到本次检索页数上限，收录 {collected} 篇。")),
                    )
                } else if collected < requested.min_sources {
                    Next::Finish(
                        StopReason::EvidenceExhausted,
                        Some("已读完当前来源的匹配题录。".into()),
                    )
                } else {
                    Next::Finish(StopReason::Completed, None)
                }
            };
            let window = observations(
                &self.evidence,
                run.max_context_sources,
                question,
                None,
                ObservationWindow::Review(&self.kept_sources),
                self.relations(),
            );
            let visible: Vec<usize> = window
                .iter()
                .filter_map(|row| row["id"].as_u64().map(|id| id as usize))
                .collect();
            let available: Vec<usize> = if let Call::PubmedSearch(pages, _) = call {
                visible
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.evidence[*id - 1]
                            .pmid
                            .as_deref()
                            .is_some_and(|pmid| pages.can_read_abstract(pmid))
                            && !search.abstracts_attempted.contains(id)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let mut citation_sources = if progress.allows_openalex_citations
                && !at_maximum
                && (can_read_next
                    || !available.is_empty()
                    || progress.explore_citations
                    || citation_pages > 0)
            {
                search.candidates(&window, &self.evidence, remaining_pages)
            } else {
                Vec::new()
            };
            if let Some(plan) = &checkpoint.subquestions {
                citation_sources.retain(|candidate| plan.topic_seed(candidate.id));
            }
            if !citation_sources.is_empty()
                && !ExtensionPreferences::load(agent.store)
                    .await
                    .is_ok_and(|prefs| prefs.enabled("openalex"))
            {
                citation_sources.clear();
            }
            if !can_read_next && available.is_empty() && citation_sources.is_empty() {
                return end_of_pages();
            }
            let remaining = requested.min_sources.saturating_sub(collected);
            let next_batch = if remaining == 0 {
                pubmed::PAGE_SIZE
            } else {
                remaining.min(pubmed::PAGE_SIZE)
            };
            // The last model call is for synthesis. A topic survey can still
            // use its existing cursor to reach the default coverage without
            // spending another model call. Source, stop and page limits apply.
            if run.max_iterations.saturating_sub(run.iterations) <= 1 {
                if requested == Coverage::survey() {
                    if needs_more && can_read_next {
                        return Next::Page(next_batch);
                    }
                    if !needs_more {
                        return Next::Finish(StopReason::Completed, None);
                    }
                    return end_of_pages();
                }
                return Next::Finish(
                    StopReason::IterationLimit,
                    Some(format!("已在本次运行预算内收录 {collected} 篇。")),
                );
            }
            let next_index = comparison.filter(|_| progress.next_uses_comparison);
            let mut context = json!({
                "minimum_sources":requested.min_sources, "maximum_sources":requested.max_sources, "minimum_pages":requested.min_pages,
                "source":next_index.map_or_else(|| call.label(), |c| c.label()), "pages_read":progress.pages_read, "source_count":collected,
                "total_matches":progress.total, "new_sources":progress.new_sources, "supports_count":next_index.map_or(matches!(call, Call::PubmedSearch(..)), |c| c.is_pubmed()),
                "can_read_next":can_read_next, "available_abstract_sources": available,
                "available_citation_sources":citation_sources, "last_citation_search":search.last_expansion,
                "search_pages_used":pages_used,
                "max_context_sources":run.max_context_sources, "kept_sources":self.kept_sources,
                "observations":window,
            });
            if let Some(plan) = &checkpoint.subquestions {
                context["subquestions"] = plan.context(&window);
            } else if let Some(comparison) = comparison {
                context["index_comparison"] = comparison.model_context(&window);
            }
            let years = call.publication_years();
            if years.is_restricted() {
                context["publication_years"] = json!(years);
            }
            let decision = match agent.store.model_for_turn(Some(model)).await {
                Ok(_) => {
                    decide(question, context, model, || {
                        run.iterations += 1;
                        agent.report_progress(run, Phase::Thinking, None);
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let action = decision.map(|decision| {
                if let Some(selected) = decision.keep_sources {
                    self.update_kept_sources(selected, &visible, run.max_context_sources);
                }
                decision.action
            });
            match action {
                Ok(PageAction::ReadNext { count: requested }) if can_read_next => {
                    return Next::Page(requested.unwrap_or(pubmed::PAGE_SIZE));
                }
                Ok(PageAction::ReadNext { .. }) => {
                    return end_of_pages();
                }
                Ok(PageAction::ReadAbstracts { source_ids }) => {
                    let ids: HashSet<_> = source_ids.iter().copied().collect();
                    if !(1..=pubmed::PAGE_SIZE).contains(&source_ids.len())
                        || ids.len() != source_ids.len()
                        || !ids.iter().all(|id| available.contains(id))
                    {
                        return Next::Finish(
                            StopReason::ModelError,
                            Some("模型选择的摘要编号无效、不可见或已读取。".into()),
                        );
                    }
                    let result = self
                        .read_abstracts(agent, call, run, search, &source_ids)
                        .await;
                    if let Err(error) = saved
                        .save(self, checkpoint, search, run, Stage::Retrieval)
                        .await
                        .and(result)
                    {
                        return Next::Finish(StopReason::ToolError, Some(error));
                    }
                    progress.new_sources = 0;
                }
                Ok(PageAction::FollowCitations {
                    source_id,
                    direction,
                }) => {
                    if !citation_sources
                        .iter()
                        .any(|entry| entry.id == source_id && entry.directions.contains(&direction))
                    {
                        return Next::Finish(
                            StopReason::ModelError,
                            Some("引文来源编号或方向不可用、已查询或超出本次预算。".into()),
                        );
                    }
                    let result = search
                        .follow(
                            agent,
                            self,
                            run,
                            source_id,
                            direction,
                            requested.max_sources.unwrap_or(usize::MAX),
                            call.publication_years(),
                        )
                        .await;
                    if let Err(error) = saved
                        .save(self, checkpoint, search, run, Stage::Retrieval)
                        .await
                        .and(result)
                    {
                        return Next::Finish(StopReason::ToolError, Some(error));
                    }
                    progress.new_sources = self.evidence.len() - collected;
                }
                Ok(PageAction::Finish {}) if needs_more && can_read_next => {
                    return Next::Page(next_batch);
                }
                Ok(PageAction::Finish {}) if needs_more => return end_of_pages(),
                Ok(PageAction::Finish {}) => return Next::Finish(StopReason::Completed, None),
                Err(error) => {
                    return Next::Finish(
                        StopReason::ModelError,
                        Some(format!("未能判断是否继续检索。{error}")),
                    )
                }
            }
        }
    }

    pub(super) async fn read_abstracts(
        &mut self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        run: &mut AgentRun,
        search: &mut LiteratureSearch,
        source_ids: &[usize],
    ) -> Result<(), String> {
        let Call::PubmedSearch(pages, _) = call else {
            return Err("当前来源无法读取 PubMed 摘要。".into());
        };
        if !ExtensionPreferences::load(agent.store)
            .await?
            .enabled("pubmed")
        {
            return Err("PubMed MCP 已关闭，摘要补读已暂停。".into());
        }
        let pmids = source_ids
            .iter()
            .map(|id| {
                self.evidence[id - 1]
                    .pmid
                    .as_deref()
                    .ok_or("来源缺少 PMID。")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let label = "PubMed MCP · 选读摘要";
        let op = agent.console.start(Source::Research, label)?;
        op.append(&format!("PMID · {}", pmids.join("、")));
        run.tool_calls += 1;
        agent.report_progress(run, Phase::Searching, Some(label));
        let batch = match pages.read_abstracts(&pmids).await {
            Ok(batch) => batch,
            Err(error) => {
                op.finish(Err(&error));
                return Err(error);
            }
        };
        op.append(&format!(
            "复用检索回执 {} 条，按 PMID 补取 {} 条",
            source_ids.len() - batch.fetched,
            batch.fetched
        ));
        let mut conflict = None;
        for (id, record) in source_ids.iter().zip(batch.records) {
            let record = match record {
                Ok(record) => record,
                Err(error) => {
                    op.append(&error);
                    if batch.lookup_error.is_none() {
                        self.append_note(&error);
                    }
                    continue;
                }
            };
            if let Err(error) = search.include_abstract(&mut self.evidence, *id, record) {
                // The unverified response must not re-enter through the synthesis cache.
                if let Some(pmid) = self.evidence[id - 1].pmid.as_deref() {
                    pages.discard_abstract(pmid);
                }
                op.append(&error);
                conflict = Some(error);
                continue;
            }
            op.append(&self.evidence[id - 1].console_output(*id));
        }
        if let Some(error) = batch.lookup_error.or(conflict) {
            op.finish(Err(&error));
            return Err(error);
        }
        op.finish(Ok(""));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(id: usize) -> Evidence {
        Evidence {
            bibliography: Default::default(),
            wisp_study: None,
            identity_urls: Vec::new(),
            providers: vec!["crossref".into()],
            pmid: None,
            locator: format!("文献 {id}"),
            level: "题录".into(),
            title: format!("Paper {id}"),
            text: None,
            urls: vec![format!("https://doi.org/10.1234/{id}")],
        }
    }

    #[test]
    fn a_limited_final_page_can_finish_from_the_persisted_tail_without_advancing() {
        let mut checkpoint = SearchProgress {
            primary: IndexCursor {
                next_page: 1,
                has_more: false,
                pending: [1, 2, 2, 3, 1].map(paper).into(),
                last_total: Some(4),
                pubmed_cursor: None,
                source_terms: None,
            },
            ..SearchProgress::default()
        };
        let mut search = LiteratureSearch::default();
        let mut evidence = Vec::new();
        checkpoint
            .primary
            .take_records(&mut evidence, &mut search, 1);
        assert!(checkpoint.can_continue());
        assert_eq!(checkpoint.primary.pending.len(), 3);
        let mut reopened: SearchProgress = serde_json::from_value(json!(checkpoint)).unwrap();
        reopened.primary.take_records(&mut evidence, &mut search, 3);
        assert_eq!(
            evidence
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Paper 1", "Paper 2", "Paper 3"]
        );
        assert_eq!(reopened.primary.next_page, 1);
        assert!(!reopened.can_continue());
        assert!(!SearchProgress::default().can_continue());
    }

    #[test]
    fn duplicate_rows_after_the_limit_do_not_offer_an_empty_continuation() {
        let mut checkpoint = SearchProgress {
            primary: IndexCursor {
                next_page: 1,
                has_more: false,
                pending: [1, 2, 1, 2].map(paper).into(),
                ..IndexCursor::default()
            },
            ..SearchProgress::default()
        };
        checkpoint
            .primary
            .take_records(&mut Vec::new(), &mut LiteratureSearch::default(), 2);
        assert!(!checkpoint.can_continue());
    }
}
