use super::*;
use crate::research::sources::CITATION_FIXTURE_ENDPOINT;
use kagent_core::agent::research_loop::{RelationDirection, SourceRelation};

fn shared_paper_in_both_indexes(source: &str, args: &Value) -> Value {
    let query = args["query"].as_str().unwrap();
    QUERIES.with(|log| log.borrow_mut().push(format!("{source} {query}")));
    let shared_id = if source == "crossref" {
        "10.1234/shared"
    } else {
        "W101"
    };
    let mut rows =
        vec![json!({"id":shared_id,"title":"Shared paper","url":"https://doi.org/10.1234/shared"})];
    if source == "openalex" {
        rows.push(json!({"id":"W208","title":"Distinct paper beyond the cap","url":"https://openalex.org/W208"}));
    }
    json!({"records":rows,"has_more":false,"total":rows.len()})
}

#[tokio::test]
async fn both_named_indexes_check_a_single_paper_within_the_available_facet_page_budget() {
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;
    const QUESTION: &str = "只从 Crossref 和 OpenAlex 检索 liver cancer 的论文，总共只要1篇。综述并比较 accuracy 和 specificity。";
    for budget in [2, 1] {
        let review = configured(budget).await;
        let scenario = async {
            let model = comparison_model_with_route(&review, ROUTE);
            let first = review.send(QUESTION, FIRST, None).await.unwrap();
            assert_eq!(
                first.agent_run.unwrap().tool_calls,
                budget,
                "{}",
                first.answer
            );
            model.join().unwrap();
            let verified = if budget == 1 {
                assert_eq!(providers(&first, 1), ["crossref"]);
                assert!(first.research_tool.as_ref().unwrap().can_continue);
                let model = comparison_model_with_route(&review, ROUTE);
                let resumed = review
                    .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
                    .await
                    .unwrap();
                assert_eq!(
                    resumed.agent_run.unwrap().tool_calls,
                    1,
                    "{}",
                    resumed.answer
                );
                model.join().unwrap();
                resumed
            } else {
                first
            };
            assert_eq!(
                verified
                    .research_tool
                    .as_ref()
                    .unwrap()
                    .source_providers
                    .len(),
                1,
                "{}",
                verified.answer
            );
            assert_eq!(providers(&verified, 1), ["crossref", "openalex"]);
            QUERIES.with(|log| {
                assert_eq!(
                    *log.borrow(),
                    [
                        "crossref liver cancer accuracy",
                        "openalex liver cancer specificity"
                    ]
                )
            });
            assert_no_calls(&review.connector);
        };
        QUERIES
            .scope(
                RefCell::new(Vec::new()),
                SEARCH_PAGE_FIXTURE.scope(shared_paper_in_both_indexes, scenario),
            )
            .await;
    }
}

fn second_pubmed_facet(listener: &TcpListener) {
    for (method, result) in [
        (
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
        ),
        ("notifications/initialized", Value::Null),
        (
            "tools/list",
            json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
        ),
        (
            "tools/call",
            json!({"structuredContent":{"total_count":1,"pmids":["102"]}}),
        ),
        (
            "tools/call",
            json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"102"},"title":"Specificity paper"}]}}),
        ),
    ] {
        mock_exchange(listener, "200 OK", |_, p| {
            assert_eq!(p["method"], method);
            if result["structuredContent"].get("pmids").is_some() {
                assert_eq!(
                    p["params"],
                    json!({"name":"search_articles","arguments":{"query":"liver cancer specificity","max_results":1}})
                );
            } else if result["structuredContent"].get("articles").is_some() {
                assert_eq!(
                    p["params"],
                    json!({"name":"get_article_metadata","arguments":{"pmids":["102"]}})
                );
            }
            json!({"jsonrpc":"2.0","id":p["id"],"result":result}).to_string()
        });
    }
}

#[tokio::test]
async fn required_abstracts_use_the_observed_facet_pmids_without_repeating_search_pages() {
    let review = configured(2).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"liver cancer"}}"#,
        r#"{"answer":"两篇已核验摘要见 [1] 和 [2]。"}"#,
    ]);
    let connector = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pubmed_pages(
            connector.try_clone().unwrap(),
            vec![(0, 1, false)],
            None,
            1,
            "liver cancer accuracy",
            |_| Some("Accuracy abstract from the search page.".into()),
        );
        second_pubmed_facet(&connector);
        serve_pages(
            connector,
            vec![],
            Some((
                &["102"],
                json!({"structuredContent":{"articles":[{"identifiers":{"pmid":"102"},"abstract":"Supplemental specificity abstract."}]}}),
            )),
            1,
        );
    });
    let question = "只从 PubMed 查两篇 liver cancer 相关论文。比较 accuracy 和 specificity。请先读至少两篇摘要，再总结主要发现。";
    let turn = review.send(question, FIRST, None).await.unwrap();
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.tool_calls, run.max_search_pages),
        (3, Some(2)),
        "{}",
        turn.answer
    );
    let requests = model.join().unwrap();
    mcp.join().unwrap();
    let ctx = &requests.last().unwrap()["context"];
    let rows = ctx["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (id, text) in [
        (1, "Accuracy abstract from the search page."),
        (2, "Supplemental specificity abstract."),
    ] {
        let row = rows.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(row["level"], "摘要");
        assert_eq!(row["text"], text);
    }
    assert_eq!(ctx["subquestions"][0]["visible_source_ids"], json!([1]));
    assert_eq!(ctx["subquestions"][1]["visible_source_ids"], json!([2]));
    assert_no_calls(&review.connector);
}

fn openalex_graph_for_second_facet() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/works", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for request in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            let mut fields = headers.split_whitespace();
            assert_eq!(fields.next(), Some("GET"));
            let url = reqwest::Url::parse(&format!("http://localhost{}", fields.next().unwrap()))
                .unwrap();
            let body = if request == 0 {
                assert_eq!(url.path(), "/works/W102");
                json!({
                    "id": "https://openalex.org/W102",
                    "ids": {"openalex": "https://openalex.org/W102"},
                    "publication_year": 2024
                })
            } else {
                assert_eq!(url.path(), "/works");
                assert!(url
                    .query_pairs()
                    .any(|(key, value)| key == "filter" && value == "cited_by:W102"));
                json!({"results": [{
                    "id": "https://openalex.org/W108",
                    "title": "Linked reference",
                    "publication_year": 2023
                }]})
            };
            let body = body.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).unwrap();
        }
    });
    (endpoint, server)
}

fn openalex_facet(source: &str, args: &Value) -> Value {
    assert_eq!(source, "openalex");
    let query = args["query"].as_str().unwrap();
    let id = match query {
        "liver cancer accuracy" => "W101",
        "liver cancer specificity" => "W102",
        _ => panic!("unexpected facet: {query}"),
    };
    QUERIES.with(|log| {
        assert!(!log.borrow().iter().any(|seen| seen == query));
        log.borrow_mut().push(query.into());
    });
    json!({"records":[{"id":id,"title":query,"url":format!("https://openalex.org/{id}")}],"total":1,"has_more":false})
}

const TRACE_QUESTION: &str = "只用 OpenAlex 检索 liver cancer 文献。比较 accuracy 和 specificity。请追踪取得论文的参考文献。";

fn tracing_model(review: &Review) -> thread::JoinHandle<Vec<Value>> {
    let listener = review.provider.try_clone().unwrap();
    thread::spawn(move || {
        let mut requests = Vec::new();
        loop {
            let mut done = false;
            mock_exchange(&listener, "200 OK", |_, packet| {
                let input: Value =
                    serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap())
                        .unwrap();
                let ctx = &input["context"];
                let answer = if ctx.get("available_citation_sources").is_some()
                    && ctx["available_citation_sources"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|row| row["id"] == 2)
                {
                    json!({"action":"follow_citations","source_id":2,"direction":"references"})
                } else if ctx.get("pages_read").is_some() {
                    json!({"action":"finish"})
                } else if ctx.get("observations").is_some() {
                    done = true;
                    json!({"answer":"两题取得的来源见 [1] 和 [2]。"})
                } else {
                    json!({"action":"research","tool":{"name":"source_search","source":"openalex","query":"liver cancer"}})
                };
                requests.push(input);
                reply(&answer.to_string(), "stop").to_string()
            });
            if done {
                return requests;
            }
            assert!(requests.len() < 8);
        }
    })
}

#[tokio::test]
async fn listing_references_does_not_schedule_a_citation_search() {
    let review = configured(2).await;
    let route = r#"{"action":"research","tool":{"name":"source_search","source":"openalex","query":"liver cancer"}}"#;
    let model = review.model(vec![route]);
    let question = "只用 OpenAlex 检索 liver cancer 文献。比较 accuracy 和 specificity。只列题录，给出参考文献列表。";
    let search = review.send(question, FIRST, None);
    let turn = QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(openalex_facet, search),
        )
        .await
        .unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 2);
    assert!(!turn.research_tool.unwrap().can_continue, "{}", turn.answer);
    model.join().unwrap();
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn exhausted_facet_page_budget_resumes_only_the_explicit_reference_search() {
    let review = configured(2).await;
    let (endpoint, graph) = openalex_graph_for_second_facet();
    let scenario = async {
        let model = tracing_model(&review);
        let first = review.send(TRACE_QUESTION, FIRST, None).await.unwrap();
        let run = first.agent_run.unwrap();
        assert_eq!(
            (run.tool_calls, run.stop_reason),
            (2, StopReason::SearchPageLimit)
        );
        assert!(
            first.research_tool.as_ref().unwrap().can_continue,
            "{}",
            first.answer
        );
        assert!(first
            .research_tool
            .as_ref()
            .unwrap()
            .source_relations
            .is_empty());
        model.join().unwrap();
        ChatStore::new(review.directory.path().into())
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_search_pages: Some(1),
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();
        let model = tracing_model(&review);
        let continued = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        assert_eq!(
            continued.agent_run.unwrap().tool_calls,
            1,
            "{}",
            continued.answer
        );
        assert_eq!(
            continued.research_tool.unwrap().source_relations,
            [SourceRelation {
                seed: 2,
                related: 3,
                direction: RelationDirection::References
            }]
        );
        assert_eq!(
            model.join().unwrap().last().unwrap()["context"]["source_count"],
            3
        );
        QUERIES.with(|log| assert_eq!(log.borrow().len(), 2));
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            CITATION_FIXTURE_ENDPOINT.scope(
                endpoint,
                SEARCH_PAGE_FIXTURE.scope(openalex_facet, scenario),
            ),
        )
        .await;
    graph.join().unwrap();
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn explicit_reference_tracing_shares_the_page_budget_and_keeps_the_facet_seed_id() {
    let review = configured(3).await;
    let model = tracing_model(&review);
    let (endpoint, graph) = openalex_graph_for_second_facet();
    let search = review.send(TRACE_QUESTION, FIRST, None);
    let (turn, snapshots) = database_events(
        QUERIES.scope(
            RefCell::new(Vec::new()),
            CITATION_FIXTURE_ENDPOINT
                .scope(endpoint, SEARCH_PAGE_FIXTURE.scope(openalex_facet, search)),
        ),
    )
    .await;
    let turn = turn.unwrap();
    let active: Vec<_> = snapshots
        .iter()
        .filter_map(|snapshot| {
            let active = &snapshot["active_search"];
            Some((active["database"].as_str()?, active["kind"].as_str()?))
        })
        .collect();
    assert_eq!(
        active,
        [
            ("openalex", "topic"),
            ("openalex", "topic"),
            ("openalex", "citations")
        ]
    );
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.tool_calls, run.max_search_pages),
        (3, Some(3)),
        "{}",
        turn.answer
    );
    let activity = turn.research_tool.unwrap();
    assert_eq!(
        snapshots.last().unwrap()["database_searches"],
        json!(activity.database_searches)
    );
    for (kind, pages) in [("topic", 2), ("citations", 1)] {
        let receipt = activity
            .database_searches
            .iter()
            .find(|row| row.database == "openalex" && json!(row.kind) == kind)
            .unwrap();
        assert_eq!(receipt.pages_read, pages);
    }
    assert_eq!(
        activity.source_relations,
        [SourceRelation {
            seed: 2,
            related: 3,
            direction: RelationDirection::References
        }]
    );
    let requests = model.join().unwrap();
    let context = &requests.last().unwrap()["context"];
    assert_eq!(context["source_count"], 3);
    assert_eq!(context["subquestions"][0]["visible_source_ids"], json!([1]));
    assert_eq!(context["subquestions"][1]["visible_source_ids"], json!([2]));
    assert_eq!(
        context["subquestions"][0]["visible_citation_source_ids"],
        json!([])
    );
    assert_eq!(
        context["subquestions"][1]["visible_citation_source_ids"],
        json!([3])
    );
    graph.join().unwrap();
    assert_no_calls(&review.connector);
}
