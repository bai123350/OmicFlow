use super::*;

const SELECT_FIVE: &str =
    r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌","count":5}}"#;
const NEXT_FIVE: &str = r#"{"action":"read_next","count":5}"#;
const CITE_FIVE: &str = r#"{"answer":"本次实际取得的题录见 [5]。"}"#;
const CITE_TEN: &str = r#"{"answer":"第二批收录的题录见 [10]。"}"#;
const CITE_TWELVE: &str = r#"{"answer":"最后一批收录的题录见 [12]。"}"#;
const CITE_SURVEY_ABSTRACT: &str = r#"{"answer":"已有可核对的摘要见 [1]。"}"#;

#[tokio::test]
async fn first_page_only_is_a_real_limit_even_if_the_provider_has_more_results() {
    let (turn, _) = run(
        "调研肝癌相关文献，只看第一页",
        vec![SELECT, CITE_FIVE],
        vec![(0, 5, false)],
        None,
    )
    .await;
    let run = turn.agent_run.unwrap();
    assert_eq!((run.tool_calls, run.max_search_pages), (1, Some(1)));
    assert_eq!(turn.source_urls.len(), 5);
}

#[tokio::test]
async fn broad_review_rejects_early_finish_until_it_collects_the_survey_bibliography() {
    let (turn, contexts) = run(
        "只查 PubMed，帮我调研一下肝癌相关文献",
        vec![SELECT, FINISH, FINISH, FINISH, CITE_SURVEY_ABSTRACT],
        vec![(0, 5, false), (5, 5, false), (10, 5, false)],
        None,
    )
    .await;

    assert_eq!(contexts[1]["pages_read"], 1);
    assert_eq!(contexts[2]["pages_read"], 2);
    assert_eq!(contexts[2]["source_count"], 10);
    assert_eq!(contexts[3]["minimum_sources"], 15);
    assert_eq!(contexts[3]["source_count"], 15);
    let materials = contexts.last().unwrap()["observations"].as_array().unwrap();
    assert_eq!(materials.len(), 2);
    assert!(materials
        .iter()
        .any(|row| row["id"] == 1 && row["level"] == "摘要"));
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("已有可核对的摘要见 [1]"));
    assert!(turn.answer.contains("[15] Article 115"));
}

#[tokio::test]
async fn a_rejected_five_paper_limit_keeps_the_pubmed_survey_paging() {
    let (turn, contexts) = run(
        "只查 PubMed，帮我调研肝癌相关文献，不要只给我5篇",
        vec![SELECT_FIVE, FINISH, FINISH, FINISH, CITE_SURVEY_ABSTRACT],
        vec![(0, 5, false), (5, 5, false), (10, 5, false)],
        None,
    )
    .await;
    assert!(contexts[1]["maximum_sources"].is_null());
    assert_eq!(turn.agent_run.unwrap().tool_calls, 3);
    assert_eq!(turn.source_urls.len(), 15);
    assert!(turn.answer.contains("已有可核对的摘要见 [1]"));
    assert!(turn.answer.contains("[15] Article 115"));
}

#[tokio::test]
async fn routed_survey_reads_another_page_for_an_open_question_but_honors_an_explicit_target() {
    let survey = r#"{"action":"research","survey":true,"tool":{"name":"pubmed_search","query":"肝癌","count":5}}"#;
    let (open, contexts) = run(
        "只查 PubMed，肝癌领域有哪些研究方向和争议？",
        vec![survey, FINISH, FINISH, FINISH, CITE_SURVEY_ABSTRACT],
        vec![(0, 5, false), (5, 5, false), (10, 5, false)],
        None,
    )
    .await;
    assert_eq!(contexts[1]["minimum_pages"], 2);
    assert_eq!(contexts[2]["pages_read"], 2);
    assert_eq!(open.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(open.answer.contains("[15] Article 115"));

    let (limited, contexts) = run(
        "肝癌领域有哪些研究方向和争议？只需 2 篇论文。",
        vec![survey, r#"{"answer":"所选的文献见 [2]。"}"#],
        vec![(0, 2, false)],
        None,
    )
    .await;
    assert_eq!(contexts[1]["source_count"], 2);
    assert_eq!(
        limited.agent_run.unwrap().stop_reason,
        StopReason::Completed
    );
    assert!(limited.answer.contains("所选的文献见 [2]"));
}

#[tokio::test]
async fn requested_total_survives_early_finish_and_caps_the_last_requested_page() {
    for decision in [FINISH, NEXT_FIVE] {
        let (turn, contexts) = run(
            "请在 PubMed 调研 12 篇肝癌相关文献",
            vec![SELECT_FIVE, decision, decision, CITE_TWELVE],
            vec![(0, 5, false), (5, 5, false), (10, 2, false)],
            None,
        )
        .await;

        assert_eq!(contexts[1]["source_count"], 5);
        assert_eq!(contexts[2]["source_count"], 10);
        assert_eq!(contexts[3]["source_count"], 12);
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
        assert!(turn.answer.contains("最后一批收录的题录见 [12]"));
        assert!(turn.answer.contains("[12] Article 112"));
    }
}

#[tokio::test]
async fn explicit_small_totals_cap_even_the_first_tool_request() {
    let examples = [
        ("只查 1 篇肝癌论文", r#"{"answer":"题录见 [1]。"}"#),
        ("只查 2 篇肝癌论文", r#"{"answer":"题录见 [2]。"}"#),
        ("只查三篇肝癌论文", r#"{"answer":"题录见 [3]。"}"#),
        ("只查 4 篇肝癌论文", r#"{"answer":"题录见 [4]。"}"#),
        ("只查五篇肝癌论文", CITE_FIVE),
    ];
    for (i, (question, answer)) in examples.into_iter().enumerate() {
        let expected = i + 1;
        let (turn, contexts) = run(
            question,
            vec![SELECT_FIVE, answer],
            vec![(0, expected, false)],
            None,
        )
        .await;

        assert_eq!(contexts[1]["source_count"], expected);
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
        assert!(turn
            .answer
            .contains(&format!("[{expected}] Article {}", 100 + expected)));
    }
}

#[tokio::test]
async fn explicit_zero_keeps_the_model_reply_without_starting_pubmed() {
    let (turn, contexts) = run(
        "请返回 0 篇肝癌文献，只说明检索思路",
        vec![
            SELECT_FIVE,
            r#"{"answer":"可以用主题词和同义词来制定检索式。"}"#,
        ],
        vec![],
        None,
    )
    .await;

    assert_eq!(contexts[1]["source_count"], 0);
    assert_eq!(contexts[1]["observations"], json!([]));
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("主题词和同义词"));
    assert!(turn.research_tool.is_none());
}

#[tokio::test]
async fn findings_summary_reuses_verified_abstracts_when_the_plan_omits_abstract_selection() {
    let (turn, contexts) = run(
        "请调研两篇肝癌论文并总结主要发现",
        vec![SELECT, r#"{"answer":"摘要依据见 [1]。"}"#],
        vec![(0, 2, false)],
        None,
    )
    .await;
    let observations = contexts.last().unwrap()["observations"].as_array().unwrap();
    assert_eq!(observations[0]["id"], 1);
    assert_eq!(observations[0]["level"], "摘要");
    assert!(observations[0]["text"]
        .as_str()
        .unwrap()
        .contains("Verified abstract."));
    assert_eq!(observations[1]["level"], "题录");
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(turn.answer.contains("摘要依据见 [1]"));
    assert_synthesis_sources(&turn, &contexts);
}

#[tokio::test]
async fn a_bibliography_request_delivers_observed_records_without_model_synthesis() {
    let (turn, contexts) = run(
        "请调研两篇肝癌论文，只列题录",
        vec![SELECT_ABSTRACTS],
        vec![(0, 2, false)],
        None,
    )
    .await;
    assert_eq!(contexts.len(), 1);
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("[1] Article 101 · 题录"));
    assert!(turn.answer.contains("[2] Article 102 · 题录"));
    assert!(!turn.answer.contains("Verified abstract."));
    let tool = turn.research_tool.unwrap();
    assert!(tool.synthesis_sources.is_none());
    assert!(tool.pubmed_bibliography.is_some());
}

#[tokio::test]
async fn an_explicit_pmid_bibliography_does_not_need_a_readable_abstract() {
    let (turn, _) = run_fixture(
        "请只列题录，PubMed PMID 101",
        vec![r#"{"action":"research","tool":{"name":"pubmed_abstract","pmid":"101"}}"#],
        Some(1),
        1,
        1,
        |listener| {
            serve_pages(
                listener,
                vec![],
                Some((
                    &["101"],
                    json!({"structuredContent":{"articles":[
                        {"identifiers":{"pmid":"101"},"title":"Exact paper","abstract":42}
                    ]}}),
                )),
                1,
            );
        },
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("[1] Exact paper · 题录"));
    assert_eq!(turn.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/101/"]);
}

#[tokio::test]
async fn findings_summary_reads_only_visible_abstracts() {
    let result = json!({"structuredContent":{"articles":[
        {"identifiers":{"pmid":"106"},"abstract":"Evidence for the outcome."},
        {"identifiers":{"pmid":"107"},"abstract":null}
    ]}});
    let (turn, contexts) = run_fixture(
        "请在 PubMed 调研7篇肝癌论文并总结主要发现",
        vec![
            SELECT,
            r#"{"action":"read_next","count":2}"#,
            r#"{"answer":"可核对的资料见 [6]。"}"#,
        ],
        None,
        3,
        7,
        move |listener| {
            serve_pages(
                listener,
                vec![(0, 5, false), (5, 2, false)],
                Some((&["106", "107"], result)),
                7,
            );
        },
    )
    .await;
    let context = contexts.last().unwrap();
    assert_eq!(context["observations"][0]["id"], 6);
    assert_eq!(turn.source_urls.len(), 7);
    assert_eq!(
        context["observations"][0]["text"],
        "Evidence for the outcome."
    );
    assert_eq!(context["observations"][1]["level"], "题录（未收录摘要）");
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
}

#[tokio::test]
async fn fulfilling_the_requested_total_still_allows_selective_abstract_reading() {
    let read_one = r#"{"action":"read_abstracts","source_ids":[1]}"#;
    let answer = r#"{"answer":"本次选读的摘要见 [1]。"}"#;
    let (turn, contexts) = run_scenario(
        "调研两篇肝癌论文并参考摘要",
        vec![SELECT_ABSTRACTS, read_one, FINISH, answer],
        vec![(0, 2, false)],
        None,
        1,
        None,
        50,
    )
    .await;

    assert_eq!(contexts[1]["can_read_next"], false);
    assert_eq!(contexts[1]["available_abstract_sources"], json!([1, 2]));
    assert_eq!(contexts[3]["observations"][0]["level"], "摘要");
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("本次选读的摘要见 [1]"));
}

#[tokio::test]
async fn partial_results_explain_a_page_limit_or_exhausted_source() {
    let question = "请在 PubMed 调研 12 篇肝癌相关文献";
    let (limited, _) = run(
        question,
        vec![SELECT, FINISH, CITE_TEN],
        vec![(0, 5, false), (5, 5, false)],
        Some(2),
    )
    .await;
    assert_eq!(
        limited.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    assert!(limited.answer.contains("页数上限"));
    assert!(limited.answer.contains("第二批收录的题录见 [10]"));

    let (exhausted, contexts) = run_scenario(
        question,
        vec![SELECT, CITE_FIVE],
        vec![(0, 5, false)],
        None,
        0,
        None,
        5,
    )
    .await;
    assert_eq!(contexts[1]["source_count"], 5);
    assert!(exhausted.answer.contains("本次实际取得的题录见 [5]"));
    assert!(
        exhausted.answer.contains("12"),
        "应说明未达到用户要求的篇数"
    );
}
