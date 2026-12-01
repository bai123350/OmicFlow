use super::*;
use crate::models::literature_paging::{decide, PageAction};
use std::collections::HashSet;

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

#[derive(Default)]
pub(super) struct Retrieved {
    pub evidence: Vec<Evidence>,
    pub research_tool: Option<ResearchToolActivity>,
    pub note: Option<String>,
}

impl Retrieved {
    pub(super) async fn collect(
        agent: &DesktopAgent<'_>,
        call: &mut Call<'_>,
        question: &str,
        model: &ModelSelection,
        run: &mut AgentRun,
    ) -> Result<Self, String> {
        let mut result = Self::default();
        let mut seen = HashSet::new();
        let mut count = match call {
            Call::PubmedSearch(_, count) => *count,
            _ => pubmed::PAGE_SIZE,
        };
        let label = call.label();
        let mut status = ResearchToolStatus::Succeeded;
        let (reason, note) = loop {
            let page_number = run.tool_calls + 1;
            let command = if page_number == 1 {
                label.to_owned()
            } else {
                format!("{label} · 第 {page_number} 批")
            };
            let op = match agent.console.start(Source::Research, &command) {
                Ok(op) => op,
                Err(error) if result.evidence.is_empty() => return Err(error),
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
            run.tool_calls = page_number;
            agent.report_progress(run, Phase::Searching, Some(&command));
            let page = match call.fetch(page_number - 1, count).await {
                Ok(page) => page,
                Err(error) => {
                    op.finish(Err(&error));
                    status = ResearchToolStatus::Failed;
                    break (StopReason::ToolError, Some(error));
                }
            };
            let previous = result.evidence.len();
            for row in page.records {
                if !matches!(call, Call::Source(..)) || seen.insert(row.locator.clone()) {
                    result.evidence.push(row);
                }
            }
            let collected = result.evidence.len();
            let added = collected - previous;
            if added == 0 {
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
            let mut coverage = format!("本批新增 {added} 条，累计取得 {collected} 条");
            if let Some(total) = page.total {
                coverage.push_str(&format!("，检索共匹配 {total} 条"));
            }
            op.append(&coverage);
            for (index, row) in result.evidence[previous..].iter().enumerate() {
                op.append(&row.console_output(previous + index + 1));
            }
            op.finish(Ok(""));
            if !page.has_more {
                break (StopReason::Completed, None);
            }
            if run
                .max_search_pages
                .is_some_and(|pages| run.tool_calls >= pages)
            {
                break (
                    StopReason::SearchPageLimit,
                    Some(format!("已达到本次检索页数上限，收录 {collected} 篇。")),
                );
            }
            // Leave the last model call available for the cited answer.
            if run.max_iterations - run.iterations <= 1 {
                break (
                    StopReason::IterationLimit,
                    Some(format!("已在本次运行预算内收录 {collected} 篇。")),
                );
            }
            let context = json!({
                "source":label, "pages_read":run.tool_calls, "source_count":collected,
                "total_matches":page.total, "new_sources":added, "supports_count":matches!(call, Call::PubmedSearch(..)),
                "observations":observations(&result.evidence, run.max_context_sources, question, None),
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
                Ok(PageAction::ReadNext { count: requested }) => {
                    count = requested.unwrap_or(pubmed::PAGE_SIZE);
                }
                Ok(PageAction::Finish {}) => break (StopReason::Completed, None),
                Err(error) => {
                    break (
                        StopReason::ModelError,
                        Some(format!("未能判断是否继续检索。{error}")),
                    )
                }
            }
        };
        run.stop_reason = reason;
        result.note = note;
        result.research_tool = Some(ResearchToolActivity {
            label: label.into(),
            status,
        });
        Ok(result)
    }
}
