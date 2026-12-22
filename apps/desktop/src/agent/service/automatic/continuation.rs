use super::super::source_followup;
use super::{citations::LiteratureSearch, coverage::Coverage, retrieval::SearchProgress, *};
use crate::projects::literature_summary::reference_sources;
use kagent_core::chat::{Action, Conversation};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Origin {
    pub question: String,
    pub(super) source: String,
    query: String,
    #[serde(default, skip_serializing_if = "years_unrestricted")]
    publication_years: PublicationYears,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved_on: Option<NaiveDate>,
    pub skill: Option<String>,
    pub survey: bool,
}

fn years_unrestricted(years: &PublicationYears) -> bool {
    !years.is_restricted()
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct SearchState {
    pub collected: Retrieved,
    pub progress: SearchProgress,
    pub search: LiteratureSearch,
    pub outstanding: Option<Coverage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_abstract_review: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_delivery: bool,
}

impl SearchState {
    pub(super) fn resume_abstracts_only(&self) -> bool {
        self.pending_abstract_review && !self.progress.can_continue()
    }

    pub(super) fn next_intent(&self, question: &str) -> Option<ContinuationIntent> {
        if !self.progress.has_started() {
            return None;
        }
        if self.pending_abstract_review
            && (self.pending_delivery || !self.progress.can_continue())
            && coverage::abstract_minimum(question)
                .is_some_and(|minimum| self.collected.evidence.len() >= minimum)
        {
            return Some(ContinuationIntent::ReviewAbstracts);
        }
        if self.pending_delivery {
            return Some(ContinuationIntent::Synthesize);
        }
        self.progress
            .can_continue()
            .then_some(ContinuationIntent::Search)
    }
}

#[derive(Deserialize)]
pub(in crate::agent::service) struct Checkpoint {
    pub(super) origin: Origin,
    pub(super) state: SearchState,
}

/// Enrich the same source in the resumable search before the read is saved.
/// Recheck the checkpoint's own IDs so malformed state cannot misattribute an abstract.
pub(in crate::agent::service) fn include_numbered_abstract(
    mut checkpoint: Checkpoint,
    project: Option<&str>,
    number: usize,
    article: &pubmed::Evidence,
) -> Result<Value, String> {
    let state = &mut checkpoint.state;
    let mapping = state
        .search
        .pubmed_bibliography(project, &state.collected.evidence);
    if mapping.as_ref().and_then(|bib| bib.pmid(number)) != Some(article.id.as_str()) {
        return Err("保存的检索与当前文献编号不一致，请重新查询。".into());
    }
    let row = &mut state.collected.evidence[number - 1];
    row.bibliography.fill_missing(&article.bibliography);
    row.record_provider("pubmed");
    row.level = if article.text.is_some() {
        "摘要"
    } else {
        "题录（未收录摘要）"
    }
    .into();
    row.text.clone_from(&article.text);
    for url in article.source_urls() {
        if !row.urls.contains(&url) {
            row.urls.push(url);
        }
    }
    state.search.abstracts_attempted.insert(number);
    if article.text.is_some() {
        state.collected.kept_sources.retain(|&id| id != number);
        state.collected.kept_sources.insert(0, number);
    }
    Ok(json!({"status":"ready","origin":checkpoint.origin,"state":checkpoint.state}))
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Saved {
    Ready(Checkpoint),
    Exhausted { source: String },
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ContinuationIntent {
    Search,
    ReviewAbstracts,
    Synthesize,
}

impl ContinuationIntent {
    pub(super) fn instruction(self) -> &'static str {
        match self {
            Self::Search => "可从这条回执继续检索。",
            Self::ReviewAbstracts => "可从这条回执继续核对已收录文献的摘要。",
            Self::Synthesize => "可从这条回执继续整理已保存的检索结果。",
        }
    }

    pub(crate) fn from_cursor(payload: &Value) -> Option<Self> {
        let Saved::Ready(checkpoint) = Saved::deserialize(payload).ok()? else {
            return None;
        };
        checkpoint.state.next_intent(&checkpoint.origin.question)
    }
}

pub(super) fn request_binding(
    agent: &DesktopAgent<'_>,
    model: &ModelSelection,
    predecessor: Option<&str>,
) -> String {
    let base = binding(agent, model);
    match predecessor {
        Some(id) => json!([base, "continue_from", id]).to_string(),
        None => base,
    }
}

impl Origin {
    fn matches_topic(&self, topic: &str) -> bool {
        if self.query.eq_ignore_ascii_case(topic) {
            return true;
        }
        if !self.publication_years.is_restricted() || self.query.is_empty() {
            return false;
        }
        let topic = topic.to_ascii_lowercase();
        let query = self.query.to_ascii_lowercase();
        let Some((before, after)) = topic.split_once(query.as_str()) else {
            return false;
        };
        let before = before.trim_end();
        let before = before.strip_suffix("关于").unwrap_or(before);
        let after = after.trim_start();
        let after = LITERATURE_SUFFIXES
            .iter()
            .find_map(|suffix| after.strip_prefix(suffix))
            .unwrap_or(after);
        let requested_on = self.resolved_on.unwrap_or_else(local_today);
        PublicationYears::from_date_clauses_on([before, after], requested_on)
            .is_some_and(|years| years.date_bounds() == self.publication_years.date_bounds())
    }

    pub(super) fn from_call(
        call: &Call<'_>,
        question: &str,
        skill: Option<String>,
        survey: bool,
        requested_on: NaiveDate,
    ) -> Option<Self> {
        let (source, query) = match call {
            Call::PubmedSearch(pages, _) => ("pubmed", pages.query().original()),
            Call::Source(source, query, _) if sources::supports_paging(source) => {
                (source.id, *query)
            }
            _ => return None,
        };
        let years = call.publication_years();
        Some(Self {
            question: question.into(),
            source: source.into(),
            query: query.into(),
            publication_years: years,
            resolved_on: years.has_precise_dates().then_some(requested_on),
            skill,
            survey,
        })
    }

    pub(super) fn restore<'a>(
        &'a self,
        state: &SearchState,
        catalog: &Catalog,
    ) -> Result<Call<'a>, String> {
        validate_query(&self.query, &self.question)?;
        let years = self.publication_years.validate()?;
        if years.has_precise_dates() != self.resolved_on.is_some()
            || years
                != PublicationYears::from_question_on(
                    &self.question,
                    self.resolved_on.unwrap_or_else(local_today),
                )?
        {
            return Err(format!(
                "保存的检索回执未应用当前{}条件，请按原条件重新检索。",
                years.label()
            ));
        }
        let count = state.collected.evidence.len();
        if state.progress.subquestions.as_ref().is_some_and(|plan| {
            !plan.valid(
                &self.question,
                &self.query,
                state.progress.comparison.is_some(),
                count,
            )
        }) {
            return Err("保存的分题检索计划与原问题或文献编号不符。".into());
        }
        let primary = &state.progress.primary;
        let primary_failed = state.progress.primary_page_error.is_some();
        let first_page_failed = primary_failed && primary.next_page == 0;
        let using_secondary = state.progress.secondary_available();
        let reviewing_citations = state
            .progress
            .subquestions
            .as_ref()
            .is_some_and(|p| p.pending_citations());
        if state.next_intent(&self.question).is_none()
            || !state.search.valid_for(count)
            || (primary_failed && (!primary.has_more || !primary.pending.is_empty()))
            || (first_page_failed && primary.last_total.is_some())
            || state
                .collected
                .kept_sources
                .iter()
                .any(|id| !(1..=count).contains(id))
        {
            return Err("保存的文献续检位置无效，请重新发送原检索主题。".into());
        }
        if self.source == "pubmed" {
            if !catalog.pubmed
                && !using_secondary
                && !reviewing_citations
                && !state.pending_delivery
            {
                return Err("PubMed MCP 已关闭，启用后可从原位置继续。".into());
            }
            if state.progress.subquestions.is_some() {
                let pages = pubmed::SearchPages::new(pubmed::Query::new(&self.query)?)
                    .with_publication_years(years);
                return Ok(Call::PubmedSearch(pages, pubmed::PAGE_SIZE));
            }
            let cursor = primary
                .pubmed_cursor
                .as_ref()
                .filter(|c| {
                    c.query() == self.query
                        && c.has_more() == primary.has_more
                        && if first_page_failed {
                            c.offset() == 0
                        } else {
                            // An exhausted primary can still hold saved rows
                            // or hand off to the secondary index.
                            c.offset() > 0 || (!c.has_more() && primary.pending.is_empty())
                        }
                })
                .ok_or("保存的 PubMed 检索位置与原主题不符。")?;
            let mut pages = pubmed::SearchPages::resume(cursor)?;
            if pages.publication_years() != years {
                return Err("保存的 PubMed 检索位置与发表年份条件不符。".into());
            }
            if !catalog.pubmed {
                pages.bibliography_only();
            }
            return Ok(Call::PubmedSearch(pages, pubmed::PAGE_SIZE));
        }
        let source = catalog
            .sources
            .iter()
            .copied()
            .find(|s| s.id == self.source)
            .or_else(|| {
                if using_secondary || reviewing_citations || state.pending_delivery {
                    sources::find(&self.source)
                } else {
                    None
                }
            })
            .filter(|s| sources::supports_paging(s))
            .ok_or("原文献 MCP 已关闭或不再支持翻页。")?;
        if years.is_restricted() && !sources::supports_publication_years(source) {
            return Err(format!("{} 无法限定发表年份。", source.title));
        }
        Ok(Call::Source(source, &self.query, years))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Followup<'a> {
    Continue,
    Topic(&'a str),
    OnePage,
    Additional(usize),
}

const LITERATURE_SUFFIXES: &[&str] = &[
    "相关的文献",
    "相关的论文",
    "相关文献",
    "相关论文",
    "的文献",
    "的论文",
    "文献",
    "论文",
];

fn request_text(input: &str) -> &str {
    let s = input
        .trim()
        .trim_end_matches(['。', '！', '!', '.', '？', '?'])
        .trim();
    let s = s.strip_prefix('请').unwrap_or(s).trim();
    let s = s.strip_prefix("帮我").unwrap_or(s).trim();
    s.strip_suffix('吧').unwrap_or(s).trim()
}

pub(super) fn command(input: &str) -> Option<Followup<'_>> {
    let s = request_text(input);
    if [
        "继续",
        "继续检索",
        "继续调研",
        "继续查文献",
        "继续调研文献",
        "继续检索文献",
        "再找几篇",
        "更多文献",
        "continue",
    ]
    .iter()
    .any(|name| s.eq_ignore_ascii_case(name))
    {
        return Some(Followup::Continue);
    }
    if ["下一页", "再查一页", "next page"]
        .iter()
        .any(|name| s.eq_ignore_ascii_case(name))
    {
        return Some(Followup::OnePage);
    }
    if let Some(quantity) = ["再找", "再查", "继续查", "再检索", "继续检索"]
        .iter()
        .find_map(|prefix| s.strip_prefix(prefix))
        .map(str::trim)
    {
        if let Some(number) = ["篇文献", "篇论文", "条题录", "篇"]
            .iter()
            .find_map(|suffix| quantity.strip_suffix(suffix))
            .map(str::trim)
        {
            if !number.is_empty()
                && number
                    .chars()
                    .all(|c| c.is_ascii_digit() || "零〇一二两三四五六七八九十百千万".contains(c))
            {
                return coverage::from_question(quantity, false)
                    .max_sources
                    .filter(|n| *n > 0)
                    .map(Followup::Additional);
            }
        }
    }
    let topic = ["继续调研", "继续检索", "继续查询", "继续查找", "继续查"]
        .iter()
        .find_map(|verb| s.strip_prefix(verb))?
        .trim();
    let topic = topic.strip_prefix("关于").unwrap_or(topic).trim();
    let topic = LITERATURE_SUFFIXES
        .iter()
        .find_map(|suffix| topic.strip_suffix(suffix))
        .unwrap_or(topic)
        .trim();
    (!topic.is_empty()).then_some(Followup::Topic(topic))
}

/// Keep an unfulfilled original target. Once reached, a continuation opens the
/// next batch without applying the old maximum a second time.
pub(super) fn coverage(
    origin: &Origin,
    collected: usize,
    outstanding: Option<Coverage>,
    followup: &str,
) -> Coverage {
    let prior =
        outstanding.unwrap_or_else(|| coverage::from_question(&origin.question, origin.survey));
    if let Some(Followup::Additional(extra)) = command(followup) {
        let target = collected.saturating_add(extra);
        return Coverage {
            min_sources: target,
            max_sources: Some(target),
            min_pages: 1,
        };
    }
    if (outstanding.is_some() || prior.min_sources > collected)
        && matches!(
            command(followup),
            Some(Followup::Continue | Followup::Topic(_))
        )
    {
        return Coverage {
            min_pages: 1,
            ..prior
        };
    }
    Coverage {
        min_sources: collected.saturating_add(1),
        max_sources: Some(collected.saturating_add(pubmed::PAGE_SIZE)),
        min_pages: 1,
    }
}

impl DesktopAgent<'_> {
    pub(in crate::agent::service) async fn numbered_checkpoint(
        &self,
        chat: &Conversation,
        request: &str,
        origin: &str,
    ) -> Result<Option<Checkpoint>, String> {
        let Some(payload) = chat
            .literature_cursor_for_receipt(self.console.project, origin)
            .filter(|cursor| cursor["status"] == "ready")
        else {
            return Ok(None);
        };
        let checkpoint = Checkpoint::deserialize(payload)
            .map_err(|_| "无法读取保存的文献检索位置，请重新发送原检索主题。")?;
        self.verify_literature_replay(chat, request, Some(&checkpoint))
            .await?;
        Ok(Some(checkpoint))
    }

    /// A projection has its own request ID but no authority to issue a search.
    /// Resolve its original receipt even when a numbered read has replaced
    /// latest_task and the receipt itself is now in the session archive.
    async fn verify_literature_replay(
        &self,
        chat: &Conversation,
        request: &str,
        checkpoint: Option<&Checkpoint>,
    ) -> Result<(), String> {
        let Some(origin) = chat.replayed_literature_origin() else {
            return Ok(());
        };
        let project = self.console.project;
        let invalid = "无法核对当前会话中的原文献回执，请重新检索。";
        self.store.verify_session(self.session_id).await?;
        if chat
            .literature_cursor_for_receipt(project, origin)
            .is_none()
        {
            return Err("当前项目没有这项调研的续检位置。切回原项目即可继续。".into());
        }
        let replay = chat.history().last().ok_or(invalid)?;
        if origin == request || !source_followup::replay_in_project(chat, replay, project) {
            return Err(invalid.into());
        }
        let (history, index) = source_followup::active_origin(self, chat, 1)
            .await?
            .ok_or(invalid)?;
        let receipt = &history.history()[index];
        let tool = receipt.research_tool.as_ref().ok_or(invalid)?;
        if receipt.request_id.as_deref() != Some(origin)
            || history.review_binding(origin).is_none()
            || tool.dataset_search.is_some()
            || tool.can_continue != checkpoint.is_some()
            || (tool.can_continue && tool.continuation_project.as_deref() != project)
        {
            return Err(invalid.into());
        }
        if receipt
            .agent_run
            .is_some_and(|run| run.stop_reason == StopReason::Checkpoint)
            && self.store.review_is_active(origin)
        {
            return Err("这次文献检索仍在运行，请等待本轮答复。".into());
        }
        let rows = reference_sources(&history, receipt, project).ok_or(invalid)?;
        let selected = chat
            .research_focus()
            .and_then(|focus| focus.selection.as_ref());
        if selected.is_some_and(|ids| ids.iter().any(|id| !(1..=rows.len()).contains(id)))
            || !replay.source_urls.iter().all(|url| {
                rows.iter().any(|row| {
                    selected.is_none_or(|ids| ids.contains(&row.id)) && row.urls.contains(url)
                })
            })
        {
            return Err(invalid.into());
        }
        // Abstract reads can add a DOI, but cannot replace or renumber the
        // original addresses in the saved search.
        if let Some(checkpoint) = checkpoint {
            let evidence = &checkpoint.state.collected.evidence;
            if evidence.len() != rows.len()
                || checkpoint
                    .state
                    .search
                    .pubmed_bibliography(project, evidence)
                    != tool.pubmed_bibliography
                || chat
                    .pubmed_bibliography(origin)
                    .is_some_and(|active| tool.pubmed_bibliography.as_ref() != Some(active))
                || !rows
                    .iter()
                    .zip(evidence)
                    .all(|(row, item)| row.urls.iter().all(|url| item.urls.contains(url)))
            {
                return Err(invalid.into());
            }
        }
        Ok(())
    }
}

pub(in crate::agent::service) async fn try_continue(
    agent: &DesktopAgent<'_>,
    question: &str,
    request_id: Option<&str>,
    expected_source: Option<&str>,
) -> Result<Option<ChatTurn>, String> {
    let Some(followup) = command(question) else {
        return Ok(None);
    };
    let (revision, mut chat) = agent.store.load().await?;
    let project = agent.console.project;
    let payload = chat.literature_cursor(project);
    if let Some(turn) = chat.history().last().filter(|turn| {
        payload.is_some()
            && turn
                .agent_run
                .is_some_and(|run| run.stop_reason == StopReason::Checkpoint)
    }) {
        if turn
            .request_id
            .as_deref()
            .is_some_and(|id| agent.store.review_is_active(id))
        {
            return Err("这次文献检索仍在运行，请等待本轮答复。".into());
        }
    }
    let last_is_bibliography = chat.history().last().is_some_and(|turn| {
        turn.action == Action::LiteratureSearch
            || (turn.action == Action::Research
                && turn.mode == "local"
                && turn.answer.starts_with("PubMed 文献检索"))
            || (turn.action == Action::Research
                && turn.research_tool.as_ref().is_some_and(|tool| {
                    tool.pubmed_read.is_some()
                        || tool.pubmed_bibliography.is_some()
                        || tool.label == "PubMed MCP · 查题录"
                        || sources::all().any(|s| s.title == tool.label)
                }))
    });
    let duplicate = request_id.is_some_and(|id| {
        chat.history().iter().chain(chat.latest_task()).any(|turn| {
            turn.request_id.as_deref() == Some(id)
                && turn.user == question
                && turn.action == Action::Research
        })
    });
    // A named continuation without a matching live checkpoint is a new
    // research request. Never mix a nearby topic or a new qualifier into
    // the old bibliography. Retries still replay their own bound receipt.
    if let Followup::Topic(topic) = followup {
        if !duplicate
            && !payload
                .and_then(|p| Origin::deserialize(p.get("origin")?).ok())
                .is_some_and(|origin| origin.matches_topic(topic))
        {
            return Ok(None);
        }
    }
    let missing_context =
        payload.is_none() && !last_is_bibliography && chat.replayed_literature_origin().is_none();
    let asks_for_literature = matches!(followup, Followup::Continue)
        && !matches!(request_text(question), "继续")
        && !request_text(question).eq_ignore_ascii_case("continue")
        || matches!(followup, Followup::Additional(_));
    if expected_source.is_none() && missing_context && !duplicate && !asks_for_literature {
        return Ok(None);
    }
    let id = request_id.ok_or("继续检索需要有效的请求编号，请重新发送。")?;
    let model = agent.store.model_for_turn(agent.model_selection).await?;
    let binding = request_binding(agent, &model, expected_source);
    if let Some(turn) = chat.cached_review(id, &binding, question)? {
        return Ok(Some(turn));
    }
    if payload.is_none()
        && chat
            .history()
            .last()
            .and_then(|turn| turn.research_tool.as_ref())
            .is_some_and(|tool| {
                tool.can_continue && tool.continuation_project.as_deref() != project
            })
    {
        return Err("当前项目没有这项调研的续检位置。切回原项目即可继续。".into());
    }
    if let Some(source_id) = expected_source {
        if chat
            .history()
            .last()
            .filter(|turn| turn.mode != "replay")
            .and_then(|turn| turn.request_id.as_deref())
            != Some(source_id)
            || payload.is_none()
        {
            return Err("这条文献回执已不是当前项目和会话的最新调研，请在最新答复下继续。".into());
        }
    }
    let settings = agent.run_settings().await?;
    let run = AgentRun {
        iterations: 0,
        max_context_sources: settings.max_context_sources,
        max_search_pages: if followup == Followup::OnePage {
            Some(1)
        } else {
            settings.max_search_pages
        },
        ..AgentRun::single_decision(settings)
    };
    let saved = payload
        .map(Saved::deserialize)
        .transpose()
        .map_err(|_| "无法读取保存的续检位置，请重新发送原文献主题。")?;
    let checkpoint = match &saved {
        Some(Saved::Ready(checkpoint)) => Some(checkpoint),
        _ => None,
    };
    agent
        .verify_literature_replay(&chat, id, checkpoint)
        .await?;
    let message = match saved {
        Some(Saved::Ready(mut checkpoint)) => {
            if checkpoint.state.progress.can_continue()
                && matches!(followup, Followup::OnePage | Followup::Additional(_))
            {
                checkpoint.state.pending_delivery = false;
            }
            if checkpoint.state.resume_abstracts_only()
                && matches!(followup, Followup::OnePage | Followup::Additional(_))
            {
                return Err(
                    "已读完本次检索的题录。发送「继续检索」可用已收录的文献继续核对摘要。".into(),
                );
            }
            if model.provider == models::catalog::ModelProvider::Local {
                return Err("请先选择对话模型，再继续这次文献检索。".into());
            }
            let prefs = ExtensionPreferences::load(agent.store).await?;
            let catalog = Catalog::load(project, &prefs, agent.store).await;
            return Box::pin(execute(
                agent,
                &catalog,
                Request {
                    question,
                    id: Some(id),
                    revision,
                    model: &model,
                    run,
                    tool: None,
                    skill: None,
                    survey: checkpoint.origin.survey,
                    secondary_index: None,
                    subquestions: Vec::new(),
                    resume: Some(checkpoint),
                    dataset_plan: None,
                    continue_from: expected_source,
                    requested_on: local_today(),
                },
            ))
            .await
            .map(Some);
        }
        Some(Saved::Exhausted { source }) => {
            format!("{source} 已读完原检索式的全部可用结果。可以提供新的关键词继续调研。")
        }
        None if missing_context => "想继续调研哪个主题？请告诉我疾病、研究问题或关键词。".into(),
        None | Some(Saved::Unavailable) => {
            "当前项目的上一条文献回执没有可恢复的分页位置。请发送原检索主题以重新查询。".into()
        }
    };
    let terminal_state = payload
        .cloned()
        .unwrap_or_else(|| json!({"status":"unavailable"}));
    let turn = chat.record_paper_reading(
        id,
        binding,
        question,
        ResearchOutcome {
            run: AgentRun {
                stop_reason: if missing_context {
                    StopReason::LocalOnly
                } else {
                    StopReason::EvidenceExhausted
                },
                ..run
            },
            answer: message,
            source_urls: Vec::new(),
            research_tool: None,
        },
    );
    if !missing_context {
        chat.remember_literature_cursor(project, id, terminal_state);
    }
    agent.store.save(revision, chat).await?;
    Ok(Some(turn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dated_named_continuations_match_only_the_original_subject_and_scope() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let question = "查找2024年至2025年发表的黑色素瘤文献";
        let origin = Origin {
            question: question.into(),
            source: "pubmed".into(),
            query: "黑色素瘤".into(),
            publication_years: PublicationYears::from_question_on(question, today).unwrap(),
            resolved_on: None,
            skill: None,
            survey: false,
        };
        for topic in [
            "黑色素瘤",
            "2024年至2025年的黑色素瘤",
            "黑色素瘤的文献，2024 至 2025 年",
            "2024年起的黑色素瘤，截至2025年",
        ] {
            assert!(origin.matches_topic(topic), "{topic}");
        }
        for topic in [
            "2023年至2025年的黑色素瘤",
            "2024年至2025年的黑色素瘤免疫治疗",
            "黑色素瘤的文献，2024年至2025年，仅查综述",
            "2024年至2025年之前的黑色素瘤",
            "对比2024年至2025年的黑色素瘤",
            "2024年至2025年发表的5篇黑色素瘤",
        ] {
            assert!(!origin.matches_topic(topic), "{topic}");
        }
    }

    #[test]
    fn continuation_quantities_only_apply_when_the_topic_is_implicit() {
        let origin = Origin {
            question: "找12篇肝癌文献".into(),
            source: "pubmed".into(),
            query: "肝癌".into(),
            publication_years: PublicationYears::default(),
            resolved_on: None,
            skill: None,
            survey: false,
        };
        assert_eq!(coverage(&origin, 5, None, "继续").max_sources, Some(12));
        assert_eq!(command("请继续吧。"), Some(Followup::Continue));
        assert_eq!(coverage(&origin, 5, None, "下一页").max_sources, Some(10));
        assert_eq!(
            coverage(&origin, 5, None, "再找两篇文献").max_sources,
            Some(7)
        );
        assert_eq!(command("继续查询乳腺癌"), Some(Followup::Topic("乳腺癌")));
        assert_eq!(
            command("请帮我继续调研黑色素瘤的文献。"),
            Some(Followup::Topic("黑色素瘤"))
        );
        assert_eq!(
            command("继续调研黑色素瘤免疫治疗的文献"),
            Some(Followup::Topic("黑色素瘤免疫治疗"))
        );
        for new_request in ["再查2篇脑炎论文", "继续解释", "再找肺癌的三篇文献"]
        {
            assert_eq!(command(new_request), None);
        }
    }
}
