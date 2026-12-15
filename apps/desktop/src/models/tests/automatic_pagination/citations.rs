use super::*;
use crate::research::sources::{CITATION_FIXTURE_ENDPOINT, SEARCH_PAGE_FIXTURE};
use kagent_core::agent::research_loop::{RelationDirection, SourceRelation};

const REFERENCES: &str = r#"{"action":"follow_citations","source_id":4,"direction":"references"}"#;
const KEEP_AND_FOLLOW: &str =
    r#"{"action":"follow_citations","source_id":4,"direction":"both","keep_sources":[4]}"#;

// Let the real OpenAlex adapter resolve source [4] and send its directional GETs.
// Both directions can arrive in either order.
fn citation_server(
    replies: Vec<(&'static str, &'static str, Value)>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/works", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let mut replies = replies;
        for index in 0..=replies.len() {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            let mut request = headers.split_whitespace();
            assert_eq!(request.next(), Some("GET"));
            let url = reqwest::Url::parse(&format!("http://localhost{}", request.next().unwrap()))
                .unwrap();
            let (status, body) = if index == 0 {
                assert_eq!(url.path(), "/works/pmid:104");
                (
                    "200 OK",
                    json!({"id":"https://openalex.org/W104","publication_year":2024,"ids":{"pmid":"https://pubmed.ncbi.nlm.nih.gov/104","openalex":"https://openalex.org/W104"}}),
                )
            } else {
                assert_eq!(url.path(), "/works");
                let filter = url.query_pairs().find(|(k, _)| k == "filter").unwrap().1;
                let pos = replies
                    .iter()
                    .position(|(name, _, _)| *name == filter)
                    .unwrap();
                let (_, status, body) = replies.remove(pos);
                (status, body)
            };
            let body = body.to_string();
            write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        assert!(replies.is_empty());
    });
    (endpoint, worker)
}

fn work(number: usize) -> Value {
    json!({"id":format!("https://openalex.org/W{number}"),"title":format!("Linked work {number}"),"publication_year":2024})
}

#[tokio::test]
async fn dated_references_keep_the_original_scope_and_exclude_unverified_years() {
    let mut too_early = work(209);
    too_early["publication_year"] = json!(2023);
    let mut undated = work(210);
    undated.as_object_mut().unwrap().remove("publication_year");
    let (endpoint, server) = citation_server(vec![(
        "cited_by:W104,from_publication_date:2024-01-01,to_publication_date:2025-12-31",
        "200 OK",
        json!({"results":[work(208), too_early, undated]}),
    )]);
    let (turn, contexts) = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            run_fixture(
                "请在 PubMed 调研 2024 年至 2025 年发表的 6 篇肝癌论文，包括有价值的参考文献",
                vec![SELECT, REFERENCES, r#"{"answer":"该时段的引文见 [6]。"}"#],
                None,
                2,
                6,
                |mcp| {
                    serve_pages_for_query(
                        mcp,
                        vec![(0, 5, false)],
                        None,
                        50,
                        "(liver cancer) AND 2024:2025[dp]",
                    );
                },
            ),
        )
        .await;
    server.join().unwrap();
    assert_eq!(
        contexts[2]["publication_years"],
        json!({"from":2024,"to":2025})
    );
    assert_eq!(turn.source_urls.len(), 6);
    assert!(turn.answer.contains("[6] Linked work 208"));
    assert!(!turn.answer.contains("Linked work 209"));
    assert!(!turn.answer.contains("Linked work 210"));
    assert_eq!(
        turn.research_tool.unwrap().source_relations,
        [SourceRelation {
            seed: 4,
            related: 6,
            direction: RelationDirection::References,
        }],
    );
}

#[tokio::test]
async fn verified_reference_edges_keep_numbering_and_the_original_pubmed_cursor() {
    let mut existing = work(105);
    existing["ids"] = json!({"pmid":"https://pubmed.ncbi.nlm.nih.gov/105"});
    let (endpoint, server) = citation_server(vec![(
        "cited_by:W104",
        "200 OK",
        json!({"results":[existing, work(208), work(209)]}),
    )]);
    let (turn, contexts) = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            run_fixture(
                "请在 PubMed 调研8篇肝癌论文，包括有价值的参考文献",
                vec![
                    SELECT,
                    REFERENCES,
                    r#"{"action":"read_next","count":1}"#,
                    r#"{"answer":"追查所得文献见 [7]，随后检索所得题录见 [8]。"}"#,
                ],
                None,
                3,
                8,
                |mcp| serve_pages(mcp, vec![(0, 5, false), (5, 1, false)], None, 50),
            ),
        )
        .await;
    server.join().unwrap();
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_eq!(contexts[2]["source_count"], 7);
    assert_eq!(contexts[2]["pages_read"], 1);
    // Linked entries [6] and [7] are visible here, but their seed [4] is not.
    for row in contexts[2]["observations"].as_array().unwrap() {
        assert!(row.get("source_relations").is_none());
        assert_eq!(row["providers"], json!(["openalex"]));
    }
    assert!(contexts[3]["observations"][0]
        .get("source_relations")
        .is_none());
    assert!(turn.answer.contains("[8] Article 106"));
    let activity = turn.research_tool.unwrap();
    let providers = &activity.source_providers;
    assert_eq!(
        providers.iter().map(|s| s.id).collect::<Vec<_>>(),
        (1..=8).collect::<Vec<_>>()
    );
    assert_eq!(providers[0].providers, ["pubmed"]);
    assert_eq!(providers[3].providers, ["pubmed", "openalex"]);
    assert_eq!(providers[4].providers, ["pubmed", "openalex"]);
    assert_eq!(providers[5].providers, ["openalex"]);
    assert_eq!(providers[6].providers, ["openalex"]);
    assert_eq!(providers[7].providers, ["pubmed"]);
    let edges = &activity.source_relations;
    for related in [5, 6, 7] {
        assert!(edges.contains(&SourceRelation {
            seed: 4,
            related,
            direction: RelationDirection::References
        }));
    }
    assert_eq!(edges.len(), 3);
}

#[tokio::test]
async fn a_failed_direction_keeps_the_other_directions_verified_sources() {
    let (endpoint, server) = citation_server(vec![
        (
            "cited_by:W104",
            "503 Service Unavailable",
            json!({"error":"temporarily unavailable"}),
        ),
        ("cites:W104", "200 OK", json!({"results":[work(230)]})),
    ]);
    let (turn, contexts) = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            run_fixture(
                "请在 PubMed 查6篇肝癌相关论文并核对参考文献和引用本文的研究",
                vec![
                    SELECT,
                    KEEP_AND_FOLLOW,
                    r#"{"answer":"引用该研究的题录见 [6]。"}"#,
                ],
                None,
                2,
                6,
                |mcp| serve_pages(mcp, vec![(0, 5, false)], None, 50),
            ),
        )
        .await;
    server.join().unwrap();
    assert!(turn.answer.contains("[6] Linked work 230"));
    let receipts = &turn.research_tool.as_ref().unwrap().database_searches;
    assert_eq!(receipts.len(), 2);
    let graph = &receipts[1];
    assert_eq!(graph.database, "openalex");
    assert_eq!(json!(graph.kind), "citations");
    assert_eq!(json!(graph.status), "failed");
    assert_eq!((graph.pages_read, graph.returned, graph.added), (1, 1, 1));
    assert!(graph.reason.as_deref().unwrap().contains("503"));
    let history = json!(graph);
    let batches = &history["batches"];
    assert!(batches[0]["query"]
        .as_str()
        .unwrap()
        .contains("来源 [4] · 参考文献"));
    assert!(batches[0]["reason"].as_str().unwrap().contains("503"));
    assert!(batches[1]["query"]
        .as_str()
        .unwrap()
        .contains("引用此文献的研究"));
    assert_eq!(batches[1]["returned"], 1);
    let visible = &contexts.last().unwrap()["observations"];
    assert_eq!(visible[0]["id"], 4);
    assert_eq!(visible[1]["id"], 6);
    assert_eq!(visible[0]["providers"], json!(["pubmed", "openalex"]));
    assert_eq!(visible[1]["providers"], json!(["openalex"]));
    assert_eq!(
        visible[1]["source_relations"],
        json!([{"seed":4,"related":6,"direction":"cited_by"}])
    );
    assert!(turn
        .research_tool
        .unwrap()
        .source_relations
        .contains(&SourceRelation {
            seed: 4,
            related: 6,
            direction: RelationDirection::CitedBy
        }));
    let trace = turn.execution_trace.unwrap();
    assert!(trace.steps.iter().any(|s| s.output.contains("503")));
}

#[tokio::test]
async fn chronologically_conflicting_references_are_traceable_but_never_citable() {
    let mut questionable = work(211);
    questionable["publication_year"] = json!(2026);
    let (endpoint, server) = citation_server(vec![(
        "cited_by:W104",
        "200 OK",
        json!({"results":[questionable, work(208)]}),
    )]);
    let (turn, contexts) = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            run_fixture(
                "追查肝癌相关文献的参考文献",
                vec![
                    SELECT,
                    REFERENCES,
                    FINISH,
                    r#"{"answer":"新取得的参考文献见 [6]。"}"#,
                ],
                None,
                2,
                6,
                |mcp| serve_pages(mcp, vec![(0, 5, false)], None, 50),
            ),
        )
        .await;
    server.join().unwrap();
    assert_eq!(
        contexts[2]["last_citation_search"]["pending_checks"],
        json!([{"direction":"references","count":1}])
    );
    assert!(turn.answer.contains("1 条记录") && turn.answer.contains("待核"));
    assert!(!turn.answer.contains("Linked work 211"));
    assert!(!turn.source_urls.iter().any(|url| url.ends_with("/W211")));
    assert!(!contexts[2].to_string().contains("Linked work 211"));
    assert!(turn
        .execution_trace
        .unwrap()
        .steps
        .iter()
        .any(|step| step.output.contains("2024")
            && step.output.contains("2026")
            && step.output.contains("https://openalex.org/W211")));
}

#[tokio::test]
async fn openalex_keyword_search_pages_past_a_batch_of_retracted_works() {
    let select_openalex = r#"{"action":"research","tool":{"name":"source_search","source":"openalex","query":"graph neural networks"}}"#;
    let (turn, contexts) = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "openalex");
                assert_eq!(args["query"], "graph neural networks");
                match args["page_index"].as_u64().unwrap_or(0) {
                    0 => json!({"records":[],"total":6,"has_more":true,"excluded_retracted":5}),
                    1 => json!({"records":[{
                        "id":"W212","title":"Remaining work","url":"https://openalex.org/W212","detail":null
                    }],"total":6,"has_more":false}),
                    page => panic!("Unexpected OpenAlex page {page}"),
                }
            },
            run_fixture(
                "只用 OpenAlex 查找1篇 graph neural networks 论文。",
                vec![select_openalex, r#"{"answer":"可用题录见 [1]。"}"#],
                None,
                2,
                1,
                |_| {},
            ),
        )
        .await;
    assert_eq!(contexts[1]["observations"][0]["title"], "Remaining work");
    assert_eq!(turn.source_urls, ["https://openalex.org/W212"]);
    let trace = turn.execution_trace.unwrap();
    assert!(trace
        .steps
        .iter()
        .any(|step| step.output.contains("排除了 5 条")));
}

#[tokio::test]
async fn retracted_openalex_neighbors_are_excluded_from_the_model_and_bibliography() {
    let mut retracted = work(211);
    retracted["is_retracted"] = true.into();
    let (endpoint, server) = citation_server(vec![(
        "cited_by:W104",
        "200 OK",
        json!({"results":[retracted, work(208)]}),
    )]);
    let (turn, contexts) = CITATION_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            run_fixture(
                "请在 PubMed 查6篇肝癌论文并核对参考文献",
                vec![SELECT, REFERENCES, r#"{"answer":"取得的参考文献见 [6]。"}"#],
                None,
                2,
                6,
                |mcp| serve_pages(mcp, vec![(0, 5, false)], None, 50),
            ),
        )
        .await;
    server.join().unwrap();
    assert!(turn.answer.contains("[6] Linked work 208"));
    assert!(turn
        .answer
        .contains("排除了 1 条 OpenAlex 标记为已撤稿的记录"));
    assert!(!turn.answer.contains("Linked work 211"));
    assert!(!turn.source_urls.iter().any(|url| url.ends_with("/W211")));
    assert!(!contexts[2].to_string().contains("Linked work 211"));
    assert_eq!(
        turn.research_tool.unwrap().source_relations,
        [SourceRelation {
            seed: 4,
            related: 6,
            direction: RelationDirection::References,
        }]
    );
}

#[tokio::test]
async fn citation_actions_cannot_send_unseen_source_numbers_to_the_graph() {
    let (turn, _) = run(
        "查找肝癌文献与参考文献",
        vec![
            SELECT,
            r#"{"action":"follow_citations","source_id":1,"direction":"references"}"#,
            r#"{"answer":"本次取得的书目见 [5]。"}"#,
        ],
        vec![(0, 5, false)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ModelError);
    assert!(turn.research_tool.unwrap().source_relations.is_empty());
}
