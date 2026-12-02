use super::*;
mod abstracts;
mod exhaustion;
use crate::research::sources::SEARCH_PAGE_FIXTURE;
use std::cell::RefCell;

const TWO: &str = "请从 PubMed 和 Crossref 检索 liver cancer 相关文献，总共只要2篇。";
const ROUTE: &str = r#"{"action":"research","tool":{"name":"pubmed_search","query":"liver cancer"},"secondary_index":"crossref"}"#;
const SHARED: &str = "10.1234/shared";
tokio::task_local! {
    static CROSSREF_CALLS: RefCell<usize>;
}

fn crossref(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(args, &json!({"query":"liver cancer","papers_only":true}));
    CROSSREF_CALLS.with(|calls| *calls.borrow_mut() += 1);
    let records: Vec<_> = [(SHARED, "Crossref title for the shared work"), ("10.1234/extra-a", "Only in Crossref A"), ("10.1234/extra-b", "Only in Crossref B")]
        .into_iter().map(|(doi,title)| json!({"id":doi,"title":title,"url":format!("https://doi.org/{doi}"),"detail":null})).collect();
    json!({"records":records, "has_more":false, "total":3})
}

// Verify the actual search and metadata requests, including the absolute cursor
// of the primary index when the conversation is reopened.
fn pubmed(
    review: &Review,
    offset: usize,
    requested: usize,
    returned: usize,
    total: usize,
) -> thread::JoinHandle<()> {
    let listener = review.connector.try_clone().unwrap();
    thread::spawn(move || {
        let rpc = |method: &str, result: Value| {
            mock_exchange(&listener, "200 OK", |_, packet| {
                assert_eq!(packet["method"], method);
                json!({"jsonrpc":"2.0","id":packet["id"],"result":result}).to_string()
            })
            .1
        };
        rpc(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
        );
        rpc("notifications/initialized", Value::Null);
        rpc(
            "tools/list",
            json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
        );
        let ids: Vec<_> = (101 + offset..101 + offset + returned)
            .map(|n| n.to_string())
            .collect();
        let mut args = json!({"query":"liver cancer","max_results":requested});
        if offset > 0 {
            args["retstart"] = offset.into();
        }
        let search = rpc(
            "tools/call",
            json!({"structuredContent":{"total_count":total,"pmids":ids}}),
        );
        assert_eq!(
            search["params"],
            json!({"name":"search_articles","arguments":args})
        );
        if !ids.is_empty() {
            let rows: Vec<_> = ids
                .iter()
                .map(|id| {
                    let mut record =
                        json!({"identifiers":{"pmid":id},"title":format!("PubMed article {id}")});
                    if id == "101" {
                        record["identifiers"]["doi"] = SHARED.into();
                    }
                    record
                })
                .collect();
            let metadata = rpc("tools/call", json!({"structuredContent":{"articles":rows}}));
            assert_eq!(
                metadata["params"],
                json!({"name":"get_article_metadata","arguments":{"pmids":ids}})
            );
        }
    })
}

// Routing requests both indices. Any discretionary paging decision asks to
// finish, so a second index can only have been called by the comparison flow.
fn comparison_model(review: &Review) -> thread::JoinHandle<Vec<Value>> {
    comparison_model_with_route(review, ROUTE)
}

fn comparison_model_with_route(
    review: &Review,
    route: &'static str,
) -> thread::JoinHandle<Vec<Value>> {
    let listener = review.provider.try_clone().unwrap();
    thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..10 {
            let mut synthesis = false;
            mock_exchange(&listener, "200 OK", |_, packet| {
                let input: Value =
                    serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap())
                        .unwrap();
                let ctx = &input["context"];
                let decision = if ctx.get("pages_read").is_some() {
                    json!({"action":"finish"})
                } else if let Some(rows) = ctx["observations"].as_array() {
                    synthesis = true;
                    let id = rows.last().expect("known source supplied to synthesis")["id"]
                        .as_u64()
                        .unwrap();
                    json!({"answer":format!("本次对照取得的书目见 [{id}]。")})
                } else {
                    serde_json::from_str(route).unwrap()
                };
                requests.push(input);
                reply(&decision.to_string(), "stop").to_string()
            });
            if synthesis {
                return requests;
            }
        }
        panic!("model never received the comparison evidence");
    })
}

async fn configured(pages: u32) -> Review {
    let review = Review::configured().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_search_pages: Some(pages),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    review
}

fn providers(turn: &ChatTurn, id: usize) -> Vec<&str> {
    let sources = &turn.research_tool.as_ref().unwrap().source_providers;
    let mut result: Vec<_> = sources
        .iter()
        .find(|source| source.id == id)
        .unwrap()
        .providers
        .iter()
        .map(String::as_str)
        .collect();
    result.sort_unstable();
    result
}

#[tokio::test]
async fn secondary_pubmed_uses_english_terms_for_the_same_public_topic() {
    let review = configured(2).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"黑色素瘤"},"secondary_index":"pubmed"}"#,
        r#"{"query":"melanoma"}"#,
        r#"{"answer":"补充检索得到两篇题录 [1] [2]。"}"#,
    ]);
    let listener = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pages_for_query(listener, vec![(0, 2, false)], None, 2, "melanoma");
    });
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "crossref");
                assert_eq!(args["query"], "黑色素瘤");
                json!({"records":[],"total":0,"has_more":false})
            },
            review.send(
                "用 Crossref 和 PubMed 调研黑色素瘤，总共只要2篇。",
                FIRST,
                None,
            ),
        )
        .await
        .unwrap();
    let requests = model.join().unwrap();
    mcp.join().unwrap();
    assert_eq!(requests[1]["question"], "黑色素瘤");
    assert_eq!(requests[2]["context"]["source_count"], 2);
    assert_eq!(turn.source_urls.len(), 2);
    assert!(turn.answer.contains("补充检索得到两篇题录 [1] [2]"));
    assert_eq!(providers(&turn, 1), ["pubmed"]);
    assert_eq!(turn.agent_run.unwrap().tool_calls, 2);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_shared_crossref_record_keeps_the_verified_pubmed_navigation() {
    let review = configured(2).await;
    let model = comparison_model_with_route(
        &review,
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#,
    );
    let mcp = pubmed(&review, 0, 1, 1, 1);
    let turn = CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(
                crossref,
                review.send(
                    "请从 PubMed 和 Crossref 检索 liver cancer 相关文献，总共只要3篇。",
                    FIRST,
                    None,
                ),
            ),
        )
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.last().unwrap()["context"]["source_count"], 3);
    assert_eq!(providers(&turn, 1), ["crossref", "pubmed"]);
    let doi = "https://doi.org/10.1234/shared";
    let pmid = "https://pubmed.ncbi.nlm.nih.gov/101/";
    let shared = turn
        .answer
        .split_once("\n\n[1] Crossref title for the shared work")
        .unwrap()
        .1
        .split_once("\n\n[2] ")
        .unwrap()
        .0;
    assert!(shared.lines().any(|line| line == format!("DOI：{doi}")));
    assert!(shared
        .lines()
        .any(|line| line == format!("PMID 101 · {pmid}")));
    for url in [doi, pmid] {
        assert_eq!(
            turn.source_urls
                .iter()
                .filter(|known| *known == url)
                .count(),
            1
        );
    }
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn two_keyword_indices_merge_a_shared_doi_and_resume_only_the_primary_after_reopen() {
    let review = configured(3).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let search = pubmed(&review, 0, 5, 5, 15);
                let model = comparison_model(&review);
                let turn = review
                    .send(
                        "请从 PubMed 和 Crossref 查7篇 liver cancer 相关论文",
                        FIRST,
                        None,
                    )
                    .await
                    .unwrap();
                assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                search.join().unwrap();
                let requests = model.join().unwrap();
                let synthesis = &requests.last().unwrap()["context"];
                assert_eq!(synthesis["source_count"], 7);
                assert_eq!(
                    turn.research_tool.as_ref().unwrap().source_providers.len(),
                    7
                );
                assert_eq!(providers(&turn, 1), ["crossref", "pubmed"]);
                assert_eq!(providers(&turn, 2), ["pubmed"]);
                assert_eq!(providers(&turn, 6), ["crossref"]);
                let shared = &synthesis["observations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == 1)
                    .unwrap()["providers"];
                assert!(
                    shared.as_array().unwrap().contains(&json!("pubmed"))
                        && shared.as_array().unwrap().contains(&json!("crossref"))
                );
                assert_eq!(
                    turn.source_urls
                        .iter()
                        .filter(|url| url.contains(SHARED))
                        .count(),
                    1
                );
                assert!(turn.research_tool.as_ref().unwrap().can_continue);
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));

                ChatStore::new(review.directory.path().into())
                    .write_research_setting(
                        "agent",
                        AgentSettings {
                            max_context_sources: Some(1),
                            max_search_pages: Some(3),
                            ..AgentSettings::default()
                        },
                    )
                    .await
                    .unwrap();
                let next = pubmed(&review, 5, 5, 5, 15);
                let model = comparison_model(&review);
                let resumed = review.send("继续检索", NEXT_TURN, None).await.unwrap();
                assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
                next.join().unwrap();
                let requests = model.join().unwrap();
                let context = &requests.last().unwrap()["context"];
                assert_eq!(context["source_count"], 12);
                assert_eq!(context["observations"].as_array().unwrap().len(), 1);
                assert_eq!(context["observations"][0]["id"], 1);
                assert_eq!(
                    context["index_comparison"]["visible_source_ids"],
                    json!([1])
                );
                assert!(context["index_comparison"].get("source_ids").is_none());
                assert_eq!(context["index_comparison"]["total_matches"], 3);
                assert_eq!(context["index_comparison"]["has_more"], false);
                assert_eq!(providers(&resumed, 1), ["crossref", "pubmed"]);
                assert_eq!(providers(&resumed, 8), ["pubmed"]);
                CROSSREF_CALLS
                    .with(|n| assert_eq!(*n.borrow(), 1, "successful comparison was repeated"));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn review_and_synthesis_each_receive_only_their_own_visible_comparison_ids() {
    let review = configured(3).await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(1),
                max_search_pages: Some(3),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let primary = pubmed(&review, 0, 5, 5, 15);
                let model = comparison_model(&review);
                review
                    .send(
                        "请用 PubMed 和 Crossref 找几篇 liver cancer 的论文举例",
                        FIRST,
                        None,
                    )
                    .await
                    .unwrap();
                primary.join().unwrap();
                let requests = model.join().unwrap();
                let comparisons: Vec<_> = requests
                    .iter()
                    .map(|input| &input["context"])
                    .filter(|ctx| ctx["index_comparison"]["status"] == "searched")
                    .collect();
                assert!(comparisons
                    .iter()
                    .any(|ctx| ctx.get("pages_read").is_some()));
                for ctx in &comparisons {
                    let rows = ctx["observations"].as_array().unwrap();
                    assert_eq!(rows.len(), 1);
                    assert_eq!(
                        ctx["index_comparison"]["visible_source_ids"],
                        json!([rows[0]["id"]])
                    );
                    assert!(ctx["index_comparison"].get("source_ids").is_none());
                }
                assert_eq!(comparisons.first().unwrap()["observations"][0]["id"], 7);
                assert_eq!(comparisons.last().unwrap()["observations"][0]["id"], 1);
            }),
        )
        .await;
}

#[tokio::test]
async fn two_requested_papers_leave_one_new_slot_for_the_secondary_index() {
    let review = configured(2).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let search = pubmed(&review, 0, 1, 1, 15);
                let model = comparison_model(&review);
                let turn = review.send(TWO, FIRST, None).await.unwrap();
                assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                search.join().unwrap();
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    2
                );
                assert_eq!(providers(&turn, 1), ["crossref", "pubmed"]);
                assert_eq!(providers(&turn, 2), ["crossref"]);
                assert!(!turn.answer.contains("Only in Crossref B"));
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn an_empty_primary_page_still_allows_a_secondary_index_to_supply_the_answer() {
    let review = configured(2).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let search = pubmed(&review, 0, 1, 0, 0);
                let model = comparison_model(&review);
                let turn = review.send(TWO, FIRST, None).await.unwrap();
                assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                search.join().unwrap();
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    2
                );
                assert_eq!(providers(&turn, 1), ["crossref"]);
                assert_eq!(providers(&turn, 2), ["crossref"]);
                assert_eq!(
                    turn.agent_run.as_ref().unwrap().stop_reason,
                    StopReason::Completed
                );
                assert!(
                    turn.answer.contains("Only in Crossref A")
                        && !turn.answer.contains("Only in Crossref B")
                );
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
            }),
        )
        .await;
}

#[tokio::test]
async fn a_one_page_budget_explains_why_the_named_secondary_database_was_skipped() {
    let review = configured(1).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let search = pubmed(&review, 0, 5, 5, 15);
                let model = comparison_model(&review);
                let turn = review
                    .send(
                        "请从 PubMed 和 Crossref 调研 liver cancer 相关文献",
                        FIRST,
                        None,
                    )
                    .await
                    .unwrap();
                assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                search.join().unwrap();
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    5
                );
                assert_eq!(
                    turn.agent_run.as_ref().unwrap().stop_reason,
                    StopReason::SearchPageLimit
                );
                assert!(
                    turn.answer.contains("Crossref") && turn.answer.contains("页"),
                    "{}",
                    turn.answer
                );
                assert!(turn
                    .research_tool
                    .unwrap()
                    .source_providers
                    .iter()
                    .all(|source| source.providers == ["pubmed"]));
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 0));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn continue_runs_a_deferred_comparison_even_when_the_primary_returned_no_records() {
    let review = configured(1).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let empty_primary = pubmed(&review, 0, 2, 0, 0);
                let route = review.model(vec![ROUTE]);
                let partial = review.send(TWO, FIRST, None).await.unwrap();
                empty_primary.join().unwrap();
                route.join().unwrap();
                assert_eq!(
                    partial.agent_run.unwrap().stop_reason,
                    StopReason::SearchPageLimit
                );
                assert!(partial.source_urls.is_empty());
                assert!(partial
                    .research_tool
                    .as_ref()
                    .is_some_and(|tool| tool.can_continue));
                assert!(partial.answer.contains("Crossref"));
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 0));

                let model = comparison_model(&review);
                let resumed = review.send("继续检索", NEXT_TURN, None).await.unwrap();
                assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    2
                );
                assert_eq!(providers(&resumed, 1), ["crossref"]);
                assert_eq!(providers(&resumed, 2), ["crossref"]);
                CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_failed_secondary_lookup_never_claims_credit_for_a_primary_record() {
    let review = configured(2).await;
    SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "crossref");
                assert_eq!(args["papers_only"], true);
                json!({"invalid":"no bibliography returned"})
            },
            async {
                let primary = pubmed(&review, 0, 1, 1, 10);
                let model = comparison_model(&review);
                let partial = review.send(TWO, FIRST, None).await.unwrap();
                assert!(partial.answer.contains("本次对照"), "{}", partial.answer);
                primary.join().unwrap();
                let requests = model.join().unwrap();
                assert_eq!(requests.last().unwrap()["context"]["source_count"], 1);
                assert_eq!(providers(&partial, 1), ["pubmed"]);
                assert!(
                    partial.answer.contains("Crossref") && partial.answer.contains("未完成"),
                    "{}",
                    partial.answer
                );
                assert_no_calls(&review.connector);
            },
        )
        .await;
}

#[tokio::test]
async fn a_primary_outage_still_returns_evidence_from_the_independent_index() {
    let review = configured(2).await;
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, async {
                let listener = review.connector.try_clone().unwrap();
                let failed = thread::spawn(move || {
                    mock_exchange(&listener, "503 Service Unavailable", |_, request| {
                        assert_eq!(request["method"], "initialize");
                        String::new()
                    });
                });
                let model = comparison_model(&review);
                let turn = review.send(TWO, FIRST, None).await.unwrap();
                failed.join().unwrap();
                let requests = model.join().unwrap();
                let context = &requests.last().unwrap()["context"];
                assert_eq!(context["source_count"], 2);
                assert_eq!(context["index_comparison"]["status"], "searched");
                assert!(context["retrieval_note"].as_str().unwrap().contains("503"));
                assert_eq!(providers(&turn, 1), ["crossref"]);
                assert_eq!(providers(&turn, 2), ["crossref"]);
                assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
                assert!(turn.answer.contains("503"));
                CROSSREF_CALLS.with(|calls| assert_eq!(*calls.borrow(), 1));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}
