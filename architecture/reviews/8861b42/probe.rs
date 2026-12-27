// Characterization of 8861b42, to include in the test module described in README.md.
// No real publications, external API requests or model calls.
#[tokio::test]
async fn review_duplicate_pages_hide_the_last_facet() {
    let review = configured(8).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"urban energy"},"subquestions":["electricity","costs"]}"#,
    ]);
    fn pages(source: &str, args: &Value) -> Value {
        let query = args["query"].as_str().unwrap();
        let page = args["page_index"].as_u64().unwrap_or(0);
        let cell = match (source, query) {
            ("crossref", "urban energy electricity") => 0,
            ("openalex", "urban energy costs") => 1,
            ("openalex", "urban energy electricity") => 2,
            ("crossref", "urban energy costs") => 3,
            _ => panic!("unexpected query {source} {query}"),
        };
        assert!(page <= 1);
        QUERIES.with(|log| log.borrow_mut().push(format!("{cell}.{page}")));
        let base = if page == 0 { cell } else { 3 - cell };
        let records: Vec<_> = (1..=5)
            .map(|i| {
                let n = if cell == 3 && page == 1 && i == 5 {
                    21
                } else {
                    5 * base + i
                };
                let (id, url) = if source == "crossref" {
                    let doi = format!("10.1234/test{n}");
                    let url = format!("https://doi.org/{doi}");
                    (doi, url)
                } else {
                    let key = format!("W{}", 123456780 + n);
                    let url = format!("https://openalex.org/{key}");
                    (key, url)
                };
                json!({"id":id,"title":format!("Energy study {n}"),"url":url,"detail":null})
            })
            .collect();
        json!({"records":records,"total":10,"has_more":page == 0})
    }
    let scenario = async {
        let turn = review.send("只从 Crossref 和 OpenAlex 检索 urban energy 论文，至少21篇。比较 electricity 和 costs。只列题录。", FIRST, None).await.unwrap();
        let run = turn.agent_run.as_ref().unwrap();
        QUERIES.with(|log| {
            let calls = log.borrow();
            println!(
                "calls={calls:?} sources={} stop={:?} budget={:?}",
                turn.source_urls.len(),
                run.stop_reason,
                run.max_search_pages
            );
            assert_eq!(
                calls.as_slice(),
                ["0.0", "1.0", "2.0", "3.0", "0.1", "1.1", "2.1"]
            );
        });
        assert_eq!(run.max_search_pages, Some(8));
        assert_eq!(run.stop_reason, StopReason::EvidenceExhausted);
        assert_eq!(turn.source_urls.len(), 20);
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(pages, scenario),
        )
        .await;
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}
