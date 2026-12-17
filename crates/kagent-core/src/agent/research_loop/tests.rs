use super::*;
use std::{collections::VecDeque, sync::Mutex};

mod crossref_coverage;

#[test]
fn batch_history_does_not_preserve_credential_assignments_or_fragments_on_retry() {
    let mut search = DatabaseSearch::planned("test", "Test", SearchKind::Topic);
    for example in [
        "query (sk-unpublished)",
        "query Api-Key: unpublished",
        "password = unpublished",
        "api_key=unpublished",
        "Authorization: Bearer unpublished",
        "x-access-token: unpublished",
    ] {
        search.begin_batch(1, example, Some(example.to_owned()));
        search.stop(SearchStatus::Failed, example);
        let saved = serde_json::to_string(&search).unwrap();
        assert!(!saved.contains("unpublished"), "{example}");
    }
    search.begin_batch(1, "risk-adjusted token ring model", None);
    search.page(0);
    assert_eq!(
        search.batches.last().unwrap().query,
        "risk-adjusted token ring model"
    );
}

#[test]
fn search_history_bounds_long_runs_and_never_turns_unknown_old_pages_into_new_requests() {
    let mut row: DatabaseSearch = serde_json::from_value(serde_json::json!({
        "database":"test","label":"Index","kind":"topic","status":"succeeded",
        "pages_read":4,"returned":9,"added":3
    }))
    .unwrap();
    for page in 5..=80 {
        row.begin_batch(page, "graph", None);
        row.page(1);
    }
    row.begin_batch(81, "secret token=private", None);
    row.stop(
        SearchStatus::Failed,
        "Authorization: Bearer example-credential",
    );
    row.begin_batch(81, &"图".repeat(5000), None);
    row.stop(SearchStatus::Skipped, "已停止");
    let saved = serde_json::to_string(&row).unwrap();
    assert!(!saved.contains("example-credential") && !saved.contains("private"));
    assert!(!saved.contains(&"图".repeat(2000)));
    let reopened: DatabaseSearch = serde_json::from_str(&saved).unwrap();
    assert_eq!(reopened.pages_read, 80);
    assert!(reopened.omitted_batches >= 4);
    assert_eq!(reopened.batches.len() + reopened.omitted_batches, 82);
    let last = reopened.batches.last().unwrap();
    assert_eq!(last.page, 81);
    assert!(matches!(last.result, BatchResult::Interrupted { .. }));
}

#[derive(Default)]
struct Script {
    coverage: coverage::Coverage,
    decisions: Mutex<VecDeque<Result<Decision, String>>>,
    pages: Mutex<VecDeque<Result<Page, String>>>,
    observations: Mutex<Vec<(u32, usize, bool)>>,
    fetches: Mutex<Vec<u32>>,
    progress: Mutex<Vec<(u32, u32, String)>>,
}

impl ResearchTools for Script {
    fn tool_label(&self) -> &str {
        "Test literature index"
    }

    fn coverage(&self) -> coverage::Coverage {
        self.coverage
    }

    fn progress(&self, run: &AgentRun, phase: Phase) {
        self.progress.lock().unwrap().push((
            run.iterations,
            run.tool_calls,
            serde_json::to_value(phase)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
        ));
    }
    async fn decide(
        &self,
        run: &AgentRun,
        records: &[Citation],
        has_more: bool,
    ) -> Result<DecisionReceipt, DecisionError> {
        self.progress(run, Phase::Thinking);
        self.observations
            .lock()
            .unwrap()
            .push((run.iterations, records.len(), has_more));
        let decision = self
            .decisions
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected model request")
            .map_err(|message| DecisionError {
                attempted: true,
                message,
            })?;
        let visible = run
            .max_context_sources
            .map_or(records.len(), |max| max as usize);
        Ok(DecisionReceipt {
            decision,
            visible_sources: (records.len().saturating_sub(visible)..records.len())
                .map(|index| SynthesisSource {
                    id: index + 1,
                    level: "题录".into(),
                    text_truncated: false,
                })
                .collect(),
        })
    }
    async fn fetch(&self, page: u32, _: u64, _: Option<usize>) -> Result<Page, String> {
        self.fetches.lock().unwrap().push(page);
        self.pages
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected page fetch")
    }
}

fn page(ids: &[u32], has_more: bool) -> Result<Page, String> {
    Ok(Page {
        advanced_by: ids.len() as u64,
        records: ids
            .iter()
            .map(|id| Citation {
                title: format!("题名 {id}"),
                details: "2023".into(),
                doi_url: format!("https://doi.org/10.1234/{id}"),
            })
            .collect(),
        has_more,
        empty_result: ids.is_empty(),
    })
}

fn script(decisions: Vec<Result<Decision, String>>, pages: Vec<Result<Page, String>>) -> Script {
    Script {
        decisions: Mutex::new(decisions.into()),
        pages: Mutex::new(pages.into()),
        ..Script::default()
    }
}

fn iterations(max_iterations: u32) -> AgentSettings {
    AgentSettings {
        max_iterations,
        ..AgentSettings::default()
    }
}

#[tokio::test]
async fn continues_collecting_sources_until_the_configured_budget_runs_out() {
    let limit = 300;
    let decisions = (0..limit).map(|_| Ok(Decision::ReadNext {})).collect();
    let pages = (0..limit).map(|id| page(&[id, id + 1], true)).collect();
    let tools = script(decisions, pages);
    let outcome = run_research(&tools, iterations(limit), true).await.unwrap();
    assert_eq!(outcome.run.stop_reason, StopReason::IterationLimit);
    assert_eq!(outcome.run.iterations, limit);
    assert_eq!(outcome.run.tool_calls, limit);
    assert_eq!(tools.fetches.lock().unwrap().last(), Some(&(limit - 1)));
    assert_eq!(outcome.source_urls.len(), 301);
    assert!(outcome.answer.contains("[301] 题名 300"));
}

#[test]
fn budget_wire_format_rejects_nonpositive_or_unrepresentable_counts() {
    for input in ["0", "-1", "2.5", "4294967296", "null"] {
        let settings =
            serde_json::from_str::<AgentSettings>(&format!(r#"{{"max_iterations":{input}}}"#));
        assert!(settings.map_or(true, |s| s.validate().is_err()), "{input}");
    }
    for field in ["max_search_pages", "max_context_sources"] {
        for input in ["0", "-1", "2.5", "4294967296"] {
            let json = format!(r#"{{"max_iterations":10,"{field}":{input}}}"#);
            let settings = serde_json::from_str::<AgentSettings>(&json);
            assert!(settings.map_or(true, |s| s.validate().is_err()), "{json}");
        }
    }
}

#[test]
fn old_budgets_and_run_receipts_load_without_optional_limits() {
    let settings: AgentSettings = serde_json::from_str(r#"{"max_iterations":7}"#).unwrap();
    assert_eq!(settings, iterations(7));
    let run: AgentRun = serde_json::from_str(
        r#"{"iterations":2,"max_iterations":7,"tool_calls":1,"stop_reason":"completed"}"#,
    )
    .unwrap();
    assert_eq!(
        (run.max_search_pages, run.max_context_sources),
        (None, None)
    );
    let chat = AgentRun::single_decision(AgentSettings {
        max_search_pages: Some(2),
        max_context_sources: Some(3),
        ..settings
    });
    assert_eq!(
        (chat.max_search_pages, chat.max_context_sources),
        (None, None)
    );
}

#[tokio::test]
async fn page_budget_allows_a_final_summary_and_retains_all_doi_in_the_receipt() {
    let tools = script(
        vec![
            Ok(Decision::ReadNext {}),
            Ok(Decision::Finish {
                summary: "见 [2]".into(),
            }),
        ],
        vec![page(&[4, 9], true)],
    );
    let settings = AgentSettings {
        max_search_pages: Some(1),
        max_context_sources: Some(1),
        ..iterations(2)
    };
    let result = run_research(&tools, settings, true).await.unwrap();
    assert_eq!(
        *tools.observations.lock().unwrap(),
        [(1, 0, true), (2, 2, false)]
    );
    assert_eq!(*tools.fetches.lock().unwrap(), [0]);
    assert_eq!(result.run.stop_reason, StopReason::Completed);
    assert_eq!(
        result.source_urls,
        ["https://doi.org/10.1234/4", "https://doi.org/10.1234/9"]
    );
    assert!(result.answer.contains("[1] 题名 4") && result.answer.contains("[2] 题名 9"));
    assert_eq!(
        result.research_tool.unwrap().synthesis_sources,
        Some(vec![SynthesisSource {
            id: 2,
            level: "题录".into(),
            text_truncated: false
        }])
    );
    let saved = serde_json::to_value(result.run).unwrap();
    assert_eq!(saved["max_search_pages"], 1);
    assert_eq!(saved["max_context_sources"], 1);
}

#[tokio::test]
async fn a_collected_source_outside_the_final_window_cannot_validate_the_summary() {
    let tools = script(
        vec![
            Ok(Decision::ReadNext {}),
            Ok(Decision::Finish {
                summary: "这条结论来自 [1]。".into(),
            }),
        ],
        vec![page(&[4, 9], false)],
    );
    let result = run_research(
        &tools,
        AgentSettings {
            max_context_sources: Some(1),
            ..iterations(2)
        },
        true,
    )
    .await
    .unwrap();
    assert_eq!(result.run.stop_reason, StopReason::ModelError);
    assert!(!result.answer.contains("这条结论"));
    assert_eq!(result.source_urls.len(), 2);
    assert!(result.research_tool.unwrap().synthesis_sources.is_none());
}

#[tokio::test]
async fn read_past_the_last_allowed_page_distinguishes_budget_from_exhausted_evidence() {
    for (has_more, reason) in [
        (true, StopReason::SearchPageLimit),
        (false, StopReason::EvidenceExhausted),
    ] {
        let tools = script(
            vec![Ok(Decision::ReadNext {}), Ok(Decision::ReadNext {})],
            vec![page(&[4], has_more)],
        );
        let settings = AgentSettings {
            max_search_pages: Some(1),
            ..iterations(3)
        };
        let result = run_research(&tools, settings, true).await.unwrap();
        assert_eq!(
            *tools.observations.lock().unwrap(),
            [(1, 0, true), (2, 1, false)]
        );
        assert_eq!(*tools.fetches.lock().unwrap(), [0]);
        assert_eq!(result.run.stop_reason, reason);
    }
}

#[tokio::test]
async fn observes_real_pages_and_stops_on_the_model_final_even_at_the_limit() {
    let script = script(
        vec![
            Ok(Decision::ReadNext {}),
            Ok(Decision::ReadNext {}),
            Ok(Decision::Finish {
                summary: "来源 [1]、[2]。".into(),
            }),
        ],
        vec![page(&[1], true), page(&[1, 2], false)],
    );
    let result = run_research(&script, iterations(3), true).await.unwrap();
    assert_eq!(
        *script.observations.lock().unwrap(),
        [(1, 0, true), (2, 1, true), (3, 2, false)]
    );
    assert_eq!(*script.fetches.lock().unwrap(), [0, 1]);
    assert_eq!(result.run.iterations, 3);
    assert_eq!(result.run.tool_calls, 2);
    assert_eq!(result.run.stop_reason, StopReason::Completed);
    assert_eq!(result.source_urls.len(), 2);
    assert!(result.answer.contains("来源 [1]、[2]。") && result.answer.contains("[2] 题名 2"));
}

#[tokio::test]
async fn final_summary_requires_at_least_one_citation_and_rejects_any_unobserved_id() {
    for text in [
        "未引用任何书目",
        "来源 [99]",
        "来源 [1]、[99]",
        "来源 [1]、[1,99]",
        "来源 [0]",
        "来源 [[1]]",
    ] {
        let tools = script(
            vec![
                Ok(Decision::ReadNext {}),
                Ok(Decision::Finish {
                    summary: text.into(),
                }),
            ],
            vec![page(&[7], false)],
        );
        let result = run_research(&tools, AgentSettings::default(), true)
            .await
            .unwrap();
        assert_eq!(result.run.stop_reason, StopReason::ModelError, "{text}");
        assert!(!result.answer.contains(text));
        assert_eq!(result.source_urls, ["https://doi.org/10.1234/7"]);
    }
}

#[test]
fn a_summary_needs_at_least_one_visible_inline_citation() {
    for text in [
        "没有正文引文。\n\n~~~text\n[1]\n~~~",
        "没有正文引文。\n\n    [1]",
        "代码 `[1]`",
        "跨行代码 `文本\n[1]`",
        "字面标识 `\n---\n正文中的代码 `[1]`",
        "**1. 字面标识 `** 正文中的代码 `[1]`",
        r"转义 \[1]",
        r"转义 \[1\]",
        "失效链接 [1](relative)",
        "证据见 [1]。另有报告【999】。",
        "证据见 [1]。另有报告［９９９］。",
        "证据见 [1]。另有报告〔1、999〕。",
        "证据见 [1]。\n\n~~~\n未闭合代码块",
    ] {
        assert!(!cites_sources_in(text, 1..=2), "{text}");
    }
}

#[test]
fn normal_citations_coexist_with_literal_code_and_prose_markup() {
    for text in [
        "## 分析\n\n主要结论 **[1]**。",
        "- 证据\n    - 二级证据 [2]。",
        "- 证据\n\n    - 二级证据 [2]。",
        "> 说明 [1]。",
        "| 观察 | 题录 |\n|----|----|\n| 结果 | [2] |",
        "【限制】仅核对题录 [2]。",
        "证据见 [1]。\n\n~~~text\nvalues[99]\n~~~",
        "证据见 [2]。\n\n    values[99]",
        "字段 `values[99]` 的说明见 [2]。",
        r"转义文本 \[文字\] 与证据 [1]。",
        r"两个反斜线 \\[1]",
    ] {
        assert!(cites_sources_in(text, 1..=2), "{text}");
    }
}

#[tokio::test]
async fn budget_one_never_requests_a_second_decision_and_returns_observed_doi() {
    let script = script(vec![Ok(Decision::ReadNext {})], vec![page(&[3], true)]);
    let result = run_research(&script, iterations(1), true).await.unwrap();
    assert_eq!(result.run.stop_reason, StopReason::IterationLimit);
    assert_eq!(result.run.iterations, 1);
    assert!(result.answer.contains("10.1234/3"));
    assert_eq!(
        *script.progress.lock().unwrap(),
        [(1, 0, "thinking".into()), (1, 1, "searching".into())]
    );
}

#[tokio::test]
async fn local_mode_empty_results_and_failures_do_not_request_more_work() {
    let result = run_research(
        &script(vec![], vec![page(&[1], true)]),
        AgentSettings::default(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        (
            result.run.stop_reason,
            result.run.iterations,
            result.run.tool_calls
        ),
        (StopReason::LocalOnly, 0, 1)
    );
    assert_eq!(
        result.research_tool.as_ref().map(|tool| tool.status),
        Some(ResearchToolStatus::Succeeded)
    );
    assert!(result.research_tool.unwrap().synthesis_sources.is_none());
    for (next, pages, reason, iterations, calls, status) in [
        (
            vec![Ok(Decision::ReadNext {})],
            vec![page(&[], false)],
            StopReason::EvidenceExhausted,
            1,
            1,
            Some(ResearchToolStatus::NoResults),
        ),
        (
            vec![Ok(Decision::ReadNext {}), Ok(Decision::ReadNext {})],
            vec![page(&[1], false)],
            StopReason::EvidenceExhausted,
            2,
            1,
            Some(ResearchToolStatus::Succeeded),
        ),
        (
            vec![Ok(Decision::ReadNext {})],
            vec![Err("HTTP 429".into())],
            StopReason::ToolError,
            1,
            1,
            Some(ResearchToolStatus::Failed),
        ),
        (
            vec![Ok(Decision::ReadNext {}), Err("HTTP 503".into())],
            vec![page(&[1], true)],
            StopReason::ModelError,
            2,
            1,
            Some(ResearchToolStatus::Succeeded),
        ),
        (
            vec![Ok(Decision::Finish {
                summary: "捏造总结".into(),
            })],
            vec![],
            StopReason::ModelError,
            1,
            0,
            None,
        ),
    ] {
        let result = run_research(&script(next, pages), AgentSettings::default(), true)
            .await
            .unwrap();
        assert_eq!(
            (
                result.run.stop_reason,
                result.run.iterations,
                result.run.tool_calls
            ),
            (reason, iterations, calls)
        );
        assert!(!result.answer.contains("捏造总结"));
        assert_eq!(
            result.research_tool,
            status.map(|status| ResearchToolActivity {
                database_searches: Vec::new(),
                source_providers: Vec::new(),
                pubmed_bibliography: None,
                pubmed_read: None,
                dataset_search: None,
                label: "Test literature index".into(),
                status,
                source_relations: Vec::new(),
                synthesis_sources: None,
                source_evidence: None,
                can_continue: false,
                continuation_project: None,
            })
        );
    }
    assert!(run_research(&Script::default(), iterations(0), true)
        .await
        .is_err());
}

#[tokio::test]
async fn later_empty_page_keeps_a_successful_search_and_an_error_keeps_prior_sources() {
    for (last_page, status) in [
        (page(&[], false), ResearchToolStatus::Succeeded),
        (Err("HTTP 429".into()), ResearchToolStatus::Failed),
    ] {
        let decisions = (0..3).map(|_| Ok(Decision::ReadNext {})).collect();
        let tools = script(decisions, vec![page(&[1], true), last_page]);
        let outcome = run_research(&tools, AgentSettings::default(), true)
            .await
            .unwrap();
        assert_eq!(outcome.source_urls, ["https://doi.org/10.1234/1"]);
        assert_eq!(outcome.research_tool.unwrap().status, status);
    }
}
#[test]
fn historical_activity_without_a_synthesis_window_remains_unknown() {
    let original = serde_json::json!({"label": "PubMed MCP", "status": "succeeded"});
    let activity: ResearchToolActivity = serde_json::from_value(original.clone()).unwrap();
    assert!(activity.synthesis_sources.is_none());
    assert!(!activity.can_continue);
    assert!(activity.continuation_project.is_none());
    assert_eq!(serde_json::to_value(activity).unwrap(), original);
}
