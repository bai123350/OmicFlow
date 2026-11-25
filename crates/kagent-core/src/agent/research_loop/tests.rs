use super::*;
use std::{collections::VecDeque, sync::Mutex};

#[derive(Default)]
struct Script {
    decisions: Mutex<VecDeque<Result<Decision, String>>>,
    pages: Mutex<VecDeque<Result<Page, String>>>,
    observations: Mutex<Vec<(u32, usize, bool)>>,
    fetches: Mutex<Vec<u32>>,
    progress: Mutex<Vec<(u32, u32, String)>>,
}

impl ResearchTools for Script {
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
    ) -> Result<Decision, DecisionError> {
        self.progress(run, Phase::Thinking);
        self.observations
            .lock()
            .unwrap()
            .push((run.iterations, records.len(), has_more));
        self.decisions
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected model request")
            .map_err(|message| DecisionError {
                attempted: true,
                message,
            })
    }
    async fn fetch(&self, page: u32) -> Result<Page, String> {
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

#[tokio::test]
async fn continues_collecting_sources_until_the_configured_budget_runs_out() {
    let limit = 300;
    let decisions = (0..limit).map(|_| Ok(Decision::ReadNext {})).collect();
    let pages = (0..limit).map(|id| page(&[id, id + 1], true)).collect();
    let tools = script(decisions, pages);
    let outcome = run_research(
        &tools,
        AgentSettings {
            max_iterations: limit,
        },
        true,
    )
    .await
    .unwrap();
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
    let result = run_research(&script, AgentSettings { max_iterations: 3 }, true)
        .await
        .unwrap();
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

#[tokio::test]
async fn budget_one_never_requests_a_second_decision_and_returns_observed_doi() {
    let script = script(vec![Ok(Decision::ReadNext {})], vec![page(&[3], true)]);
    let result = run_research(&script, AgentSettings { max_iterations: 1 }, true)
        .await
        .unwrap();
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
    for (next, pages, reason, iterations, calls) in [
        (
            vec![Ok(Decision::ReadNext {})],
            vec![page(&[], false)],
            StopReason::EvidenceExhausted,
            1,
            1,
        ),
        (
            vec![Ok(Decision::ReadNext {}), Ok(Decision::ReadNext {})],
            vec![page(&[1], false)],
            StopReason::EvidenceExhausted,
            2,
            1,
        ),
        (
            vec![Ok(Decision::ReadNext {})],
            vec![Err("HTTP 429".into())],
            StopReason::ToolError,
            1,
            1,
        ),
        (
            vec![Ok(Decision::ReadNext {}), Err("HTTP 503".into())],
            vec![page(&[1], true)],
            StopReason::ModelError,
            2,
            1,
        ),
        (
            vec![Ok(Decision::Finish {
                summary: "捏造总结".into(),
            })],
            vec![],
            StopReason::ModelError,
            1,
            0,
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
    }
    assert!(run_research(
        &Script::default(),
        AgentSettings { max_iterations: 0 },
        true
    )
    .await
    .is_err());
}
