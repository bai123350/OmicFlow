use super::*;

#[tokio::test]
async fn initial_survey_uses_an_earlier_cached_abstract_when_the_visible_title_has_none() {
    let review = Review::configured().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: 2,
                max_context_sources: Some(1),
                max_search_pages: Some(1),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let page = review.page(0, 5, 10);
    let model = review.model(vec![SELECT, r#"{"answer":"可核对的摘要见 [1]。"}"#]);
    let turn = review.send("调研肝癌的文献", FIRST, None).await.unwrap();
    page.join().unwrap();
    let requests = model.join().unwrap();
    let context = &requests[1]["context"];
    let rows = context["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], 1);
    assert_eq!(rows[0]["level"], "摘要");
    assert!(rows[0]["text"]
        .as_str()
        .unwrap()
        .contains("Verified abstract."));
    assert_eq!(turn.source_urls.len(), 5);
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(turn.answer.contains("可核对的摘要见 [1]"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn ordinary_survey_with_readable_evidence_corrects_a_title_only_citation() {
    let review = Review::configured().await;
    let page = review.page(0, 5, 10);
    let model = review.model(vec![
        SELECT,
        r#"{"answer":"仅据题录归纳了结果 [2]。"}"#,
        r#"{"answer":"本轮读到的摘要见 [1]。"}"#,
    ]);
    let turn = review.send("调研肝癌的文献", FIRST, None).await.unwrap();
    assert!(turn.answer.contains("本轮读到的摘要见 [1]"));
    assert!(!turn.answer.contains("仅据题录"));
    page.join().unwrap();
    let requests = model.join().unwrap();
    let first = &requests[1]["context"];
    let corrected = &requests[2]["context"];
    assert_eq!(first["require_readable_citation"], true);
    assert_eq!(first["observations"], corrected["observations"]);
    assert!(corrected["citation_feedback"]
        .as_str()
        .unwrap()
        .contains("摘要"));
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
}

fn second_page(listener: TcpListener) {
    let rpc = |method: &str, result: Value| {
        mock_exchange(&listener, "200 OK", |_, packet| {
            assert_eq!(packet["method"], method);
            json!({"jsonrpc":"2.0","id":packet["id"],"result":result}).to_string()
        })
        .1
    };
    rpc(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
    );
    rpc("notifications/initialized", Value::Null);
    rpc(
        "tools/list",
        json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
    );
    let pmids = ["106", "107", "108", "109", "110"];
    let search = rpc(
        "tools/call",
        json!({"structuredContent":{"pmids":pmids,"total_count":10}}),
    );
    assert_eq!(
        search["params"],
        json!({"name":"search_articles","arguments":{"query":"liver cancer","max_results":5,"retstart":5}})
    );

    let rows: Vec<_> = pmids
        .iter()
        .map(|&pmid| {
            let mut row = json!({"identifiers":{"pmid":pmid},"title":format!("Article {pmid}")});
            if pmid == "107" {
                row["abstract"] = "New findings in the abstract of PMID 107.".into();
            }
            row
        })
        .collect();
    let metadata = rpc("tools/call", json!({"structuredContent":{"articles":rows}}));
    assert_eq!(
        metadata["params"],
        json!({"name":"get_article_metadata","arguments":{"pmids":pmids}})
    );
}

#[tokio::test]
async fn survey_after_reopen_includes_a_new_cached_abstract_in_a_tight_synthesis_window() {
    let review = Review::configured().await;
    let question = "继续调研肝癌的文献";
    let server = review.page(0, 5, 10);
    let model = review.model(vec![SELECT, r#"{"answer":"首批摘要见 [4]。"}"#]);
    let first = review.send(question, FIRST, None).await.unwrap();
    server.join().unwrap();
    let first_requests = model.join().unwrap();
    let first_rows = first_requests[1]["context"]["observations"]
        .as_array()
        .unwrap();
    assert_eq!(
        first_rows
            .iter()
            .filter(|row| row["level"] == "摘要")
            .count(),
        2
    );
    assert_eq!(first.source_urls.len(), 5);

    // Both slots could otherwise be filled by the two already-read abstracts.
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(2),
                max_search_pages: Some(1),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let connector = review.connector.try_clone().unwrap();
    let server = thread::spawn(move || second_page(connector));
    let provider = review.provider.try_clone().unwrap();
    let model = thread::spawn(move || {
        let (_, request) = mock_exchange(&provider, "200 OK", |_, packet| {
            let input: Value =
                serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap()).unwrap();
            let rows = input["context"]["observations"].as_array().unwrap();
            let cited = rows
                .iter()
                .rev()
                .find(|row| row["level"] == "摘要")
                .unwrap()["id"]
                .as_u64()
                .unwrap();
            reply(
                &json!({"answer":format!("本轮可核对的摘要见 [{cited}]。")}).to_string(),
                "stop",
            )
            .to_string()
        });
        serde_json::from_str::<Value>(request["messages"][1]["content"].as_str().unwrap()).unwrap()
    });
    let next = review.send(question, NEXT_TURN, None).await.unwrap();
    server.join().unwrap();
    let request = model.join().unwrap();
    let rows = request["context"]["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let fresh = rows
        .iter()
        .find(|row| row["id"] == 7)
        .expect("new readable source");
    assert_eq!(fresh["title"], "Article 107");
    assert_eq!(fresh["level"], "摘要");
    assert_eq!(fresh["text"], "New findings in the abstract of PMID 107.");
    assert_eq!(next.source_urls.len(), 10);
    assert!(next.source_urls.starts_with(&first.source_urls));
    assert!(next.answer.contains("本轮可核对的摘要见 [7]"));
    assert_synthesis_sources(&next, std::slice::from_ref(&request["context"]));
    assert_eq!(next.agent_run.unwrap().tool_calls, 1);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}
