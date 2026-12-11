use super::*;

const QUESTION: &str = "请从 PubMed 和 OpenAlex 查 7 篇肝癌相关论文";

#[tokio::test]
async fn a_named_openalex_pair_searches_both_indexes_when_the_model_selects_only_pubmed() {
    let review = configured(2).await;
    let primary = pubmed(&review, 0, 5, 5, 5);
    let model = comparison_model_with_route(&review, SELECT);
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
    let review = configured(2).await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "openalex", false)
        .await
        .unwrap();
    let primary = pubmed(&review, 0, 5, 5, 5);
    // The router proposes an enabled substitute outside the user's pair.
    let model = comparison_model_with_route(
        &review,
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌"},"secondary_index":"crossref"}"#,
    );
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected search in {source}"),
            review.send(QUESTION, FIRST, None),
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
