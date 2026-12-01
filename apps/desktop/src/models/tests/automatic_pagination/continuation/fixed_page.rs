use super::*;
use crate::research::sources::SEARCH_PAGE_FIXTURE;

fn fixed_crossref_page(source: &str, arguments: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(arguments["papers_only"], true);
    assert_eq!(arguments["query"], "图神经网络");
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
            r#"{"answer":"首次取得的题录见 [2]。"}"#,
        ]);
        let first = review.send("请从 Crossref 查 2 篇图神经网络论文", FIRST, None).await.unwrap();
        model.join().unwrap();
        assert_eq!(first.source_urls.len(), 2);
        assert_eq!(first.agent_run.unwrap().tool_calls, 1);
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
        assert_eq!(last.source_urls.len(), 10);
        assert!(last.answer.contains("[10] Fixed 10"));
        assert!(!last.research_tool.unwrap().can_continue);
    }).await;
}
