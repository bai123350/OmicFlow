use super::*;

const QUESTION: &str = "请从 PubMed 和 OpenAlex 查 7 篇肝癌相关论文";

#[tokio::test]
async fn a_named_openalex_pair_searches_both_indexes_when_the_model_selects_only_pubmed() {
    assert_named_pair_requests(SELECT).await;
}

#[tokio::test]
async fn an_unrequested_primary_cannot_replace_either_named_index() {
    assert_named_pair_requests(
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"肝癌"},"secondary_index":"arxiv"}"#,
    ).await;
}

async fn assert_named_pair_requests(route: &'static str) {
    let review = configured(2).await;
    let primary = pubmed(&review, 0, 5, 5, 5);
    let model = comparison_model_with_route(&review, route);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "openalex");
                assert_eq!(args["query"], "liver cancer");
                assert!(args.get("page_index").is_none());
                let records: Vec<_> = [33, 34]
                    .into_iter()
                    .map(|id| {
                        json!({"id":format!("W{id}"), "title":format!("OpenAlex paper {id}"),
                       "url":format!("https://openalex.org/W{id}")})
                    })
                    .collect();
                json!({"records":records,"has_more":false,"total":2})
            },
            review.send(QUESTION, FIRST, None),
        )
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 2);
    assert_eq!(turn.agent_run.unwrap().max_search_pages, Some(2));
    assert_eq!(providers(&turn, 5), ["pubmed"]);
    assert_eq!(providers(&turn, 6), ["openalex"]);
    assert_eq!(providers(&turn, 7), ["openalex"]);
    assert!(turn
        .source_urls
        .iter()
        .any(|url| url == "https://openalex.org/W34"));
    assert!(turn.answer.contains("[7] OpenAlex paper 34"));
    primary.join().unwrap();
    assert_eq!(
        model.join().unwrap().last().unwrap()["context"]["source_count"],
        7
    );
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_disabled_named_index_is_reported_and_the_other_database_supplies_its_papers() {
    // The router proposes an enabled substitute outside the user's pair.
    assert_disabled_named_index_skipped(
        QUESTION,
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌"},"secondary_index":"crossref"}"#,
    ).await;
}

#[tokio::test]
async fn resuming_a_request_ending_with_an_exclusive_pair_keeps_openalex_citations_out() {
    let review = configured(1).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let primary = pubmed(&review, 0, 5, 5, 15);
                let model = comparison_model(&review);
                let first = review
                    .send(
                        "请调研 9 篇 liver cancer 相关论文，只用 PubMed 和 Crossref",
                        FIRST,
                        None,
                    )
                    .await
                    .unwrap();
                assert!(first.research_tool.unwrap().can_continue);
                assert_eq!(first.agent_run.unwrap().tool_calls, 1);
                primary.join().unwrap();
                model.join().unwrap();

                ChatStore::new(review.directory.path().into())
                    .write_research_setting(
                        "agent",
                        AgentSettings {
                            max_search_pages: Some(2),
                            ..AgentSettings::default()
                        },
                    )
                    .await
                    .unwrap();
                let primary = pubmed(&review, 5, 2, 2, 15);
                let model = comparison_model(&review);
                let resumed = review.send("继续", NEXT_TURN, None).await.unwrap();
                assert_eq!(resumed.agent_run.unwrap().tool_calls, 2);
                primary.join().unwrap();
                let requests = model.join().unwrap();
                let context = requests
                    .iter()
                    .map(|input| &input["context"])
                    .find(|ctx| ctx["source_count"] == 7 && ctx["can_read_next"] == true)
                    .expect("resumed review after the deferred Crossref page");
                assert_eq!(context["available_citation_sources"], json!([]));
                assert_eq!(requests.last().unwrap()["context"]["source_count"], 9);
                CROSSREF_CALLS.with(|calls| assert_eq!(*calls.borrow(), 1));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_disabled_named_primary_yields_to_the_other_requested_database() {
    assert_disabled_named_index_skipped(
        "请从 OpenAlex 和 PubMed 查 7 篇肝癌相关论文",
        r#"{"action":"research","tool":{"name":"source_search","source":"openalex","query":"肝癌"}}"#,
    ).await;
}

async fn assert_disabled_named_index_skipped(question: &str, route: &'static str) {
    let review = configured(2).await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "openalex", false)
        .await
        .unwrap();
    let primary = pubmed(&review, 0, 5, 5, 5);
    let model = comparison_model_with_route(&review, route);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected search in {source}"),
            review.send(question, FIRST, None),
        )
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(
        turn.answer.contains("OpenAlex") && turn.answer.contains("关闭"),
        "{}",
        turn.answer
    );
    assert!(turn.answer.contains("[5] PubMed article 105"));
    assert_eq!(providers(&turn, 5), ["pubmed"]);
    primary.join().unwrap();
    assert_eq!(
        model.join().unwrap().last().unwrap()["context"]["source_count"],
        5
    );
    assert_no_calls(&review.connector);
}
