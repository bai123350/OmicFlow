use super::*;
use std::collections::HashSet;

// Serve exactly the expected physical pages. The offset advances even when
// every PMID on the page has already been seen; only new IDs get metadata.
fn sparse_pages(listener: TcpListener, raw_pages: &[(&[&str], u64)]) {
    let mut offset = 0;
    let mut seen = HashSet::new();
    for &(ids, total) in raw_pages {
        let methods = [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call",
        ];
        for (i, method) in methods.iter().enumerate() {
            mock_exchange(&listener, "200 OK", |_, request| {
                assert_eq!(request["method"], *method);
                let result = match i {
                    0 => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
                    1 => Value::Null,
                    2 => {
                        json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]})
                    }
                    _ => {
                        assert_eq!(request["params"]["name"], "search_articles");
                        let args = &request["params"]["arguments"];
                        assert_eq!(args["retstart"].as_u64().unwrap_or(0), offset);
                        assert!(args["max_results"].as_u64().unwrap() >= ids.len() as u64);
                        json!({"structuredContent":{"pmids":ids,"total_count":total}})
                    }
                };
                json!({"id":request["id"],"jsonrpc":"2.0","result":result}).to_string()
            });
        }
        let end = offset + ids.len() as u64;
        if end > total {
            // Invalid rows must not trigger metadata requests or consume an offset.
            continue;
        }
        let fresh: Vec<_> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if !fresh.is_empty() {
            mock_exchange(&listener, "200 OK", |_, request| {
                assert_eq!(
                    request["params"],
                    json!({"name":"get_article_metadata","arguments":{"pmids":fresh}})
                );
                let rows: Vec<_> = fresh
                    .iter()
                    .map(|id| json!({"identifiers":{"pmid":id},"title":format!("Article {id}")}))
                    .collect();
                json!({"id":request["id"],"jsonrpc":"2.0","result":{"structuredContent":{"articles":rows}}}).to_string()
            });
        }
        offset = end;
    }
}

#[tokio::test]
async fn sparse_short_and_duplicate_pages_reach_the_next_new_pmid() {
    let first: &[&str] = &["101", "102"];
    let (turn, _) = run_fixture(
        "找几篇肝癌文献",
        vec![SELECT, NEXT, r#"{"answer":"另一篇见 [3]。"}"#],
        None,
        3,
        3,
        move |listener| sparse_pages(listener, &[(first, 5), (first, 5), (&["103"], 5)]),
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert!(turn.answer.contains("另一篇见 [3]") && turn.answer.contains("[3] Article 103"));
    let steps = turn.execution_trace.unwrap().steps;
    let physical = steps
        .iter()
        .filter(|step| step.label.starts_with("PubMed MCP"))
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 3);
    assert!(physical[1].output.contains("没有新的可用题录"));
    assert!(physical[2].output.contains("PMID 103"));
}

#[tokio::test]
async fn repeated_pages_respect_the_page_budget_and_stop_after_bounded_no_progress() {
    for (limit, pages, expected) in [
        (Some(2), 2, StopReason::SearchPageLimit),
        (Some(4), 4, StopReason::SearchPageLimit),
        (None, 4, StopReason::EvidenceExhausted),
    ] {
        let (turn, _) = run_fixture(
            "找几篇肝癌文献",
            vec![SELECT, NEXT, r#"{"answer":"已取得的研究见 [1]。"}"#],
            limit,
            pages,
            1,
            move |listener| {
                let repeats = vec![(&["101"][..], 99); pages];
                sparse_pages(listener, &repeats)
            },
        )
        .await;
        assert_eq!(turn.agent_run.unwrap().stop_reason, expected);
        assert!(turn.answer.contains("[1] Article 101"));
    }
}

#[tokio::test]
async fn inconsistent_search_pages_preserve_the_previous_bibliography_and_allow_continuation() {
    for invalid in [(&[][..], 99), (&["102", "103"][..], 2)] {
        let (turn, _) = run_fixture(
            "找几篇肝癌文献",
            vec![SELECT, NEXT, r#"{"answer":"本次题录见 [1]。"}"#],
            None,
            2,
            1,
            move |listener| sparse_pages(listener, &[(&["101"], 99), invalid]),
        )
        .await;
        assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
        assert!(turn.research_tool.unwrap().can_continue);
        assert!(turn.answer.contains("[1] Article 101") && !turn.answer.contains("Article 102"));
        let trace = turn.execution_trace.unwrap();
        assert!(trace
            .steps
            .iter()
            .any(|step| step.output.contains("匹配数量不一致")));
        assert!(trace
            .steps
            .iter()
            .all(|step| !step.output.contains("重试同一页")));
    }
}

#[tokio::test]
async fn corrected_pubmed_page_resumes_the_same_offset_and_a_shrunk_total_can_finish() {
    use crate::research::pubmed::{Query, SearchPages};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        sparse_pages(
            listener,
            &[
                (&["101"], 10),
                (&[], 10),
                (&["102", "103"], 2),
                (&["102"], 10),
                (&[], 1),
            ],
        );
    });
    FIXTURE_ENDPOINT
        .scope(endpoint, async {
            let mut pages = SearchPages::new(Query::new("肝癌").unwrap());
            assert!(pages.next(5).await.unwrap().has_more);
            let cursor = pages.cursor();
            for _ in 0..2 {
                let failure = pages
                    .next_with_retry(5, |_| panic!("invalid result was retried"))
                    .await;
                assert!(failure.err().unwrap().contains("匹配数量不一致"));
                assert_eq!(pages.cursor(), cursor);
            }
            let mut reopened = SearchPages::resume(&cursor).unwrap();
            let corrected = reopened.next(5).await.unwrap();
            assert_eq!(corrected.articles[0].id, "102");
            assert_eq!(reopened.cursor().offset(), 2);
            assert!(corrected.has_more);
            let end = reopened.next(5).await.unwrap();
            assert_eq!(end.total, 1);
            assert!(end.articles.is_empty() && !end.has_more);
            assert_eq!(reopened.cursor().offset(), 2);
        })
        .await;
    server.join().unwrap();
}
