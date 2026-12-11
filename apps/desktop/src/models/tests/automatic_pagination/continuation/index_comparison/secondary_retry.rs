use super::*;

async fn stop_while_retrying(review: &Review, store: &ChatStore) -> ChatTurn {
    let endpoint = format!("http://{}/mcp", review.connector.local_addr().unwrap());
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store,
        projects: &ProjectStore::new(review.directory.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&review.selection),
        console: Scope {
            console: &console,
            project: None,
        },
    };
    let listener = review.connector.try_clone().unwrap();
    let (arrived, waiting) = tokio::sync::oneshot::channel();
    let server = thread::spawn(move || arrived.send(listener.accept().unwrap().0).unwrap());
    let (turn, stream) = tokio::join!(
        FIXTURE_ENDPOINT.scope(
            endpoint,
            agent.continue_from_receipt("继续检索", Some(NEXT_TURN), FIRST)
        ),
        async {
            let stream = tokio::time::timeout(Duration::from_secs(6), waiting)
                .await
                .unwrap()
                .unwrap();
            assert!(store.stop_research(NEXT_TURN));
            stream
        }
    );
    drop(stream);
    server.join().unwrap();
    turn.unwrap()
}

#[tokio::test]
async fn a_failed_secondary_first_page_can_resume_without_restarting_or_expanding_the_quota() {
    const REVERSE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;
    for target in [2, 1] {
        let review = configured(2).await;
        let question =
            format!("请从 Crossref 和 PubMed 检索 liver cancer 文献，总共只要{target}篇。");
        let store = ChatStore::new(review.directory.path().into());
        let failed = review.connector.try_clone().unwrap();
        let failed = thread::spawn(move || serve_pages(failed, vec![(0, 1, true)], None, 0));
        let model = comparison_model_with_route(&review, REVERSE);
        let partial = SEARCH_PAGE_FIXTURE.scope(
            |source, _| {
                assert_eq!(source, "crossref");
                json!({"records":[{"id":"10.1234/seed","title":"Seed","url":"https://doi.org/10.1234/seed"}],"total":1,"has_more":false})
            },
            review.send(&question, FIRST, None),
        ).await.unwrap();
        failed.join().unwrap();
        model.join().unwrap();
        let receipt = partial.research_tool.as_ref().unwrap();
        assert_eq!(partial.agent_run.unwrap().tool_calls, 2);
        assert_eq!(partial.source_urls, ["https://doi.org/10.1234/seed"]);
        let row = &receipt.database_searches[1];
        assert_eq!(row.database, "pubmed");
        assert_eq!(json!(row.status), "failed");
        assert_eq!((row.pages_read, row.returned, row.added), (0, 0, 0));
        assert!(
            receipt.can_continue,
            "the failed PubMed first page can be retried: {}",
            partial.answer
        );

        ExtensionPreferences::set(&store, "crossref", false)
            .await
            .unwrap();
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
        let interrupted = if target == 1 {
            let turn = stop_while_retrying(&review, &store).await;
            assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::UserStopped);
            turn
        } else {
            let listener = review.connector.try_clone().unwrap();
            let failed = thread::spawn(move || serve_pages(listener, vec![(0, 1, true)], None, 0));
            let model = comparison_model_with_route(&review, REVERSE);
            let turn = review
                .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
                .await
                .unwrap();
            failed.join().unwrap();
            model.join().unwrap();
            assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ToolError);
            turn
        };
        assert_eq!(interrupted.agent_run.unwrap().tool_calls, 1);
        let receipt = interrupted.research_tool.unwrap();
        assert!(receipt.can_continue);
        assert_eq!(receipt.database_searches[1].pages_read, 0);

        let next = pubmed(&review, 0, 1, 1, 1);
        let model = comparison_model_with_route(&review, REVERSE);
        let resumed = review
            .send_from("继续检索", LAST, None, Some(NEXT_TURN))
            .await
            .unwrap();
        next.join().unwrap();
        model.join().unwrap();
        let receipt = resumed.research_tool.as_ref().unwrap();
        assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
        assert_eq!(receipt.source_providers.len(), target);
        assert_eq!(providers(&resumed, 1), ["crossref"]);
        assert_eq!(receipt.database_searches[0].pages_read, 1);
        let row = &receipt.database_searches[1];
        assert_eq!(
            (row.pages_read, row.returned, row.added),
            (1, 1, target - 1)
        );
        assert!(row.reason.is_none());
        if target == 2 {
            assert_eq!(providers(&resumed, 2), ["pubmed"]);
        }
        assert_no_calls(&review.connector);
    }
}
