use super::*;
use coverage::Coverage;

fn finish(summary: &str) -> Result<Decision, String> {
    Ok(Decision::Finish {
        summary: summary.into(),
    })
}

#[tokio::test]
async fn a_survey_rejects_early_finish_until_it_has_fifteen_distinct_crossref_papers() {
    let tools = Script {
        coverage: Coverage::survey(),
        ..script(
            vec![
                Ok(Decision::ReadNext {}),
                finish("第一页 [1]"),
                finish("第二页 [10]"),
                finish("完整书目 [15]"),
            ],
            vec![
                page(&[1, 2, 3, 4, 5], true),
                page(&[5, 6, 7, 8, 9, 10], true),
                page(&[11, 12, 13, 14, 15], true),
            ],
        )
    };
    let outcome = run_research(&tools, iterations(4), true).await.unwrap();
    assert_eq!(*tools.fetches.lock().unwrap(), [0, 1, 2]);
    assert_eq!(outcome.source_urls.len(), 15);
    assert!(outcome.answer.contains("完整书目 [15]") && !outcome.answer.contains("第一页"));
    assert_eq!(outcome.run.stop_reason, StopReason::Completed);
}

#[tokio::test]
async fn exact_count_caps_admission_after_deduplication_and_allows_a_final_summary() {
    let tools = Script {
        coverage: Coverage {
            min_sources: 2,
            max_sources: Some(2),
            min_pages: 1,
        },
        ..script(
            vec![Ok(Decision::ReadNext {}), finish("总共两篇 [2]")],
            vec![page(&[1, 1, 2, 3], true)],
        )
    };
    let outcome = run_research(&tools, iterations(2), true).await.unwrap();
    assert_eq!(
        *tools.observations.lock().unwrap(),
        [(1, 0, true), (2, 2, false)]
    );
    assert_eq!(outcome.source_urls.len(), 2);
    assert_eq!(outcome.run.stop_reason, StopReason::Completed);
    assert!(!outcome.answer.contains("[3]"));
}

#[tokio::test]
async fn the_last_model_decision_can_summarize_a_bounded_survey_without_prefetching_a_large_target()
{
    let tools = Script {
        coverage: Coverage::survey(),
        ..script(
            vec![Ok(Decision::ReadNext {}), finish("最终可见 [15]")],
            vec![
                page(&[1, 2, 3, 4, 5], true),
                page(&[6, 7, 8, 9, 10], true),
                page(&[11, 12, 13, 14, 15], true),
            ],
        )
    };
    let outcome = run_research(&tools, iterations(2), true).await.unwrap();
    assert_eq!(
        *tools.observations.lock().unwrap(),
        [(1, 0, true), (2, 15, true)]
    );
    assert_eq!(outcome.run.stop_reason, StopReason::Completed);
    assert!(outcome.answer.contains("最终可见 [15]"));

    let tools = Script {
        coverage: Coverage {
            min_sources: 1_000_000,
            max_sources: None,
            min_pages: 1,
        },
        ..script(
            vec![Ok(Decision::ReadNext {}), finish("已有 [1]")],
            vec![page(&[1], true), page(&[2], true)],
        )
    };
    let partial = run_research(&tools, iterations(2), true).await.unwrap();
    assert_eq!(*tools.fetches.lock().unwrap(), [0, 1]);
    assert_eq!(partial.run.stop_reason, StopReason::IterationLimit);
}

#[tokio::test]
async fn partial_synthesis_explains_when_the_page_limit_or_source_ends_the_search() {
    for (has_more, reason) in [
        (true, StopReason::SearchPageLimit),
        (false, StopReason::EvidenceExhausted),
    ] {
        let tools = Script {
            coverage: Coverage::survey(),
            ..script(
                vec![Ok(Decision::ReadNext {}), finish("得到的文献 [1]")],
                vec![page(&[1], has_more)],
            )
        };
        let settings = AgentSettings {
            max_search_pages: Some(1),
            ..iterations(2)
        };
        let outcome = run_research(&tools, settings, true).await.unwrap();
        assert_eq!(outcome.run.stop_reason, reason);
        assert!(
            outcome.answer.contains("得到的文献 [1]") && outcome.answer.contains("已收录 1 篇")
        );
        assert_eq!(
            outcome
                .research_tool
                .unwrap()
                .synthesis_sources
                .unwrap()
                .len(),
            1
        );
    }
    let tools = Script {
        coverage: Coverage::survey(),
        ..script(vec![Ok(Decision::ReadNext {})], vec![page(&[1], true)])
    };
    let outcome = run_research(&tools, iterations(1), true).await.unwrap();
    assert_eq!(outcome.run.stop_reason, StopReason::IterationLimit);
    assert_eq!(outcome.source_urls.len(), 1);
}

#[tokio::test]
async fn sparse_pages_can_lead_to_new_records_and_repeated_duplicates_eventually_stop() {
    let tools = Script {
        coverage: Coverage::survey(),
        ..script(
            vec![
                Ok(Decision::ReadNext {}),
                finish("暂见 [1]"),
                finish("新增 [2]"),
                finish("最终 [2]"),
            ],
            vec![
                page(&[], true),
                page(&[1], true),
                page(&[1], true),
                page(&[2], true),
                page(&[2], true),
                page(&[], true),
                page(&[1, 2], true),
            ],
        )
    };
    let outcome = run_research(&tools, iterations(4), true).await.unwrap();
    assert_eq!(outcome.source_urls.len(), 2);
    assert_eq!(outcome.run.tool_calls, 7);
    assert_eq!(outcome.run.stop_reason, StopReason::EvidenceExhausted);
    assert!(outcome.answer.contains("最终 [2]") && outcome.answer.contains("连续三页"));
}

#[tokio::test]
async fn a_local_survey_stays_single_page_and_zero_requested_records_skip_search() {
    let local = Script {
        coverage: Coverage::survey(),
        ..script(vec![], vec![page(&[1], true)])
    };
    let outcome = run_research(&local, iterations(1), false).await.unwrap();
    assert_eq!(outcome.run.stop_reason, StopReason::LocalOnly);
    assert_eq!(outcome.run.tool_calls, 1);
    let none = Script {
        coverage: Coverage {
            max_sources: Some(0),
            ..Coverage::default()
        },
        ..Script::default()
    };
    let outcome = run_research(&none, iterations(1), true).await.unwrap();
    assert_eq!(outcome.run.stop_reason, StopReason::Completed);
    assert_eq!(outcome.run.tool_calls, 0);
    assert!(outcome.source_urls.is_empty());
}
