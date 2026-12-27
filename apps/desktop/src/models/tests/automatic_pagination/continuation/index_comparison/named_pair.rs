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
async fn a_disabled_named_index_cannot_be_dropped_silently() {
    // The router proposes an enabled substitute outside the user's pair.
    assert_disabled_named_index_requires_confirmation(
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
async fn a_disabled_named_primary_requires_confirmation() {
    assert_disabled_named_index_requires_confirmation(
        "请从 OpenAlex 和 PubMed 查 7 篇肝癌相关论文",
        r#"{"action":"research","tool":{"name":"source_search","source":"openalex","query":"肝癌"}}"#,
    ).await;
}

async fn assert_disabled_named_index_requires_confirmation(question: &str, route: &'static str) {
    let review = configured(2).await;
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "openalex", false)
        .await
        .unwrap();
    assert_preflight(&review, question, route, &["OpenAlex", "关闭"]).await;
}

async fn assert_preflight(review: &Review, question: &str, route: &'static str, expected: &[&str]) {
    let model = review.model(vec![route]);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected search in {source}"),
            review.send(question, FIRST, None),
        )
        .await
        .unwrap();
    assert!(turn.source_urls.is_empty() && turn.research_tool.is_none());
    for text in expected {
        assert!(turn.answer.contains(text), "{}", turn.answer);
    }
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn three_named_indexes_show_capacity_and_page_deficit_before_any_search() {
    let review = configured(4).await;
    assert_preflight(
        &review,
        "只从 Crossref、OpenAlex 和 PubMed 检索肝癌论文。比较 accuracy 和 costs。只列题录。",
        SELECT,
        &[
            "3 库 × 2 题",
            "至少需 6 页",
            "还缺 2 页",
            "最多同时检索 2 个",
        ],
    )
    .await;
}

#[tokio::test]
async fn genitive_source_lists_are_checked_before_repeated_citation_mentions() {
    let review = configured(4).await;
    assert_preflight(
        &review,
        "请检索 PubMed、Crossref 和 OpenAlex 的肝癌论文，再用 OpenAlex 追踪引文。比较 accuracy 和 costs。只列题录。",
        SELECT,
        &["3 库 × 2 题", "还缺 2 页"],
    )
    .await;
}

#[tokio::test]
async fn explicit_cap_never_expands_to_cover_both_indexes() {
    let review = configured(6).await;
    assert_preflight(
        &review,
        "只从 PubMed 和 OpenAlex 检索肝癌论文，最多 3 页。比较 accuracy 和 costs。只列题录。",
        SELECT,
        &["2 库 × 2 题", "上限 3 页", "还缺 1 页"],
    )
    .await;
}
