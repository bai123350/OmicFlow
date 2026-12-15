use super::*;

fn page(source: &str, args: &Value) -> Value {
    let page = args["page_index"].as_u64().unwrap_or(0);
    match (source, page) {
        ("openalex", 0 | 1) => {
            let id = format!("W{}", page + 1);
            json!({"records":[{"id":id,"title":format!("Paper {id}"),"url":format!("https://openalex.org/{id}")}],"has_more":true})
        }
        ("crossref", 0) => {
            // Different raw identifiers for the same DOI are only resolved when admitted.
            let records: Vec<_> = ["b", "c", "C", "d"].iter().map(|suffix| {
                let doi = format!("10.1234/{suffix}");
                json!({"id":doi,"title":format!("Paper {suffix}"),"url":format!("https://doi.org/{doi}")})
            }).collect();
            json!({"records":records,"has_more":false})
        }
        _ => panic!("unexpected {source} page {page}"),
    }
}

#[tokio::test]
async fn a_reopened_pair_consumes_secondary_records_before_requesting_a_new_primary_page() {
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"openalex","query":"liver cancer"},"secondary_index":"crossref"}"#;
    for extra in [2, 3] {
        let review = configured(2).await;
        let store = ChatStore::new(review.directory.path().into());
        let question = "只从 OpenAlex 和 Crossref 检索 liver cancer 相关文献，总共只要2篇。";
        let model = comparison_model_with_route(&review, ROUTE);
        let initial = SEARCH_PAGE_FIXTURE
            .scope(page, review.send(question, FIRST, None))
            .await
            .unwrap();
        model.join().unwrap();
        assert_eq!(initial.agent_run.unwrap().tool_calls, 2);
        assert_eq!(
            initial.source_urls,
            ["https://openalex.org/W1", "https://doi.org/10.1234/b"]
        );
        let receipt = &initial.research_tool.as_ref().unwrap().database_searches[1];
        assert_eq!(
            (receipt.pages_read, receipt.returned, receipt.added),
            (1, 4, 1)
        );
        store
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_search_pages: Some(1),
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();

        let model = comparison_model_with_route(&review, ROUTE);
        let more = format!("再查{extra}篇");
        let resumed = SEARCH_PAGE_FIXTURE
            .scope(page, review.send_from(&more, NEXT_TURN, None, Some(FIRST)))
            .await
            .unwrap();
        model.join().unwrap();
        assert_eq!(resumed.source_urls.len(), 2 + extra, "{}", resumed.answer);
        assert_eq!(
            resumed.agent_run.unwrap().stop_reason,
            StopReason::Completed
        );
        assert_eq!(resumed.agent_run.unwrap().tool_calls, (extra - 2) as u32);
        assert_eq!(&resumed.source_urls[..2], initial.source_urls);
        assert_eq!(
            &resumed.source_urls[2..4],
            ["https://doi.org/10.1234/c", "https://doi.org/10.1234/d"]
        );
        let receipts = &resumed.research_tool.as_ref().unwrap().database_searches;
        let (primary, secondary) = (&receipts[0], &receipts[1]);
        assert_eq!(
            json!(secondary)["batches"],
            json!([
                {"page":1,"query":"liver cancer","status":"succeeded","returned":4},
                {"page":1,"query":"liver cancer","status":"cached","added":2}
            ])
        );
        assert_eq!(json!(primary)["batches"][extra - 2]["page"], extra - 1);
        assert_eq!(
            (secondary.pages_read, secondary.returned, secondary.added),
            (1, 4, 3)
        );
        assert_eq!(
            (primary.pages_read, primary.returned, primary.added),
            ((extra - 1) as u32, extra - 1, extra - 1)
        );
        let (_, chat) = store.load().await.unwrap();
        let cursor = &chat.literature_cursor(None).unwrap()["state"]["progress"];
        assert_eq!(cursor["next_page"], extra - 1);
        assert_eq!(cursor["comparison"]["cursor"]["next_page"], 1);
        if extra == 3 {
            assert_eq!(resumed.source_urls[4], "https://openalex.org/W2");
        }
    }
}
