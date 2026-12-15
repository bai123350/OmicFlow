use super::*;

const ROUTED_SURVEY: &str =
    r#"{"action":"research","survey":true,"tool":{"name":"pubmed_search","query":"肝癌"}}"#;

async fn survey_review() -> Review {
    let review = Review::configured().await;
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
    review
}

fn assert_keyword_searches(turn: &ChatTurn, secondary: &str, label: &str, secondary_id: usize) {
    let steps: Vec<_> = turn
        .execution_trace
        .as_ref()
        .unwrap()
        .steps
        .iter()
        .map(|step| step.label.as_str())
        .collect();
    let primary = steps
        .iter()
        .position(|&label| label == "PubMed MCP · 查题录")
        .unwrap();
    let expected = format!("{label} · 补充检索");
    let comparison = steps.iter().position(|&label| label == expected);
    assert!(comparison.is_some_and(|index| index > primary), "{steps:?}");
    assert_eq!(turn.agent_run.unwrap().tool_calls, 2);
    assert_eq!(providers(turn, 1), ["pubmed"]);
    assert_eq!(providers(turn, secondary_id), [secondary]);
    assert!(turn.answer.contains("[1] Article 101"));
    assert!(turn
        .answer
        .contains(&format!("[{secondary_id}] Supplementary paper")));
}

#[tokio::test]
async fn a_routed_survey_with_no_model_secondary_searches_crossref_for_the_same_topic() {
    let review = survey_review().await;
    let pubmed = review.page_for_query(0, 5, 10, "liver cancer");
    let model = comparison_model_with_route(&review, ROUTED_SURVEY);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "crossref");
                assert_eq!(args, &json!({"query":"liver cancer","papers_only":true}));
                json!({"records":[{"id":"10.1234/extra","title":"Supplementary paper","url":"https://doi.org/10.1234/extra"}],"total":1,"has_more":false})
            },
            review.send("肝癌领域有哪些研究方向和争议？", FIRST, None),
        )
        .await
        .unwrap();
    assert_keyword_searches(&turn, "crossref", "Crossref", 6);
    assert_eq!(
        json!(turn.research_tool.as_ref().unwrap())["database_searches"],
        json!([
            {"database":"pubmed","label":"PubMed","kind":"topic","status":"succeeded","pages_read":1,"returned":5,"added":5,
             "batches":[{"page":1,"query":"liver cancer","status":"succeeded","returned":5}]},
            {"database":"crossref","label":"Crossref","kind":"topic","status":"succeeded","pages_read":1,"returned":1,"added":1,
             "batches":[{"page":1,"query":"liver cancer","status":"succeeded","returned":1}]}
        ])
    );
    pubmed.join().unwrap();
    let requests = model.join().unwrap();
    assert!(requests[0]["context"].get("research_extensions").is_some());
}

#[tokio::test]
async fn a_local_medical_survey_uses_openalex_keyword_search_when_crossref_is_disabled() {
    let review = survey_review().await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "crossref", false)
        .await
        .unwrap();
    let pubmed = review.page_for_query(0, 5, 1, "melanoma");
    let model = comparison_model_with_route(&review, ROUTED_SURVEY);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "openalex");
                assert_eq!(args["query"], "melanoma");
                json!({"records":[{"id":"W33","title":"Supplementary paper","url":"https://openalex.org/W33"}],"total":1,"has_more":false})
            },
            review.send("继续调研黑色素瘤的文献", FIRST, None),
        )
        .await
        .unwrap();
    assert_keyword_searches(&turn, "openalex", "OpenAlex", 2);
    pubmed.join().unwrap();
    let requests = model.join().unwrap();
    assert!(requests
        .iter()
        .all(|input| input["context"].get("research_extensions").is_none()));
}

#[tokio::test]
async fn an_explicit_pubmed_only_survey_preserves_the_users_scope() {
    let review = survey_review().await;
    let pubmed = review.page_for_query(0, 5, 1, "liver cancer");
    let model = comparison_model_with_route(&review, ROUTED_SURVEY);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected keyword search on {source}"),
            review.send("只查 PubMed，调研肝癌领域的研究方向和争议。", FIRST, None),
        )
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert_eq!(providers(&turn, 1), ["pubmed"]);
    assert_eq!(turn.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/101/"]);
    pubmed.join().unwrap();
    model.join().unwrap();
}

#[tokio::test]
async fn seven_requested_papers_use_two_indexes_and_keep_the_shared_doi_number() {
    let review = configured(2).await;
    let primary = pubmed(&review, 0, 5, 5, 15);
    let model = comparison_model_with_route(&review, SELECT);
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let turn = review
                    .send("请调研 7 篇肝癌相关文献", FIRST, None)
                    .await
                    .unwrap();
                CROSSREF_CALLS.with(|calls| assert_eq!(*calls.borrow(), 1));
                assert_eq!(turn.agent_run.unwrap().tool_calls, 2);
                assert_eq!(providers(&turn, 1), ["crossref", "pubmed"]);
                assert_eq!(providers(&turn, 5), ["pubmed"]);
                assert_eq!(providers(&turn, 6), ["crossref"]);
                assert_eq!(providers(&turn, 7), ["crossref"]);
                assert_eq!(
                    turn.research_tool.as_ref().unwrap().source_providers.len(),
                    7
                );
                assert!(turn.answer.contains("[6] Only in Crossref A"));
                assert!(turn.answer.contains("[7] Only in Crossref B"));
            }),
        )
        .await;
    primary.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.last().unwrap()["context"]["source_count"], 7);
    assert_no_calls(&review.connector);
}
