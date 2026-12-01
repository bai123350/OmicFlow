use super::{coverage::Coverage, *};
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
}

impl Retrieved {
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
        let mut seen = HashSet::new();
        let first_count = match call {
            Call::PubmedSearch(_, count) => *count,
            _ => pubmed::PAGE_SIZE,
        };
        let maximum = requested.max_sources.unwrap_or(usize::MAX);
        let mut count = first_count.min(maximum);
        let label = call.label();
        let mut status = ResearchToolStatus::Succeeded;
        let mut pages_read = 0;
        let mut abstracts_attempted = HashSet::new();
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
                Err(error) if self.evidence.is_empty() => return Err(error),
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
            self.evidence.extend(
                page.records
                    .into_iter()
                    .filter(|row| {
                        !matches!(call, Call::Source(..)) || seen.insert(row.locator.clone())
                    })
                    .take(maximum - previous),
            );
            let collected = self.evidence.len();
            let added = collected - previous;
            if added == 0 {
                consecutive_empty_pages += 1;
                if page.has_more {
                    let reached_limit = run.max_search_pages.is_some_and(|max| pages_read >= max);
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
            };
            match self
                .review_page(
                    agent,
                    call,
                    run,
                    question,
                    model,
                    progress,
                    &mut abstracts_attempted,
                )
                .await
            {
                Next::Page(size) => count = size.min(maximum - collected),
                Next::Finish(reason, note) => {
                    if reason == StopReason::ToolError {
                        status = ResearchToolStatus::Failed;
                    }
                    break (reason, note);
                }
            }
        };
        run.stop_reason = reason;
        self.note = if self.evidence.len() < requested.min_sources {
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
        self.research_tool = Some(ResearchToolActivity {
            label: label.into(),
            status,
        });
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
        abstracts_attempted: &mut HashSet<usize>,
    ) -> Next {
        let collected = self.evidence.len();
        let requested = progress.requested;
        let at_maximum = requested.max_sources.is_some_and(|n| collected >= n);
        let needs_more =
            collected < requested.min_sources || progress.pages_read < requested.min_pages;
        let capped = progress.has_more
            && run
                .max_search_pages
                .is_some_and(|limit| progress.pages_read >= limit);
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
        loop {
            let window = observations(
                &self.evidence,
                run.max_context_sources,
                question,
                None,
                false,
            );
            let available: Vec<usize> = if matches!(call, Call::PubmedSearch(pages, _) if pages.can_read_abstracts())
            {
                (collected - window.len() + 1..=collected)
                    .filter(|id| !abstracts_attempted.contains(id))
                    .collect()
            } else {
                Vec::new()
            };
            if !can_read_next && available.is_empty() {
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
            match decision {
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
                    abstracts_attempted.extend(ids);
                    progress.new_sources = 0;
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
