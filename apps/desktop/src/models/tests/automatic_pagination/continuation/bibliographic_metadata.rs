use super::*;

fn first_page(listener: TcpListener) {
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
    let ids = ["101", "102"];
    let search = rpc(
        "tools/call",
        json!({"structuredContent":{"pmids":ids,"total_count":3}}),
    );
    assert_eq!(
        search["params"],
        json!({"name":"search_articles","arguments":{"query":"liver cancer","max_results":2}})
    );
    // Metadata can arrive in a different order from the search results.
    let articles = json!([
        {"identifiers":{"pmid":"102"},"title":"Title alone"},
        {"identifiers":{"pmid":"101"},"title":"First paper",
         "authors":[{"fore_name":"Min","last_name":"Chen"},{"fore_name":"Rui","last_name":"Lin"}],
         "journal":{"title":"Fixture Journal"},
         "publication_date":{"year":"2021","month":"Mar","day":"01"}}
    ]);
    let metadata = rpc(
        "tools/call",
        json!({"structuredContent":{"articles":articles}}),
    );
    assert_eq!(
        metadata["params"],
        json!({"name":"get_article_metadata","arguments":{"pmids":ids}})
    );
}

fn check_bibliography(turn: &ChatTurn, synthesis: &Value) {
    let rows = &synthesis["context"]["observations"];
    assert_eq!(rows[0]["id"], 1);
    assert_eq!(rows[0]["title"], "First paper");
    assert_eq!(
        rows[0]["bibliography"],
        json!({
            "authors":["Min Chen", "Rui Lin"],"journal":"Fixture Journal","publication_date":"2021 Mar 01"
        })
    );
    assert_eq!(rows[1]["id"], 2);
    assert_eq!(rows[1]["title"], "Title alone");
    assert!(rows[1].get("bibliography").is_none());

    let (_, sources) = turn.answer.rsplit_once("\n\n来源\n\n").unwrap();
    let (first, rest) = sources.split_once("[2] Title alone").unwrap();
    assert!(first.contains("[1] First paper") && first.contains("PMID 101"));
    assert!(rest.contains("PMID 102"));
    for field in ["Min Chen", "Rui Lin", "Fixture Journal", "2021 Mar 01"] {
        assert!(
            first.contains(field),
            "missing {field} in source 1: {first}"
        );
        assert!(
            !rest.contains(field),
            "metadata assigned to another PMID: {rest}"
        );
    }
}

#[tokio::test]
async fn pubmed_bibliographic_metadata_reaches_synthesis_and_survives_continuation() {
    let review = Review::configured().await;
    let listener = review.connector.try_clone().unwrap();
    let connector = thread::spawn(move || first_page(listener));
    let model = review.model(vec![SELECT, r#"{"answer":"核对的题录见 [1] 和 [2]。"}"#]);
    let first = review
        .send("请查两篇肝癌论文，列出作者、期刊和发表日期。", FIRST, None)
        .await
        .unwrap();
    assert!(
        first.answer.contains("核对的题录见 [1] 和 [2]"),
        "{}",
        first.answer
    );
    check_bibliography(&first, &model.join().unwrap()[1]);
    connector.join().unwrap();

    let connector = review.page(2, 1, 3);
    let model = review.model(vec![r#"{"answer":"新增题录见 [3]。"}"#]);
    let next = review.send("再找一篇文献", NEXT_TURN, None).await.unwrap();
    assert!(next.answer.contains("新增题录见 [3]"), "{}", next.answer);
    check_bibliography(&next, &model.join().unwrap()[0]);
    assert!(next.answer.contains("[3] Article 103"));
    connector.join().unwrap();
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}
