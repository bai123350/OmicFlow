use super::*;

async fn scenario<const UNIQUE: i32>(budget: u32, calls: usize, reason: StopReason) {
    let review = configured(budget).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"urban energy"},"subquestions":["electricity","costs"]}"#,
    ]);
    fn pages<const UNIQUE: i32>(source: &str, args: &Value) -> Value {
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
        let base = if page == 0 || UNIQUE == -1 {
            cell
        } else {
            3 - cell
        };
        let records: Vec<_> = (1..=5)
            .map(|i| {
                let n = if cell == UNIQUE && page == 1 && i == 5 {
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
        json!({"records":records,"total":if UNIQUE == -1 {15} else {10},"has_more":page == 0 || UNIQUE == -1})
    }
    let scenario = async {
        let turn = review.send("只从 Crossref 和 OpenAlex 检索 urban energy 论文，至少21篇。比较 electricity 和 costs。只列题录。", FIRST, None).await.unwrap();
        let run = turn.agent_run.as_ref().unwrap();

        QUERIES.with(|log| {
            let log = log.borrow();
            assert_eq!(
                log.as_slice(),
                &["0.0", "1.0", "2.0", "3.0", "0.1", "1.1", "2.1", "3.1"][..calls]
            );
        });
        assert_eq!(run.max_search_pages, Some(budget));
        assert_eq!(run.stop_reason, reason, "{}", turn.answer);
        assert_eq!(
            turn.source_urls.len(),
            if reason == StopReason::Completed {
                21
            } else {
                20
            }
        );
        let tool = turn.research_tool.as_ref().unwrap();
        if reason != StopReason::Completed {
            assert!(tool.can_continue);
            let text = tool
                .source_evidence
                .as_ref()
                .unwrap()
                .facet_summary
                .as_deref()
                .unwrap();
            if budget == 7 {
                assert!(text.contains("costs · Crossref · 下一页 2"), "{text}");
            } else {
                assert!(text.contains("本轮未发现新证据"), "{text}");
            }
        }
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(pages::<UNIQUE>, scenario),
        )
        .await;
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn duplicate_pages_do_not_hide_the_last_facet() {
    scenario::<3>(8, 8, StopReason::Completed).await;
    scenario::<3>(7, 7, StopReason::SearchPageLimit).await;
    scenario::<0>(8, 5, StopReason::Completed).await;
}

#[tokio::test]
async fn a_full_round_without_new_associations_pauses_instead_of_claiming_exhaustion() {
    scenario::<-1>(12, 8, StopReason::InsufficientEvidence).await;
}
