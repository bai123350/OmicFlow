use super::*;

// Fail metadata after the connector has already returned the second page's IDs.
fn fail_second_page(listener: &TcpListener, status: &str) {
    let rpc = |method: &str, result: Value| {
        mock_exchange(listener, "200 OK", |_, packet| {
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
    let ids = ["106", "107", "108", "109", "110"];
    let search = rpc(
        "tools/call",
        json!({"structuredContent":{"pmids":ids,"total_count":10}}),
    );
    assert_eq!(
        search["params"]["arguments"],
        json!({"query":"liver cancer","max_results":5,"retstart":5})
    );
    mock_exchange(listener, status, |_, packet| {
        assert_eq!(
            packet["params"],
            json!({"name":"get_article_metadata","arguments":{"pmids":ids}})
        );
        "invalid JSON".into()
    });
}

#[tokio::test]
async fn transient_metadata_failure_retries_the_same_page_once_and_records_its_recovery() {
    let review = Review::first_page(10).await;
    let listener = review.connector.try_clone().unwrap();
    let connector = thread::spawn(move || {
        fail_second_page(&listener, "503 Service Unavailable");
        serve_pages(listener, vec![(5, 5, false)], None, 10);
    });
    let model = review.model(vec![r#"{"answer":"第十条题录为 [10]。"}"#]);
    let turn = review.send("下一页", NEXT_TURN, None).await.unwrap();
    connector.join().unwrap();
    model.join().unwrap();
    assert_eq!(turn.source_urls.len(), 10);
    assert!(turn.answer.contains("[10] Article 110"));
    let trace = turn.execution_trace.unwrap();
    let pages: Vec<_> = trace
        .steps
        .iter()
        .filter(|step| step.label.contains("查题录"))
        .collect();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].output.contains("503") && pages[0].output.contains("重试同一页（偏移 5）"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn permanent_or_repeated_page_failures_stop_at_the_saved_offset() {
    for (status, retries) in [
        ("400 Bad Request", 0),
        ("500 Internal Server Error", 0),
        ("200 OK", 0),
        ("504 Gateway Timeout", 1),
    ] {
        let review = Review::first_page(10).await;
        let listener = review.connector.try_clone().unwrap();
        let connector = thread::spawn(move || {
            for _ in 0..=retries {
                fail_second_page(&listener, status);
            }
        });
        let model = review.model(vec![r#"{"answer":"先前取得的题录见 [5]。"}"#]);
        let turn = review.send("下一页", NEXT_TURN, None).await.unwrap();
        connector.join().unwrap();
        model.join().unwrap();
        assert_eq!(turn.source_urls.len(), 5);
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
        let trace = turn.execution_trace.unwrap();
        let step = trace
            .steps
            .iter()
            .find(|step| step.label.contains("查题录"))
            .unwrap();
        assert_eq!(step.output.matches("重试同一页").count(), retries);
        let store = ChatStore::new(review.directory.path().into());
        let (_, chat) = store.load().await.unwrap();
        assert_eq!(
            chat.literature_cursor(None).unwrap()["state"]["progress"]["pubmed_cursor"]["offset"],
            5
        );
        assert_no_calls(&review.connector);
    }
}

#[tokio::test]
async fn stopping_during_the_retry_backoff_never_sends_a_second_request() {
    use crate::research::pubmed::{Query, SearchCursor, SearchPages};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let failed = listener.try_clone().unwrap();
    let server = thread::spawn(move || fail_second_page(&failed, "502 Bad Gateway"));
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let cursor: SearchCursor = serde_json::from_value(json!({
        "original_query": Query::new("肝癌").unwrap().original(), "sent_query":"liver cancer",
        "offset":5, "seen_pmids":["101","102","103","104","105"], "finished":false,"include_abstracts":false
    })).unwrap();
    let mut pages = SearchPages::resume(&cursor).unwrap();
    let (stop, flag) = tokio::sync::watch::channel(false);
    let outcome = FIXTURE_ENDPOINT
        .scope(
            endpoint,
            crate::agent::research_stop::until_stopped(
                flag,
                pages.next_with_retry(5, |_| {
                    stop.send(true).unwrap();
                }),
            ),
        )
        .await;
    assert!(outcome.is_none());
    assert_eq!(pages.cursor(), cursor);
    server.join().unwrap();
    assert_no_calls(&listener);
}
