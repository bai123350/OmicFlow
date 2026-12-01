use super::{
    citations::{tracing_requested, LiteratureSearch},
    coverage::Coverage,
    *,
};
use crate::models::literature_paging::{decide, PageAction};
use std::collections::HashSet;

const MAX_PAGES_WITHOUT_NEW_RECORDS: usize = 3;

pub(super) struct Page {
    pub records: Vec<Evidence>,
    pub total: Option<u64>,
    pub has_more: bool,
}

impl Page {
    pub(super) fn single(records: Vec<Evidence>) -> Self {
        Self {
            records,
            total: None,
            has_more: false,
        }
    }
}

struct PageProgress {
    requested: Coverage,
    pages_read: u32,
    new_sources: usize,
    total: Option<u64>,
    has_more: bool,
    explore_citations: bool,
}

enum Next {
    Page(usize),
    Finish(StopReason, Option<String>),
}

#[derive(Default)]
pub(super) struct Retrieved {
    pub evidence: Vec<Evidence>,
    pub research_tool: Option<ResearchToolActivity>,
    pub note: Option<String>,
    pub kept_sources: Vec<usize>,
}

impl Retrieved {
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
        survey: bool,
        model: &ModelSelection,
        run: &mut AgentRun,
    ) -> Result<(), String> {
        let requested = Coverage::from_question(question, survey);
        if requested.max_sources == Some(0) {
            run.stop_reason = StopReason::Completed;
            return Ok(());
        }
        let mut search = LiteratureSearch::default();
        let first_count = match call {
            Call::PubmedSearch(_, count) => *count,
            _ => pubmed::PAGE_SIZE,
        };
        let maximum = requested.max_sources.unwrap_or(usize::MAX);
        let mut count = first_count.min(maximum);
        let label = call.label();
        self.research_tool = Some(ResearchToolActivity {
            label: label.into(),
            status: ResearchToolStatus::Succeeded,
            source_relations: Vec::new(),
            synthesis_sources: None,
            can_continue: false,
            continuation_project: None,
        });
        let mut status = ResearchToolStatus::Succeeded;
        let mut pages_read = 0;
        let explore_citations = survey || tracing_requested(question);
        let mut consecutive_empty_pages = 0;
        let (reason, note) = loop {
            let page_number = pages_read + 1;
            let command = if page_number == 1 {
                label.to_owned()
            } else {
                format!("{label} · 第 {page_number} 批")
            };
            let op = match agent.console.start(Source::Research, &command) {
                Ok(op) => op,
                Err(error) => {
                    status = ResearchToolStatus::Failed;
                    break (StopReason::ToolError, Some(error));
                }
            };
            op.append(&call.input());
            if page_number > 1 {
                if let Err(error) = call.recheck_source(agent).await {
                    op.finish(Err(&error));
                    status = ResearchToolStatus::Failed;
                    break (StopReason::ToolError, Some(error));
                }
            }
            run.tool_calls += 1;
            pages_read = page_number;
            agent.report_progress(run, Phase::Searching, Some(&command));
            let page = match call.fetch(page_number - 1, count).await {
                Ok(page) => page,
                Err(error) => {
                    op.finish(Err(&error));
                    status = ResearchToolStatus::Failed;
                    break (StopReason::ToolError, Some(error));
                }
            };
            let previous = self.evidence.len();
            for record in page.records {
                search.add(&mut self.evidence, record, [], maximum);
            }
            let collected = self.evidence.len();
            let added = collected - previous;
            if added == 0 {
                consecutive_empty_pages += 1;
                if page.has_more {
                    let reached_limit = run
                        .max_search_pages
                        .is_some_and(|max| pages_read + search.citation_pages() >= max);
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
            if let Some(total) = page.total {
                coverage.push_str(&format!("，检索共匹配 {total} 条"));
            }
            if collected < requested.min_sources {
                coverage.push_str(&format!(
                    "，距离请求的 {} 篇还差 {} 篇",
                    requested.min_sources,
                    requested.min_sources - collected
                ));
            } else if page.has_more && pages_read < requested.min_pages {
                coverage.push_str(&format!("，主题调研需至少核对 {} 批", requested.min_pages));
            }
            op.append(&coverage);
            for (index, row) in self.evidence[previous..].iter().enumerate() {
                op.append(&row.console_output(previous + index + 1));
            }
            op.finish(Ok(""));
            let progress = PageProgress {
                requested,
                pages_read,
                new_sources: added,
                total: page.total,
                has_more: page.has_more,
                explore_citations,
            };
            match self
                .review_page(agent, call, run, question, model, progress, &mut search)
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
        run.stop_reason = reason;
        let note = if self.evidence.len() < requested.min_sources {
            let shortfall = format!(
                "本次至少需要 {} 篇，实际收录 {} 篇。",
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
            match &mut self.note {
                Some(previous) => {
                    previous.push('\n');
                    previous.push_str(&note);
                }
                None => self.note = Some(note),
            }
        }
        if let Some(tool) = &mut self.research_tool {
            tool.status = status;
        }
        Ok(())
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
    ) -> Next {
        let requested = progress.requested;
        loop {
            let collected = self.evidence.len();
            let at_maximum = requested.max_sources.is_some_and(|n| collected >= n);
            let needs_more =
                collected < requested.min_sources || progress.pages_read < requested.min_pages;
            let pages_used = progress.pages_read + search.citation_pages();
            let remaining_pages = run
                .max_search_pages
                .unwrap_or(u32::MAX)
                .saturating_sub(pages_used);
            let capped = remaining_pages == 0 && (progress.has_more || search.citation_pages() > 0);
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
            let available: Vec<usize> = if matches!(call, Call::PubmedSearch(pages, _) if pages.can_read_abstracts())
            {
                visible
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.evidence[*id - 1].pmid.is_some()
                            && !search.abstracts_attempted.contains(id)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let mut citation_sources = if !at_maximum
                && (can_read_next
                    || !available.is_empty()
                    || progress.explore_citations
                    || search.citation_pages() > 0)
            {
                search.candidates(&window, &self.evidence, remaining_pages)
            } else {
                Vec::new()
            };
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
            // Leave the last model call available for the cited answer.
            if run.max_iterations - run.iterations <= 1 {
                return Next::Finish(
                    StopReason::IterationLimit,
                    Some(format!("已在本次运行预算内收录 {collected} 篇。")),
                );
            }
            let context = json!({
                "minimum_sources":requested.min_sources, "maximum_sources":requested.max_sources, "minimum_pages":requested.min_pages,
                "source":call.label(), "pages_read":progress.pages_read, "source_count":collected,
                "total_matches":progress.total, "new_sources":progress.new_sources, "supports_count":matches!(call, Call::PubmedSearch(..)),
                "can_read_next":can_read_next, "available_abstract_sources": available,
                "available_citation_sources":citation_sources, "last_citation_search":search.last_expansion,
                "search_pages_used":pages_used,
                "max_context_sources":run.max_context_sources, "kept_sources":self.kept_sources,
                "observations":window,
            });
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
                    if let Err(error) = self.read_abstracts(agent, call, run, &source_ids).await {
                        return Next::Finish(StopReason::ToolError, Some(error));
                    }
                    search.abstracts_attempted.extend(ids);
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
                    if let Err(error) = search
                        .follow(
                            agent,
                            self,
                            run,
                            source_id,
                            direction,
                            requested.max_sources.unwrap_or(usize::MAX),
                        )
                        .await
                    {
                        return Next::Finish(StopReason::ToolError, Some(error));
                    }
                    progress.new_sources = self.evidence.len() - collected;
                }
                Ok(PageAction::Finish {}) if needs_more && can_read_next => {
                    return Next::Page(pubmed::PAGE_SIZE);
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

    async fn read_abstracts(
        &mut self,
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        run: &mut AgentRun,
        source_ids: &[usize],
    ) -> Result<(), String> {
        call.recheck_source(agent).await?;
        let Call::PubmedSearch(pages, _) = call else {
            return Err("当前来源无法读取 PubMed 摘要。".into());
        };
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
        for (id, text) in source_ids.iter().zip(batch.texts) {
            let row = &mut self.evidence[id - 1];
            row.level = if text.is_some() {
                "摘要"
            } else {
                "题录（未收录摘要）"
            };
            row.text = text;
            op.append(&row.console_output(*id));
        }
        op.finish(Ok(""));
        Ok(())
    }
}
