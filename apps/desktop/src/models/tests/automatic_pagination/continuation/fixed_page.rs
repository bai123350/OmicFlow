use super::*;
use crate::research::sources::SEARCH_PAGE_FIXTURE;

#[tokio::test]
async fn reopened_pubmed_tail_consumes_the_finished_page_without_refetching() {
    let review = Review::first_page(6).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    // Five numbered rows have been displayed. The adapter has fetched and
    // committed the sixth PMID, but its display row is still buffered.
    let mut saved = chat.literature_cursor(None).unwrap().clone();
    let progress = &mut saved["state"]["progress"];
    progress["pending"] = json!([{
        "providers":["pubmed"], "pmid":"106", "locator":"PMID 106",
        "title":"Buffered paper", "level":"题录", "text":null,
        "urls":["https://pubmed.ncbi.nlm.nih.gov/106/"]
    }]);
    progress["next_page"] = json!(2);
    progress["has_more"] = json!(false);
    let cursor = &mut progress["pubmed_cursor"];
    cursor["finished"] = json!(true);
    cursor["offset"] = json!(6);
    cursor["seen_pmids"]
        .as_array_mut()
        .unwrap()
        .push(json!("106"));
    chat.remember_literature_cursor(None, FIRST, saved);
    store.save(revision, chat).await.unwrap();

    let model = review.model(vec![r#"{"answer":"末页收录的题录见 [6]。"}"#]);
    let resumed = review.send("继续", NEXT_TURN, None).await.unwrap();
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 0);
    assert_eq!(resumed.source_urls.len(), 6);
    assert!(resumed.answer.contains("[6] Buffered paper"));
    assert!(!resumed.research_tool.unwrap().can_continue);
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

fn fixed_crossref_page(source: &str, arguments: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(arguments["papers_only"], true);
    assert_eq!(arguments["query"], "graph neural networks");
    let index = arguments["page_index"].as_u64().unwrap_or(0);
    assert!(index < 2, "queried past the last page");
    let rows: Vec<_> = (index * 5 + 1..=index * 5 + 5)
        .map(|id| {
            json!({
                "id": format!("10.1234/fixed{id}"), "title": format!("Fixed {id}"),
                "url": format!("https://doi.org/10.1234/fixed{id}"), "detail": null,
            })
        })
        .collect();
    json!({"records":rows, "has_more":index == 0, "total":10})
}

#[tokio::test]
async fn continues_a_fixed_page_tail_and_receives_a_fresh_network_page_budget() {
    let review = Review::configured().await;
    SEARCH_PAGE_FIXTURE.scope(fixed_crossref_page, async {
        let model = review.model(vec![
            r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"图神经网络"}}"#,
            r#"{"query":"graph neural networks"}"#,
            r#"{"answer":"首次取得的题录见 [2]。"}"#,
        ]);
        let first = review.send("请从 Crossref 查 2 篇图神经网络论文", FIRST, None).await.unwrap();
        let requests = model.join().unwrap();
        assert_eq!(requests[1]["question"], "图神经网络");
        assert_eq!(requests[1]["context"], json!({"previous_query": null}));
        assert_eq!(first.source_urls.len(), 2);
        assert_eq!(first.agent_run.unwrap().tool_calls, 1);
        let search = &first.research_tool.as_ref().unwrap().database_searches[0];
        assert_eq!((search.pages_read, search.returned, search.added), (1, 5, 2));
        assert!(first.research_tool.unwrap().can_continue);

        let model = review.model(vec![r#"{"action":"read_next"}"#,
            r#"{"answer":"第一页后续结果 [3] 与第二页结果 [7] 均已收录。"}"#]);
        let resumed = review.send("继续", NEXT_TURN, None).await.unwrap();
        let requests = model.join().unwrap();
        // Three buffered records are admitted before deciding whether to fetch
        // page two. The new turn still has its full one-page network budget.
        assert_eq!(requests[0]["context"]["source_count"], 5);
        assert_eq!(requests[0]["context"]["search_pages_used"], 0);
        assert_eq!(requests[0]["context"]["can_read_next"], true);
        assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
        assert_eq!(resumed.source_urls.len(), 7);
        assert!(resumed.answer.contains("[3] Fixed 3") && resumed.answer.contains("[7] Fixed 7"));
        assert!(resumed.research_tool.unwrap().can_continue);

        let model = review.model(vec![r#"{"answer":"末页剩余题录见 [10]。"}"#]);
        let last = review.send("继续检索", LAST, None).await.unwrap();
        model.join().unwrap();
        assert_eq!(last.agent_run.unwrap().tool_calls, 0);
        let search = &last.research_tool.as_ref().unwrap().database_searches[0];
        assert_eq!((search.pages_read, search.returned, search.added), (2, 10, 10));
        assert_eq!(last.source_urls.len(), 10);
        assert!(last.answer.contains("[10] Fixed 10"));
        assert!(!last.research_tool.unwrap().can_continue);
    }).await;
}
