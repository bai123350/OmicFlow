use super::*;

const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;

fn crossref_page(ids: std::ops::RangeInclusive<usize>, has_more: bool) -> Value {
    let records: Vec<_> = ids.map(|id| {
        let doi = format!("10.1234/{id}");
        json!({"id": doi, "title": format!("Paper {id}"), "url": format!("https://doi.org/{doi}")})
    }).collect();
    let total = if has_more { 10 } else { records.len() };
    json!({"records": records, "total": total, "has_more": has_more})
}

fn uneven_first_pages(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert!(
        args.get("page_index").is_none(),
        "all rows fit in the first three topic pages"
    );
    let query = args["query"].as_str().unwrap();
    QUERIES.with(|log| log.borrow_mut().push(query.to_owned()));
    match query {
        "liver cancer accuracy" => crossref_page(1..=1, true),
        "liver cancer external validation" => crossref_page(2..=6, false),
        "liver cancer computational cost" => crossref_page(7..=8, false),
        _ => panic!("unexpected facet {query}"),
    }
}

fn overlapping_first_pages(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert!(args.get("page_index").is_none());
    match args["query"].as_str().unwrap() {
        "liver cancer accuracy" => crossref_page(1..=5, false),
        "liver cancer validation" | "liver cancer cost" | "liver cancer sensitivity" => {
            crossref_page(1..=1, false)
        }
        query => panic!("unexpected facet {query}"),
    }
}

#[tokio::test]
async fn buffered_facet_completes_the_target_at_the_page_limit() {
    let review = configured(3).await;
    let model = comparison_model_with_route(&review, ROUTE);
    let question = "只从 Crossref 检索 liver cancer 相关论文，总共只要8篇。综述并比较 accuracy、external validation、computational cost。";
    let scenario = async {
        let turn = review.send(question, FIRST, None).await.unwrap();
        model.join().unwrap();
        QUERIES.with(|log| {
            assert_eq!(
                log.borrow().as_slice(),
                [
                    "liver cancer accuracy",
                    "liver cancer external validation",
                    "liver cancer computational cost"
                ]
            )
        });
        let run = turn.agent_run.unwrap();
        assert_eq!(run.tool_calls, 3);
        assert_eq!(turn.source_urls.len(), 8, "{}", turn.answer);
        assert_eq!(run.stop_reason, StopReason::Completed);
        assert!(
            turn.answer
                .contains("external validation · [2] [3] [4] [5] [8]"),
            "{}",
            turn.answer
        );
        let search = &turn.research_tool.as_ref().unwrap().database_searches[0];
        assert_eq!(
            (search.pages_read, search.returned, search.added),
            (3, 8, 8)
        );
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(uneven_first_pages, scenario),
        )
        .await;
}

#[tokio::test]
async fn buffered_facet_survives_three_other_facets_matching_the_same_doi() {
    let review = configured(4).await;
    let model = comparison_model_with_route(&review, ROUTE);
    let question = "只从 Crossref 检索 liver cancer 相关论文，总共只要4篇。综述并比较 accuracy、validation、cost、sensitivity。";
    let turn = SEARCH_PAGE_FIXTURE
        .scope(overlapping_first_pages, review.send(question, FIRST, None))
        .await
        .unwrap();
    model.join().unwrap();
    assert_eq!(turn.source_urls.len(), 4, "{}", turn.answer);
    let run = turn.agent_run.unwrap();
    assert_eq!(run.tool_calls, 4);
    assert_eq!(run.stop_reason, StopReason::Completed);
    let search = &turn.research_tool.as_ref().unwrap().database_searches[0];
    assert_eq!(
        (search.pages_read, search.returned, search.added),
        (4, 8, 4)
    );
    for facet in ["validation", "cost", "sensitivity"] {
        assert!(
            turn.answer.contains(&format!("{facet} · [1]")),
            "{}",
            turn.answer
        );
    }
}
