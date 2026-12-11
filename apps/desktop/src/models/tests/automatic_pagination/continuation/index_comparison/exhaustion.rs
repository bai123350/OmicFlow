use super::*;
use kagent_core::agent::research_loop::ResearchToolStatus;

const TWELVE: &str = "请从 PubMed 和 Crossref 检索 liver cancer 文献，要 12 篇";
const REVERSE_ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;

#[tokio::test]
async fn repeated_primary_pages_leave_the_other_index_a_chance_to_complete_the_target() {
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"openalex"}"#;
    const QUESTION: &str = "请从 Crossref 和 OpenAlex 检索 liver cancer 文献，总共只要3篇。";
    fn page(source: &str, args: &Value) -> Value {
        let page = args.get("page_index").and_then(Value::as_u64).unwrap_or(0);
        let (id, url) = match (source, page) {
            ("crossref", _) => ("10.1234/shared", "https://doi.org/10.1234/shared"),
            ("openalex", 0) => ("W2", "https://openalex.org/W2"),
            ("openalex", 1) => ("W3", "https://openalex.org/W3"),
            _ => panic!("unexpected {source} page {page}"),
        };
        json!({"records":[{"id":id,"title":format!("Paper {id}"),"url":url}], "total":50, "has_more":true})
    }

    for budget in [6, 5, 4] {
        let review = configured(budget).await;
        let model = comparison_model_with_route(&review, ROUTE);
        let mut turn = SEARCH_PAGE_FIXTURE
            .scope(page, review.send(QUESTION, FIRST, None))
            .await
            .unwrap();
        model.join().unwrap();
        if budget < 6 {
            assert_eq!(
                turn.agent_run.unwrap().stop_reason,
                StopReason::SearchPageLimit
            );
            assert_eq!(turn.agent_run.unwrap().tool_calls, budget);
            let model = comparison_model_with_route(&review, ROUTE);
            turn = SEARCH_PAGE_FIXTURE
                .scope(page, review.send("继续", NEXT_TURN, None))
                .await
                .unwrap();
            model.join().unwrap();
            assert_eq!(turn.agent_run.unwrap().tool_calls, 6 - budget);
        } else {
            assert_eq!(turn.agent_run.unwrap().tool_calls, 6);
        }
        assert_eq!(
            turn.agent_run.unwrap().stop_reason,
            StopReason::Completed,
            "{}",
            turn.answer
        );
        assert_eq!(
            turn.source_urls,
            [
                "https://doi.org/10.1234/shared",
                "https://openalex.org/W2",
                "https://openalex.org/W3"
            ]
        );
        let rows = &turn.research_tool.as_ref().unwrap().database_searches;
        assert_eq!(
            (rows[0].pages_read, rows[0].returned, rows[0].added),
            (4, 4, 1)
        );
        assert_eq!(
            (rows[1].pages_read, rows[1].returned, rows[1].added),
            (2, 2, 2)
        );
    }
}

tokio::task_local! {
    static PAGES: RefCell<Vec<u64>>;
}

fn twelve_crossref(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(args["query"], "liver cancer");
    let page = args.get("page_index").map_or(0, |n| n.as_u64().unwrap());
    assert!(page <= 2, "the Crossref fixture has only three pages");
    PAGES.with(|pages| pages.borrow_mut().push(page));
    let records: Vec<_> = (page * 5 + 1..=(page * 5 + 5).min(12)).map(|n| {
        let doi = format!("10.1234/crossref-{n}");
        json!({"id":doi,"title":format!("Crossref paper {n}"),"url":format!("https://doi.org/{doi}"),"detail":null})
    }).collect();
    json!({"records":records,"total":12,"has_more":page < 2})
}

fn fail_first_pubmed_page(review: &Review) -> thread::JoinHandle<()> {
    let listener = review.connector.try_clone().unwrap();
    thread::spawn(move || serve_pages(listener, vec![(0, 5, true)], None, 0))
}

fn assert_crossref_receipt(turn: &ChatTurn, count: usize) {
    let urls: Vec<_> = (1..=count)
        .map(|n| format!("https://doi.org/10.1234/crossref-{n}"))
        .collect();
    assert_eq!(turn.source_urls, urls);
    for n in 1..=count {
        assert!(
            turn.answer.contains(&format!("[{n}] Crossref paper {n} ·")),
            "{}",
            turn.answer
        );
        assert_eq!(providers(turn, n), ["crossref"]);
    }
    assert_eq!(
        turn.research_tool.as_ref().unwrap().source_providers.len(),
        count
    );
}

fn assert_logged_pages(turn: &ChatTurn, first_papers: &[usize]) {
    let trace = turn.execution_trace.as_ref().unwrap();
    let searches: Vec<_> = trace
        .steps
        .iter()
        .filter(|step| step.label.starts_with("Crossref · 补充检索"))
        .collect();
    assert_eq!(
        searches.len(),
        first_papers.len(),
        "each actual secondary lookup is a separate activity"
    );
    for (step, n) in searches.into_iter().zip(first_papers) {
        assert!(
            step.output.contains(&format!("[{n}] Crossref paper {n}")),
            "{:?}",
            step
        );
    }
}

#[tokio::test]
async fn an_empty_primary_uses_three_crossref_pages_to_meet_the_requested_total() {
    let review = configured(4).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let empty = pubmed(&review, 0, 5, 0, 0);
                let model = comparison_model(&review);
                let turn = review.send(TWELVE, FIRST, None).await.unwrap();
                assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                empty.join().unwrap();
                let requests = model.join().unwrap();
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1, 2]));
                assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
                assert_crossref_receipt(&turn, 12);
                assert!(!turn.research_tool.as_ref().unwrap().can_continue);
                assert_logged_pages(&turn, &[1, 6, 11]);
                assert_eq!(requests.last().unwrap()["context"]["source_count"], 12);
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_disabled_pageable_primary_hands_off_to_a_pending_secondary() {
    let review = configured(1).await;
    let store = ChatStore::new(review.directory.path().into());
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let primary = pubmed(&review, 0, 5, 5, 10);
                let model = comparison_model(&review);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                assert_eq!(
                    first.agent_run.unwrap().stop_reason,
                    StopReason::SearchPageLimit
                );
                PAGES.with(|pages| assert!(pages.borrow().is_empty()));

                for id in ["pubmed", "crossref"] {
                    ExtensionPreferences::set(&store, id, false).await.unwrap();
                }
                assert!(review
                    .send("继续", NEXT_TURN, None)
                    .await
                    .unwrap_err()
                    .contains("PubMed MCP 已关闭"));
                assert_no_calls(&review.connector);
                assert_no_calls(&review.provider);

                ExtensionPreferences::set(&store, "crossref", true)
                    .await
                    .unwrap();
                store
                    .write_research_setting(
                        "agent",
                        AgentSettings {
                            max_search_pages: Some(2),
                            ..AgentSettings::default()
                        },
                    )
                    .await
                    .unwrap();
                let model = comparison_model(&review);
                let resumed = review.send("继续", NEXT_TURN, None).await.unwrap();
                model.join().unwrap();
                PAGES.with(|pages| assert_eq!(*pages.borrow(), [0, 1]));
                assert_eq!(resumed.agent_run.unwrap().tool_calls, 2);
                assert_eq!(providers(&resumed, 5), ["pubmed"]);
                assert_eq!(providers(&resumed, 12), ["crossref"]);
                let (_, chat) = store.load().await.unwrap();
                let cursor = &chat.literature_cursor(None).unwrap()["state"]["progress"];
                assert_eq!(cursor["pubmed_cursor"]["offset"], 5);
                assert_eq!(cursor["has_more"], true);
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn an_exhausted_disabled_primary_allows_crossref_to_resume_after_the_page_budget() {
    let review = configured(2).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let empty = pubmed(&review, 0, 5, 0, 0);
                let model = comparison_model(&review);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                assert!(first.answer.contains("本次对照"), "{}", first.answer);
                empty.join().unwrap();
                model.join().unwrap();
                PAGES.with(|p| assert_eq!(*p.borrow(), [0]));
                assert_eq!(
                    first.agent_run.unwrap().stop_reason,
                    StopReason::SearchPageLimit
                );
                assert!(first.research_tool.as_ref().unwrap().can_continue);
                assert_crossref_receipt(&first, 5);
                assert_logged_pages(&first, &[1]);

                let store = ChatStore::new(review.directory.path().into());
                ExtensionPreferences::set(&store, "pubmed", false)
                    .await
                    .unwrap();
                let model = comparison_model(&review);
                // send() constructs a new host and ChatStore over the saved SQLite database.
                let resumed = review.send("继续", NEXT_TURN, None).await.unwrap();
                assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
                let requests = model.join().unwrap();
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1, 2]));
                assert_eq!(resumed.agent_run.unwrap().tool_calls, 2);
                assert_crossref_receipt(&resumed, 12);
                assert!(!resumed.research_tool.as_ref().unwrap().can_continue);
                assert_logged_pages(&resumed, &[6, 11]);
                assert_eq!(requests.last().unwrap()["context"]["source_count"], 12);
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_failed_primary_keeps_the_secondary_cursor_and_evidence_after_reopen() {
    let review = configured(2).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let primary = fail_first_pubmed_page(&review);
                let model = comparison_model(&review);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                let run = first.agent_run.unwrap();
                assert_eq!(run.stop_reason, StopReason::SearchPageLimit);
                assert_eq!(run.tool_calls, 2);
                assert_eq!(
                    first.research_tool.as_ref().unwrap().status,
                    ResearchToolStatus::Failed
                );
                assert!(first.answer.contains("PubMed MCP · 查题录未完成"));
                assert!(first.research_tool.as_ref().unwrap().can_continue);
                assert_crossref_receipt(&first, 5);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0]));

                let store = ChatStore::new(review.directory.path().into());
                let (revision, mut chat) = store.load().await.unwrap();
                let mut original_receipt = chat.literature_cursor(None).unwrap().clone();
                let progress = original_receipt["state"]["progress"]
                    .as_object_mut()
                    .unwrap();
                let error = progress.remove("primary_page_error").unwrap();
                progress.insert("primary_first_page_error".into(), error);
                chat.remember_literature_cursor(None, FIRST, original_receipt);
                store.save(revision, chat).await.unwrap();
                store
                    .write_research_setting(
                        "agent",
                        AgentSettings {
                            max_search_pages: Some(1),
                            ..AgentSettings::default()
                        },
                    )
                    .await
                    .unwrap();
                for (request, total, stop_reason) in [
                    (NEXT_TURN, 10, StopReason::SearchPageLimit),
                    (LAST, 12, StopReason::ToolError),
                ] {
                    let model = comparison_model(&review);
                    let resumed = review.send("继续", request, None).await.unwrap();
                    let requests = model.join().unwrap();
                    let run = resumed.agent_run.unwrap();
                    assert_eq!(run.tool_calls, 1);
                    assert_eq!(run.stop_reason, stop_reason);
                    assert_crossref_receipt(&resumed, total);
                    assert!(resumed.answer.contains("PubMed MCP · 查题录未完成"));
                    assert_eq!(
                        resumed.research_tool.as_ref().unwrap().can_continue,
                        total < 12
                    );
                    assert_eq!(requests.last().unwrap()["context"]["source_count"], total);
                    assert_no_calls(&review.connector);
                }
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1, 2]));
            }),
        )
        .await;
}

#[tokio::test]
async fn a_failed_primary_can_defer_the_secondary_until_the_next_page_budget() {
    let review = configured(1).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let primary = fail_first_pubmed_page(&review);
                let model = review.model(vec![ROUTE]);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                assert!(first.source_urls.is_empty());
                assert!(first.answer.contains("补充检索尚未执行"));
                assert_eq!(first.agent_run.unwrap().tool_calls, 1);
                assert!(first.research_tool.as_ref().unwrap().can_continue);
                PAGES.with(|p| assert!(p.borrow().is_empty()));

                let store = ChatStore::new(review.directory.path().into());
                ExtensionPreferences::set(&store, "crossref", false)
                    .await
                    .unwrap();
                let paused = review.send("继续", NEXT_TURN, None).await.unwrap();
                assert!(paused.answer.contains("Crossref") && paused.answer.contains("关闭"));
                assert!(paused.research_tool.unwrap().can_continue);
                assert_eq!(paused.agent_run.unwrap().tool_calls, 0);
                PAGES.with(|p| assert!(p.borrow().is_empty()));
                assert_no_calls(&review.provider);
                assert_no_calls(&review.connector);

                ExtensionPreferences::set(&store, "crossref", true)
                    .await
                    .unwrap();
                let model = comparison_model(&review);
                let resumed = review.send("继续", LAST, None).await.unwrap();
                model.join().unwrap();
                assert_crossref_receipt(&resumed, 5);
                assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
                assert!(resumed.research_tool.as_ref().unwrap().can_continue);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0]));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_mid_run_primary_failure_reads_the_next_secondary_page_without_losing_sources() {
    let review = configured(4).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let listener = review.connector.try_clone().unwrap();
                let primary = thread::spawn(move || {
                    serve_pages(listener, vec![(0, 5, false), (5, 2, true)], None, 10)
                });
                let model = comparison_model(&review);
                let turn = review.send(TWELVE, FIRST, None).await.unwrap();
                primary.join().unwrap();
                let requests = model.join().unwrap();
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1]));
                assert_eq!(turn.source_urls.len(), 12);
                assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
                assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
                assert_eq!(
                    turn.research_tool.as_ref().unwrap().status,
                    ResearchToolStatus::Failed
                );
                assert!(turn.answer.contains("第 2 批未完成"));
                assert!(turn.answer.contains("[5] Article 105 ·"));
                assert!(turn.answer.contains("[6] Crossref paper 1 ·"));
                assert!(turn.answer.contains("[12] Crossref paper 7 ·"));
                assert_eq!(providers(&turn, 5), ["pubmed"]);
                assert_eq!(providers(&turn, 12), ["crossref"]);
                assert_eq!(requests.last().unwrap()["context"]["source_count"], 12);
                assert!(turn.research_tool.as_ref().unwrap().can_continue);
                let (_, chat) = ChatStore::new(review.directory.path().into())
                    .load()
                    .await
                    .unwrap();
                let progress = &chat.literature_cursor(None).unwrap()["state"]["progress"];
                assert_eq!(progress["next_page"], 1);
                assert_eq!(progress["pubmed_cursor"]["offset"], 5);
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn a_resumed_primary_outage_defers_failover_then_retries_the_committed_offset() {
    let review = configured(2).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let primary = pubmed(&review, 0, 5, 5, 10);
                let model = comparison_model(&review);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                assert_eq!(first.source_urls.len(), 11); // first PubMed paper also has a DOI
                assert!(first.research_tool.as_ref().unwrap().can_continue);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0]));

                let store = ChatStore::new(review.directory.path().into());
                store
                    .write_research_setting(
                        "agent",
                        AgentSettings {
                            max_search_pages: Some(1),
                            ..AgentSettings::default()
                        },
                    )
                    .await
                    .unwrap();
                let listener = review.connector.try_clone().unwrap();
                let primary = thread::spawn(move || {
                    serve_pages(listener, vec![(5, 2, true)], None, 10);
                });
                let model = comparison_model(&review);
                let deferred = review.send("继续", NEXT_TURN, None).await.unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                assert_eq!(deferred.source_urls, first.source_urls);
                assert_eq!(deferred.agent_run.unwrap().tool_calls, 1);
                assert_eq!(
                    deferred.agent_run.unwrap().stop_reason,
                    StopReason::SearchPageLimit
                );
                assert!(deferred.answer.contains("第 2 批未完成"));
                assert!(deferred.research_tool.as_ref().unwrap().can_continue);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0]));

                ExtensionPreferences::set(&store, "pubmed", false)
                    .await
                    .unwrap();
                let model = comparison_model(&review);
                let secondary = review.send("继续", LAST, None).await.unwrap();
                model.join().unwrap();
                assert_eq!(secondary.agent_run.unwrap().tool_calls, 1);
                assert!(secondary.answer.contains("[12] Crossref paper 7 ·"));
                assert_eq!(providers(&secondary, 5), ["pubmed"]);
                assert!(secondary.research_tool.as_ref().unwrap().can_continue);
                assert_no_calls(&review.connector);

                let model = comparison_model(&review);
                let exhausted = review
                    .send("再查5篇", "00000000-0000-4000-8000-000000000204", None)
                    .await
                    .unwrap();
                model.join().unwrap();
                assert_eq!(exhausted.agent_run.unwrap().tool_calls, 1);
                assert_eq!(
                    exhausted.agent_run.unwrap().stop_reason,
                    StopReason::ToolError
                );
                assert!(exhausted.answer.contains("[17] Crossref paper 12 ·"));
                assert!(exhausted.research_tool.as_ref().unwrap().can_continue);
                assert_no_calls(&review.connector);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1, 2]));

                ExtensionPreferences::set(&store, "pubmed", true)
                    .await
                    .unwrap();
                let primary = pubmed(&review, 5, 5, 5, 10);
                let model = comparison_model(&review);
                let recovered = review
                    .send("下一页", "00000000-0000-4000-8000-000000000205", None)
                    .await
                    .unwrap();
                primary.join().unwrap();
                model.join().unwrap();
                assert_eq!(recovered.agent_run.unwrap().tool_calls, 1);
                assert_eq!(
                    recovered.agent_run.unwrap().stop_reason,
                    StopReason::Completed
                );
                assert_eq!(
                    recovered.research_tool.as_ref().unwrap().status,
                    ResearchToolStatus::Succeeded
                );
                assert!(recovered.answer.contains("[17] Crossref paper 12 ·"));
                assert!(recovered.answer.contains("[18] PubMed article 106 ·"));
                assert_eq!(providers(&recovered, 18), ["pubmed"]);
                assert!(!recovered.research_tool.unwrap().can_continue);
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1, 2]));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn the_exhausted_primary_keeps_its_numbers_and_the_partial_crossref_page_survives_reopen() {
    let review = configured(4).await;
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(twelve_crossref, async {
                let primary = pubmed(&review, 0, 5, 3, 3);
                let model = comparison_model(&review);
                let first = review.send(TWELVE, FIRST, None).await.unwrap();
                assert!(first.answer.contains("本次对照"), "{}", first.answer);
                primary.join().unwrap();
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    12
                );
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1]));
                assert_eq!(providers(&first, 3), ["pubmed"]);
                assert!(first.answer.contains("[3] PubMed article 103 ·"));
                assert!(first.answer.contains("[4] Crossref paper 1 ·"));
                assert!(first.answer.contains("[12] Crossref paper 9 ·"));
                assert_eq!(
                    first.research_tool.as_ref().unwrap().source_providers.len(),
                    12
                );
                assert!(first.research_tool.as_ref().unwrap().can_continue);

                let model = comparison_model(&review);
                let resumed = review.send("再查 1 篇", NEXT_TURN, None).await.unwrap();
                assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
                assert_eq!(
                    model.join().unwrap().last().unwrap()["context"]["source_count"],
                    13
                );
                assert!(resumed.answer.contains("[13] Crossref paper 10 ·"));
                assert_eq!(providers(&resumed, 13), ["crossref"]);
                assert_eq!(
                    resumed.agent_run.unwrap().tool_calls,
                    0,
                    "the saved remainder needs no new lookup"
                );
                PAGES.with(|p| assert_eq!(*p.borrow(), [0, 1]));
                assert_no_calls(&review.connector);
            }),
        )
        .await;
}

#[tokio::test]
async fn an_empty_crossref_primary_pages_pubmed_at_absolute_offsets_and_clamps_the_final_page() {
    let review = configured(4).await;
    let listener = review.connector.try_clone().unwrap();
    let mcp = thread::spawn(move || {
        serve_pages(
            listener,
            vec![(0, 5, false), (5, 5, false), (10, 2, false)],
            None,
            40,
        );
    });
    let model = comparison_model_with_route(&review, REVERSE_ROUTE);
    PAGES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(
                |source, args| {
                    assert_eq!(source, "crossref");
                    assert_eq!(args["query"], "liver cancer");
                    assert!(args.get("page_index").is_none());
                    PAGES.with(|p| p.borrow_mut().push(0));
                    json!({"records":[],"total":0,"has_more":false})
                },
                async {
                    let turn = review.send(TWELVE, FIRST, None).await.unwrap();
                    assert!(turn.answer.contains("本次对照"), "{}", turn.answer);
                    let requests = model.join().unwrap();
                    assert_eq!(requests.last().unwrap()["context"]["source_count"], 12);
                    // The TCP fixture checks the PubMed retstart, max_results and metadata PMIDs for each request.
                    mcp.join().unwrap();
                    PAGES.with(|p| assert_eq!(*p.borrow(), [0]));
                    for n in 1..=12 {
                        assert!(turn
                            .answer
                            .contains(&format!("[{n}] Article {} ·", 100 + n)));
                        assert_eq!(providers(&turn, n), ["pubmed"]);
                    }
                    assert_eq!(turn.source_urls.len(), 12);
                    assert!(turn.research_tool.as_ref().unwrap().can_continue);
                    assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
                    assert_no_calls(&review.connector);
                },
            ),
        )
        .await;
}
