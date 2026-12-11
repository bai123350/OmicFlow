use super::*;
mod inflight;

const QUESTION: &str = "请调研两篇肝癌论文，先读至少两篇相关摘要，再总结主要发现。";
const SECOND_ABSTRACT: &str = "Verified second abstract.";
const EIGHT_ABSTRACTS: &str =
    "请在 PubMed 调研八篇肝癌论文，先读至少八篇相关摘要，再总结主要发现。";

fn two_pubmed_papers(review: &Review, supplement: Option<Value>) -> thread::JoinHandle<()> {
    let connector = review.connector.try_clone().unwrap();
    thread::spawn(move || {
        serve_pages(
            connector,
            vec![(0, 2, false)],
            supplement.map(|abstract_text| {
                (
                    &["102"][..],
                    json!({"structuredContent":{"articles":[
                        {"identifiers":{"pmid":"102"},"abstract":abstract_text,
                         "journal":{"title":"Supplement journal"}}
                    ]}}),
                )
            }),
            2,
        );
    })
}

#[tokio::test]
async fn an_explicit_abstract_minimum_reads_a_second_verified_source() {
    let review = Review::configured().await;
    let model = review.model(vec![
        SELECT,
        r#"{"answer":"对照两篇摘要，证据见 [1] 和 [2]。"}"#,
    ]);
    let mcp = two_pubmed_papers(&review, Some(json!(SECOND_ABSTRACT)));

    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    let context = &requests[1]["context"];
    let observations = context["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0]["id"], 1);
    assert_eq!(observations[0]["level"], "摘要");
    assert!(observations[0]["text"]
        .as_str()
        .unwrap()
        .contains("Verified abstract."));
    assert_eq!(observations[1]["id"], 2);
    assert_eq!(observations[1]["level"], "摘要");
    assert_eq!(observations[1]["text"], SECOND_ABSTRACT);
    assert_eq!(
        observations[1]["bibliography"]["journal"],
        "Supplement journal"
    );
    assert!(observations[0].get("bibliography").is_none());
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (2, 2, StopReason::Completed)
    );
    assert!(turn.answer.contains("证据见 [1] 和 [2]"));
    assert_bibliography(&turn);
    assert_synthesis_sources(&turn, std::slice::from_ref(context));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_partial_abstract_response_keeps_the_verifiable_abstracts() {
    for invalid_record in [
        None,
        Some(json!({"identifiers":{"pmid":"103"},"abstract":42})),
    ] {
        let review = Review::configured().await;
        let model = review.model(vec![
            SELECT,
            r#"{"answer":"对照两篇摘要，证据见 [1] 和 [2]。"}"#,
        ]);
        let connector = review.connector.try_clone().unwrap();
        let mcp = thread::spawn(move || {
            let mut articles =
                vec![json!({"identifiers":{"pmid":"102"},"abstract":SECOND_ABSTRACT})];
            articles.extend(invalid_record);
            serve_pages(
                connector,
                vec![(0, 3, false)],
                Some((
                    &["102", "103"],
                    json!({"structuredContent":{"articles":articles}}),
                )),
                3,
            );
        });

        let turn = review
            .send(
                "请调研三篇肝癌论文，先读至少两篇相关摘要，再总结主要发现。",
                FIRST,
                None,
            )
            .await
            .unwrap();
        mcp.join().unwrap();
        let requests = model.join().unwrap();
        let context = &requests[1]["context"];
        let observations = context["observations"].as_array().unwrap();
        assert_eq!(observations.len(), 3);
        assert_eq!(observations[0]["level"], "摘要");
        assert_eq!(observations[1]["level"], "摘要");
        assert_eq!(observations[1]["text"], SECOND_ABSTRACT);
        assert_eq!(observations[2]["level"], "题录");
        assert!(context["retrieval_note"]
            .as_str()
            .unwrap()
            .contains("PMID 103"));
        assert!(turn.answer.contains("证据见 [1] 和 [2]"));
        assert!(turn
            .source_urls
            .iter()
            .any(|url| url == "https://pubmed.ncbi.nlm.nih.gov/103/"));
        assert_synthesis_sources(&turn, std::slice::from_ref(context));
        assert_no_calls(&review.provider);
        assert_no_calls(&review.connector);
    }
}

async fn review_for_eight_abstracts() -> Review {
    let review = Review::configured().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_search_pages: Some(2),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    review
}

fn supplemental_metadata(pmids: &[&str]) -> Value {
    let articles = pmids
        .iter()
        .map(|pmid| {
            json!({"identifiers":{"pmid":pmid},"abstract":format!("Verified abstract for PMID {pmid}.")})
        })
        .collect::<Vec<_>>();
    json!({"structuredContent":{"articles":articles}})
}

fn serve_first_seven_abstracts(connector: TcpListener) {
    let supplement = ["102", "103", "105", "106", "107"];
    serve_pages(
        connector,
        vec![(0, 5, false), (5, 3, false)],
        Some((&supplement, supplemental_metadata(&supplement))),
        8,
    );
}

fn serve_last_abstract(connector: TcpListener) {
    serve_pages(
        connector,
        vec![],
        Some((&["108"], supplemental_metadata(&["108"]))),
        8,
    );
}

#[tokio::test]
async fn a_large_abstract_minimum_can_be_met_across_two_supplements() {
    let review = review_for_eight_abstracts().await;
    let model = review.model(vec![
        SELECT,
        r#"{"action":"read_next","count":3}"#,
        r#"{"answer":"八篇摘要已核对，最新一篇见 [8]。"}"#,
    ]);
    let connector = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_first_seven_abstracts(connector.try_clone().unwrap());
        serve_last_abstract(connector);
    });

    let turn = review.send(EIGHT_ABSTRACTS, FIRST, None).await.unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    let context = &requests[2]["context"];
    assert_eq!(context["minimum_abstracts"], 8);
    let observations = context["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 8);
    assert!(observations.iter().all(|row| row["level"] == "摘要"));
    assert_eq!(observations[7]["id"], 8);
    assert_eq!(observations[7]["text"], "Verified abstract for PMID 108.");
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (3, 4, StopReason::Completed)
    );
    assert!(turn.answer.contains("最新一篇见 [8]"));
    assert_eq!(turn.source_urls.len(), 8);
    assert_synthesis_sources(&turn, std::slice::from_ref(context));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_unfinished_abstract_review_resumes_after_the_last_bibliography_page() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    let mut settings = AgentSettings {
        max_search_pages: Some(1),
        max_context_sources: Some(1),
        ..AgentSettings::default()
    };
    store
        .write_research_setting("agent", settings)
        .await
        .unwrap();
    let model = review.model(vec![SELECT]);
    let mcp = two_pubmed_papers(&review, None);

    let first = review.send(QUESTION, FIRST, None).await.unwrap();
    mcp.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 1);
    assert_bibliography(&first);
    assert!(first.answer.contains("未达到至少 2 篇"));
    assert!(first.research_tool.as_ref().unwrap().can_continue);
    review
        .assert_receipt_intent(&first, Some("review_abstracts"))
        .await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);

    let error = review.send("下一页", NEXT_TURN, None).await.unwrap_err();
    assert!(error.contains("已读完本次检索的题录"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);

    settings.max_context_sources = Some(2);
    store
        .write_research_setting("agent", settings)
        .await
        .unwrap();
    let model = review.model(vec![r#"{"answer":"续用已核对的两篇摘要 [1] 和 [2]。"}"#]);
    let connector = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pages(
            connector,
            vec![],
            Some((
                &["102"],
                json!({"structuredContent":{"articles":[
                    {"identifiers":{"pmid":"102"},"abstract":SECOND_ABSTRACT}
                ]}}),
            )),
            2,
        );
    });

    let resumed = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    let context = &requests[0]["context"];
    let observations = context["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0]["id"], 1);
    assert_eq!(observations[0]["level"], "摘要");
    assert_eq!(observations[1]["id"], 2);
    assert_eq!(observations[1]["level"], "摘要");
    assert_eq!(observations[1]["text"], SECOND_ABSTRACT);
    assert_eq!(context["source_count"], 2);
    assert_eq!(context["minimum_abstracts"], 2);
    assert_bibliography(&resumed);
    assert!(resumed.answer.contains("续用已核对的两篇摘要"));
    assert!(!resumed.research_tool.as_ref().unwrap().can_continue);
    assert_synthesis_sources(&resumed, std::slice::from_ref(context));
    let run = resumed.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (1, 1, StopReason::Completed)
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_unmet_abstract_minimum_preserves_the_bibliography_without_synthesis() {
    for context_limit in [None, Some(1)] {
        let review = Review::configured().await;
        ChatStore::new(review.directory.path().into())
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_search_pages: Some(1),
                    max_context_sources: context_limit,
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();
        let model = review.model(vec![SELECT]);
        let mcp = two_pubmed_papers(&review, context_limit.is_none().then_some(Value::Null));

        let turn = review.send(QUESTION, FIRST, None).await.unwrap();
        mcp.join().unwrap();
        assert_eq!(model.join().unwrap().len(), 1);
        assert_bibliography(&turn);
        assert!(turn
            .answer
            .contains("本次可供综述核对的摘要有 1 篇，未达到至少 2 篇的要求。"));
        assert!(turn.answer.contains("原文节选 · Verified abstract."));
        assert!(turn
            .research_tool
            .as_ref()
            .unwrap()
            .synthesis_sources
            .is_none());
        let run = turn.agent_run.unwrap();
        assert_eq!(run.iterations, 1);
        assert_eq!(run.tool_calls, if context_limit.is_none() { 2 } else { 1 });
        assert_eq!(serde_json::json!(run.stop_reason), "insufficient_evidence");
        if context_limit.is_none() {
            assert!(!turn.research_tool.as_ref().unwrap().can_continue);
            let exhausted = review.send("继续检索", NEXT_TURN, None).await.unwrap();
            assert!(exhausted.answer.contains("已读完原检索式"));
            let run = exhausted.agent_run.unwrap();
            assert_eq!(
                (run.iterations, run.tool_calls, run.stop_reason),
                (0, 0, StopReason::EvidenceExhausted)
            );
        }
        assert_no_calls(&review.provider);
        assert_no_calls(&review.connector);
    }
}

#[tokio::test]
async fn exhausted_lookup_distinguishes_empty_results_from_insufficient_reading_material() {
    for total in [0, 1] {
        let review = Review::configured().await;
        let model = review.model(vec![SELECT]);
        let mcp = review.page(0, 3, total);
        let turn = review
            .send(
                "请调研三篇肝癌论文，先读至少两篇相关摘要，再总结主要发现。",
                FIRST,
                None,
            )
            .await
            .unwrap();
        mcp.join().unwrap();
        assert_eq!(model.join().unwrap().len(), 1);
        assert_eq!(turn.source_urls.len(), total);
        let reason = serde_json::json!(turn.agent_run.unwrap().stop_reason);
        if total == 0 {
            assert_eq!(reason, "evidence_exhausted");
            assert!(turn.answer.contains("未找到"));
        } else {
            assert_eq!(reason, "insufficient_evidence");
            assert!(turn.answer.contains("未达到至少 2 篇"));
            assert!(turn.answer.contains("实际收录 1 篇"));
        }
        assert_no_calls(&review.provider);
        assert_no_calls(&review.connector);
    }
}

fn assert_bibliography(turn: &ChatTurn) {
    assert_eq!(
        turn.source_urls,
        [
            "https://pubmed.ncbi.nlm.nih.gov/101/",
            "https://pubmed.ncbi.nlm.nih.gov/102/"
        ]
    );
    assert!(turn.answer.contains("[1] Article 101"));
    assert!(turn.answer.contains("[2] Article 102"));
}
