use super::*;
mod buffered;
mod coverage;
mod dispatch;
mod evidence_actions;

#[tokio::test]
async fn a_failed_facet_page_is_retried_once_per_explicit_continuation_at_its_saved_offset() {
    let review = configured(6).await;
    let route =
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"liver cancer","count":1}}"#;
    let model = review.model(vec![route]);
    let connector = review.connector.try_clone().unwrap();
    let first_pages = thread::spawn(move || {
        for (facet, page, total) in [
            ("accuracy", (0, 1, false), 3),
            ("specificity", (0, 1, false), 1),
            ("accuracy", (1, 1, true), 3),
        ] {
            serve_pages_for_query(
                connector.try_clone().unwrap(),
                vec![page],
                None,
                total,
                &format!("liver cancer {facet}"),
            );
        }
    });
    let (first, events) = database_events(review.send("只从 PubMed 检索 liver cancer 的相关论文，总共只要3篇。比较 accuracy 和 specificity。只列题录。", FIRST, None)).await;
    let first = first.unwrap();
    let active = json!({"database":"pubmed","kind":"topic"});
    assert_eq!(
        events
            .iter()
            .filter(|event| event["active_search"] == active)
            .count(),
        3
    );
    assert_eq!(
        events.last().unwrap()["database_searches"],
        json!(first.research_tool.as_ref().unwrap().database_searches)
    );
    first_pages.join().unwrap();
    model.join().unwrap();
    assert_eq!(first.agent_run.as_ref().unwrap().tool_calls, 3);
    assert_eq!(
        first.agent_run.as_ref().unwrap().stop_reason,
        StopReason::ToolError
    );
    assert_eq!(first.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/101/"]);
    assert!(
        first.research_tool.as_ref().unwrap().can_continue,
        "{}",
        first.answer
    );
    assert_no_calls(&review.connector);

    for (id, previous, fail) in [(NEXT_TURN, FIRST, true), (LAST, NEXT_TURN, false)] {
        let connector = review.connector.try_clone().unwrap();
        let retry = thread::spawn(move || {
            serve_pages_for_query(
                connector,
                vec![(1, 2, fail)],
                None,
                3,
                "liver cancer accuracy",
            )
        });
        let (turn, events) =
            database_events(review.send_from("继续检索", id, None, Some(previous))).await;
        let turn = turn.unwrap();
        assert_eq!(events[0]["database_searches"][0]["pages_read"], 2);
        assert_eq!(
            events
                .iter()
                .filter(|event| event["active_search"] == active)
                .count(),
            1
        );
        assert!(events.last().unwrap()["active_search"].is_null());
        assert_eq!(
            events.last().unwrap()["database_searches"],
            json!(turn.research_tool.as_ref().unwrap().database_searches)
        );
        assert_eq!(
            turn.agent_run.as_ref().unwrap().tool_calls,
            1,
            "{}",
            turn.answer
        );
        retry.join().unwrap();
        assert_eq!(turn.research_tool.as_ref().unwrap().can_continue, fail);
        assert!(turn.answer.contains("specificity · [1]"), "{}", turn.answer);
        assert_eq!(
            turn.answer.contains("无法完成本次查询"),
            fail,
            "{}",
            turn.answer
        );
        let row = &turn.research_tool.as_ref().unwrap().database_searches[0];
        let history = json!(row);
        let batches = &history["batches"];
        assert_eq!(batches[0]["query"], "liver cancer accuracy");
        assert_eq!(batches[1]["query"], "liver cancer specificity");
        assert_eq!(batches[2]["page"], 2);
        assert_eq!(batches[2]["status"], "failed");
        assert!(batches[2]["reason"]
            .as_str()
            .unwrap()
            .contains("无法完成本次查询"));
        if !fail {
            assert_eq!(
                batches[4],
                json!({
                    "page":2, "query":"liver cancer accuracy", "status":"succeeded","returned":2
                })
            );
        }
        let expected = if fail { (2, 2, 1) } else { (3, 4, 3) };
        assert_eq!((row.pages_read, row.returned, row.added), expected);
        if fail {
            assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
            assert_eq!(turn.source_urls, first.source_urls);
        } else {
            assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
            assert_eq!(
                turn.source_urls,
                [
                    "https://pubmed.ncbi.nlm.nih.gov/101/",
                    "https://pubmed.ncbi.nlm.nih.gov/102/",
                    "https://pubmed.ncbi.nlm.nih.gov/103/"
                ]
            );
            assert!(
                turn.answer.contains("accuracy · [1] [2] [3]"),
                "{}",
                turn.answer
            );
        }
        assert_no_calls(&review.connector);
        assert_no_calls(&review.provider);
    }
}

tokio::task_local! {
    static QUERIES: RefCell<Vec<String>>;
}

#[tokio::test]
async fn a_facet_plan_with_no_successful_first_page_has_no_resumable_result() {
    let review = configured(3).await;
    let model = review.model(vec![r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#]);
    let turn = SEARCH_PAGE_FIXTURE.scope(|_,_| Value::Null,
        review.send("只从 Crossref 检索 liver cancer 论文，至少1篇。比较 accuracy 和 specificity。只列题录。",FIRST,None)).await.unwrap();
    model.join().unwrap();
    assert_eq!(turn.agent_run.as_ref().unwrap().tool_calls, 2);
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
    assert!(turn.source_urls.is_empty());
    assert!(!turn.research_tool.unwrap().can_continue);
}

#[tokio::test]
async fn reaching_the_source_target_keeps_a_failed_facet_first_page_for_the_next_turn() {
    const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;
    for (interrupt, amount) in [(true, "至少1篇"), (false, "总共只要1篇")] {
        let review = configured(3).await;
        let facets = if interrupt {
            ["specificity", "accuracy"]
        } else {
            ["accuracy", "specificity"]
        };
        let first_queries = facets.map(|name| format!("liver cancer {name} 0"));
        let question = format!(
            "只从 Crossref 检索 liver cancer 相关论文，{amount}。比较 {} 和 {}。",
            facets[0], facets[1]
        );
        let scenario = async {
            if interrupt {
                let provider = review.provider.try_clone().unwrap();
                let (at_synthesis, waiting) = tokio::sync::oneshot::channel();
                let host = thread::spawn(move || {
                    mock_exchange(&provider, "200 OK", |_, _| reply(ROUTE, "stop").to_string());
                    at_synthesis.send(provider.accept().unwrap().0).unwrap();
                });
                let held = tokio::select! {
                    turn = review.send(&question,FIRST,None) => panic!("unexpected delivery: {turn:?}"),
                    held = waiting => held.unwrap(),
                };
                drop(held);
                host.join().unwrap();
            } else {
                let model = comparison_model_with_route(&review, ROUTE);
                let partial = review.send(&question, FIRST, None).await.unwrap();
                model.join().unwrap();
                assert!(partial.research_tool.as_ref().unwrap().can_continue);
                assert!(partial.answer.contains("specificity · [1]"));
            }
            QUERIES.with(|calls| assert_eq!(*calls.borrow(), first_queries));
            let model = comparison_model_with_route(&review, ROUTE);
            let recovered = review
                .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
                .await
                .unwrap();
            model.join().unwrap();
            QUERIES.with(|calls| {
                assert_eq!(
                    *calls.borrow(),
                    [
                        first_queries[0].as_str(),
                        first_queries[1].as_str(),
                        "liver cancer accuracy 0"
                    ]
                )
            });
            assert_eq!(recovered.agent_run.as_ref().unwrap().tool_calls, 1);
            assert_eq!(
                recovered.agent_run.as_ref().unwrap().stop_reason,
                StopReason::Completed
            );
            assert_eq!(recovered.source_urls, ["https://doi.org/10.1234/shared"]);
            assert!(
                recovered.answer.contains("accuracy · [1]")
                    && recovered.answer.contains("specificity · [1]"),
                "{}",
                recovered.answer
            );
            assert_no_calls(&review.provider);
        };
        QUERIES.scope(RefCell::new(Vec::new()), SEARCH_PAGE_FIXTURE.scope(|source,args| {
            assert_eq!(source,"crossref");
            let query = args["query"].as_str().unwrap();
            let page = args["page_index"].as_u64().unwrap_or(0);
            let first_call = QUERIES.with(|calls| {
                let mut calls = calls.borrow_mut();
                let current = format!("{query} {page}");
                let first = !calls.contains(&current);
                calls.push(current);
                first
            });
            if query.ends_with("accuracy") && first_call { return Value::Null; }
            json!({"records":[{"id":"10.1234/shared","title":"Shared","url":"https://doi.org/10.1234/shared"}],
                "has_more":query.ends_with("specificity") && page == 0})
        },scenario)).await;
    }
}

#[tokio::test]
async fn retrying_one_failed_index_keeps_other_facets_and_successful_pages_untouched() {
    let review = configured(6).await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"subquestions":["sensitivity","specificity","cost"]}"#,
    ]);
    let scenario = async {
        let first = review.send("只从 Crossref 和 OpenAlex 检索 liver cancer 论文，至少9篇。分题综述：一问 sensitivity，二问 specificity，三问 cost。只列题录。", FIRST, None).await.unwrap();
        assert_eq!(
            first.agent_run.as_ref().unwrap().tool_calls,
            6,
            "{}",
            first.answer
        );
        assert!(first.research_tool.as_ref().unwrap().can_continue);
        let checks = &first
            .research_tool
            .as_ref()
            .unwrap()
            .source_evidence
            .as_ref()
            .unwrap()
            .facets;
        assert_eq!(checks.len(), 3);
        assert_eq!(checks.iter().filter(|f| f.incomplete()).count(), 1);
        assert_eq!(checks[0].failed_indexes, 1);
        assert!(!checks[0].source_ids.is_empty());
        let urls = first.source_urls;
        assert_eq!(urls.len(), 2);
        let next = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        assert_eq!(
            next.agent_run.as_ref().unwrap().tool_calls,
            1,
            "{}",
            next.answer
        );
        QUERIES.with(|log| assert_eq!(&log.borrow()[6..], ["crossref liver cancer sensitivity 0"]));
        let trace = next
            .research_tool
            .as_ref()
            .unwrap()
            .source_evidence
            .as_ref()
            .unwrap()
            .facet_trace
            .as_ref()
            .unwrap();
        assert!(trace.complete);
        assert_eq!(trace.turns, 2);
        assert_eq!(trace.calls.len(), 7);
        assert!(trace.calls[0].failed);
        assert!(trace.calls[..6].iter().all(|c| c.turn == 1));
        let retry = &trace.calls[6];
        assert_eq!(
            (
                retry.turn,
                retry.tool.as_str(),
                retry.facet,
                retry.page,
                retry.failed
            ),
            (2, "crossref", 1, 1, false)
        );
        assert!(next
            .research_tool
            .as_ref()
            .unwrap()
            .source_evidence
            .as_ref()
            .unwrap()
            .facets
            .iter()
            .all(|f| !f.incomplete()));
        assert_eq!(next.source_urls, urls);
        assert!(
            next.answer.contains("sensitivity · [1] [2]"),
            "{}",
            next.answer
        );
        // The next ordinary continuation can still page through successful indices.
        assert!(next.research_tool.as_ref().unwrap().can_continue);
        let more = review
            .send_from("下一页", LAST, None, Some(NEXT_TURN))
            .await
            .unwrap();
        assert_eq!(more.agent_run.unwrap().tool_calls, 1);
        QUERIES.with(|log| assert_eq!(&log.borrow()[7..], ["crossref liver cancer sensitivity 1"]));
    };
    fn pages(source: &str, args: &Value) -> Value {
        let query = args["query"].as_str().unwrap();
        let page = args["page_index"].as_u64().unwrap_or(0);
        let n = QUERIES.with(|log| {
            let mut log = log.borrow_mut();
            log.push(format!("{source} {query} {page}"));
            log.len()
        });
        if source == "crossref" && query.ends_with("sensitivity") && n == 1 && page == 0 {
            return Value::Null;
        }
        let (id, url) = match source {
            "crossref" => ("10.1234/facet", "https://doi.org/10.1234/facet"),
            "openalex" => ("W123456789", "https://openalex.org/W123456789"),
            _ => panic!("unexpected index {source}"),
        };
        json!({"records":[{"id":id,"title":source,"url":url,"detail":null}],"total":100,"has_more":true})
    }
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(pages, scenario),
        )
        .await;
    model.join().unwrap();
    assert_no_calls(&review.provider);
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
    let projects = ProjectStore::new(review.directory.path().into());
    let project = projects.test_project(review.directory.path(), "facet-report");
    let store = ChatStore::new(review.directory.path().into());
    store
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
        let first = review.send("只从 Crossref 检索 liver cancer 文献，综述并比较 accuracy、external validation、computational cost。", FIRST, Some(&project)).await.unwrap();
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
            .send_from("继续检索", NEXT_TURN, Some(&project), Some(FIRST))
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
        assert!(final_turn.answer.contains("本次对照取得的书目见 [1]。"));
        crate::projects::literature_summary::capture(
            &store,
            &projects,
            Some(&project),
            None,
            &final_turn,
        )
        .await
        .unwrap();
        let (markdown, html): (String, String) = store
            .run(|conn| {
                conn.query_row(
                    "SELECT markdown,evidence_package FROM literature_summaries WHERE receipt=?1",
                    [format!("id:{NEXT_TURN}")],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| e.to_string())
            })
            .await
            .unwrap();
        for doc in [markdown, html] {
            assert!(doc.contains(r"本次对照取得的书目见 \[1\]。"));
            assert!(doc.contains(r"external validation · \[1\] \[2\]"));
            assert!(doc.contains("综述使用 1 条来源"));
        }
    };
    QUERIES
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(facet_page, scenario),
        )
        .await;
}
