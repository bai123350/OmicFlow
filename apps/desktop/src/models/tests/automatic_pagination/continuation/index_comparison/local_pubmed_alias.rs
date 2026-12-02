use super::*;

const MELANOMA_COMPARISON: &str = r#"{"action":"research","tool":{"name":"pubmed_search","query":"黑色素瘤"},"secondary_index":"crossref"}"#;

fn crossref_page(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(args["query"], "melanoma");
    let page = args["page_index"].as_u64().unwrap_or(0);
    let ids = match page {
        0 => 1..=5,
        1 => 6..=7,
        _ => panic!("unexpected Crossref page {page}"),
    };
    let rows: Vec<_> = ids.map(|id| {
        let doi = format!("10.1234/melanoma-{id}");
        json!({"id":doi,"title":format!("Crossref article {id}"),"url":format!("https://doi.org/{doi}")})
    }).collect();
    json!({"records":rows,"has_more":page == 0,"total":7})
}

#[tokio::test]
async fn pubmed_local_alias_is_sent_to_crossref_and_reused_after_reopen() {
    let review = configured(2).await;
    SEARCH_PAGE_FIXTURE
        .scope(crossref_page, async {
            let primary = review.page_for_query(0, 5, 1, "melanoma");
            let model = comparison_model_with_route(&review, MELANOMA_COMPARISON);
            let first = review
                .send(
                    "请从 PubMed 和 Crossref 检索 8 篇黑色素瘤论文。",
                    FIRST,
                    None,
                )
                .await
                .unwrap();
            assert!(first.answer.contains("本次对照"), "{}", first.answer);
            primary.join().unwrap();
            model.join().unwrap();
            assert_eq!(first.source_urls.len(), 6);
            assert_eq!(providers(&first, 1), ["pubmed"]);
            assert_eq!(providers(&first, 6), ["crossref"]);
            assert!(first.research_tool.as_ref().unwrap().can_continue);

            let model = comparison_model_with_route(&review, MELANOMA_COMPARISON);
            let resumed = review
                .send("继续调研黑色素瘤的文献", NEXT_TURN, None)
                .await
                .unwrap();
            assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
            model.join().unwrap();
            assert_eq!(&resumed.source_urls[..6], &first.source_urls);
            assert_eq!(resumed.source_urls[7], "https://doi.org/10.1234/melanoma-7");
            assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
            assert_no_calls(&review.connector);
            assert_no_calls(&review.provider);
        })
        .await;
}
