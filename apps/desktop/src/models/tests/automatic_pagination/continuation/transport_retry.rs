use super::*;

fn rpc(listener: &TcpListener, method: &str, result: Value) -> Value {
    mock_exchange(listener, "200 OK", |_, packet| {
        assert_eq!(packet["method"], method);
        json!({"jsonrpc":"2.0","id":packet["id"],"result":result}).to_string()
    })
    .1
}

fn initialize(listener: &TcpListener) {
    rpc(
        listener,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
    );
    rpc(listener, "notifications/initialized", Value::Null);
    rpc(
        listener,
        "tools/list",
        json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
    );
}

// Fail metadata after the connector has already returned the second page's IDs.
fn fail_second_page(listener: &TcpListener, status: &str) {
    initialize(listener);
    let ids = ["106", "107", "108", "109", "110"];
    let search = rpc(
        listener,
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
async fn fifth_page_metadata_tool_error_recovers_by_pmid_or_keeps_the_saved_cursor() {
    use crate::research::pubmed::{SearchCursor, SearchPages};
    const IDS: [&str; 5] = ["125", "122", "124", "123", "121"];
    let seen: Vec<_> = (101..=120).map(|n| n.to_string()).collect();
    let cursor: SearchCursor = serde_json::from_value(json!({
        "original_query":"虚拟细胞", "sent_query":"virtual cell", "reformulated":true,
        "offset":20, "seen_pmids":seen, "finished":false, "include_abstracts":true
    }))
    .unwrap();
    for all_fail in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let connector = listener.try_clone().unwrap();
        let (done, completed) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            initialize(&connector);
            let search = rpc(
                &connector,
                "tools/call",
                json!({
                    "structuredContent":{"pmids":IDS,"total_count":30}
                }),
            );
            assert_eq!(
                search["params"],
                json!({"name":"search_articles","arguments":{
                    "query":"virtual cell","max_results":5,"retstart":20
                }})
            );
            let metadata = |ids: &[&str], result| {
                let request = rpc(&connector, "tools/call", result);
                assert_eq!(
                    request["params"],
                    json!({"name":"get_article_metadata","arguments":{"pmids":ids}})
                );
            };
            metadata(&IDS, json!({"isError":true}));
            for id in IDS {
                let result = if all_fail || id == "124" {
                    json!({"isError":true})
                } else {
                    json!({"structuredContent":{"articles":[
                        {"identifiers":{"pmid":"124"},"title":"Unrelated title","abstract":"Unrelated abstract"},
                        {"identifiers":{"pmid":id},"title":format!("Article {id}"),"abstract":format!("Abstract {id}")}
                    ]}})
                };
                metadata(&[id], result);
            }
            done.send(()).unwrap();
        });
        let mut pages = SearchPages::resume(&cursor).unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(6),
            FIXTURE_ENDPOINT.scope(endpoint, pages.next_with_retry(5, |_| {})),
        )
        .await
        .expect("additional PubMed request beyond the expected metadata calls");
        if all_fail {
            assert!(result.is_err());
            assert_eq!(pages.cursor(), cursor);
        } else {
            let result = result.unwrap();
            assert!(result.has_more);
            assert_eq!(result.articles.len(), IDS.len());
            for (article, id) in result.articles.iter().zip(IDS) {
                assert_eq!(article.id, id);
                assert_eq!(
                    article.url,
                    format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")
                );
                if id == "124" {
                    assert!(article.title.contains("未能取得题录详情"));
                    assert!(pages.needs_abstract_lookup(id));
                } else {
                    assert_eq!(article.title, format!("Article {id}"));
                    assert_eq!(pages.cached_abstract(id).unwrap(), format!("Abstract {id}"));
                }
            }
            assert_eq!(pages.cursor().offset(), 25);
        }
        completed
            .recv_timeout(Duration::from_secs(1))
            .expect("missing individual PMID lookup");
        server.join().unwrap();
        assert_no_calls(&listener);
    }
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
