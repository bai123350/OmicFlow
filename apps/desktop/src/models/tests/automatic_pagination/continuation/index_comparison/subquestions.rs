use super::*;
mod buffered;
mod evidence_actions;

tokio::task_local! {
    static QUERIES: RefCell<Vec<String>>;
}

#[tokio::test]
async fn routed_subquestions_keep_both_requested_indexes_and_publication_years() {
    let review = configured(4).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"subquestions":["sensitivity","specificity"]}"#,
    ]);
    let scenario = async {
        let turn = review.send("只从 Crossref 和 OpenAlex 检索 2023 年至 2024 年发表的 liver cancer 论文。分题综述：一问 sensitivity，二问 specificity。只列题录。", FIRST, None).await.unwrap();
        assert_eq!(turn.agent_run.unwrap().tool_calls, 4, "{}", turn.answer);
        QUERIES.with(|log| {
            assert_eq!(
                log.borrow().as_slice(),
                [
                    "crossref liver cancer sensitivity",
                    "openalex liver cancer specificity",
                    "openalex liver cancer sensitivity",
                    "crossref liver cancer specificity"
                ]
            )
        });
        assert!(!turn.research_tool.as_ref().unwrap().can_continue);
        assert_eq!(turn.source_urls.len(), 2);
        for dimension in ["sensitivity", "specificity"] {
            assert!(
                turn.answer.contains(&format!("{dimension} · [1] [2]")),
                "{}",
                turn.answer
            );
        }
    };
    QUERIES.scope(RefCell::new(Vec::new()), SEARCH_PAGE_FIXTURE.scope(|source,args| {
        assert_eq!(args["publication_years"],json!({"from":2023,"to":2024}));
        let query = args["query"].as_str().unwrap();
        QUERIES.with(|log| log.borrow_mut().push(format!("{source} {query}")));
        let (id, url) = match source {
            "crossref" => ("10.1234/facet","https://doi.org/10.1234/facet"),
            "openalex" => ("W123456789","https://openalex.org/W123456789"),
            _ => panic!("outside requested scope: {source}"),
        };
        json!({"records":[{"id":id,"title":source,"url":url,"detail":null}],"total":1,"has_more":false})
    }, scenario)).await;
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

fn facet_page(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    let query = args["query"].as_str().unwrap();
    QUERIES.with(|log| log.borrow_mut().push(query.to_owned()));
    let ids: &[&str] = match query {
        "liver cancer accuracy" => &["shared"],
        "liver cancer external validation" => &["shared", "cohort"],
        "liver cancer computational cost" => &[],
        _ => &["broad"],
    };
    let records: Vec<_> = ids
        .iter()
        .map(|id| {
            let doi = format!("10.1234/{id}");
            json!({"id":doi,"title":id,"url":format!("https://doi.org/{doi}"),"detail":null})
        })
        .collect();
    json!({"records":records,"total":records.len(),"has_more":false})
}

#[tokio::test]
async fn interrupted_facet_retrieval_resumes_with_the_next_question() {
    let review = configured(1).await;
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;
    let scenario = async {
        let provider = review.provider.try_clone().unwrap();
        let (arrived, waiting) = tokio::sync::oneshot::channel();
        let host = thread::spawn(move || {
            mock_exchange(&provider, "200 OK", |_, _| reply(ROUTE, "stop").to_string());
            arrived.send(provider.accept().unwrap().0).unwrap();
        });
        let held = tokio::select! {
            turn = review.send("只查 Crossref 的 liver cancer 综述，比较 accuracy 和 external validation。",FIRST,None) => panic!("unexpected completed turn: {turn:?}"),
            held = waiting => held.unwrap(),
        };
        drop(held);
        host.join().unwrap();
        let model = comparison_model_with_route(&review, ROUTE);
        let turn = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        model.join().unwrap();
        QUERIES.with(|log| {
            assert_eq!(
                log.borrow().as_slice(),
                ["liver cancer accuracy", "liver cancer external validation"]
            )
        });
        assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
        assert_eq!(turn.source_urls.len(), 2);
        assert!(
            turn.answer.contains("external validation · [1] [2]"),
            "{}",
            turn.answer
        );
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(facet_page, scenario),
        )
        .await;
}

#[tokio::test]
async fn a_review_searches_each_requested_dimension_with_one_shared_budget_and_numbering() {
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;
    let review = configured(2).await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_search_pages: Some(2),
                max_context_sources: Some(1),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let scenario = async {
        let model = comparison_model_with_route(&review, ROUTE);
        let first = review.send("只从 Crossref 检索 liver cancer 文献，综述并比较 accuracy、external validation、computational cost。", FIRST, None).await.unwrap();
        let requests = model.join().unwrap();
        QUERIES.with(|log| {
            assert_eq!(
                log.borrow().as_slice(),
                ["liver cancer accuracy", "liver cancer external validation"]
            )
        });
        let rows = &requests.last().unwrap()["context"]["subquestions"];
        assert_eq!(rows[0]["visible_source_ids"], json!([1]));
        assert_eq!(rows[1]["visible_source_ids"], json!([1]));
        assert_eq!(rows[2]["status"], "pending");
        assert_eq!(rows[2]["remaining_reason"], "已达到本次检索页数上限");
        assert_eq!(
            first.agent_run.unwrap().stop_reason,
            StopReason::SearchPageLimit
        );
        assert!(
            first.answer.contains("computational cost · 尚未检索"),
            "{}",
            first.answer
        );
        assert!(first.research_tool.as_ref().unwrap().can_continue);

        let model = comparison_model_with_route(&review, ROUTE);
        let final_turn = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        let requests = model.join().unwrap();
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
        assert_eq!(final_turn.agent_run.unwrap().tool_calls, 1);
        assert_eq!(final_turn.source_urls.len(), 2);
        assert!(
            final_turn.answer.contains("external validation · [1] [2]"),
            "{}",
            final_turn.answer
        );
        assert!(final_turn
            .answer
            .contains("computational cost · 未检出匹配文献"));
        assert_eq!(
            requests.last().unwrap()["context"]["subquestions"][2]["status"],
            "no_results"
        );
        assert!(!final_turn.research_tool.as_ref().unwrap().can_continue);
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(facet_page, scenario),
        )
        .await;
}
