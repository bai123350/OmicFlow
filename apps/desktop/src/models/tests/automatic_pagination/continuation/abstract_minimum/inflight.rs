use super::*;

async fn interrupt_at_next_request<T: Send + 'static>(
    review: &Review,
    question: &str,
    listener: &TcpListener,
    previous_requests: thread::JoinHandle<T>,
) {
    let listener = listener.try_clone().unwrap();
    let (arrived, pending) = tokio::sync::oneshot::channel();
    let blocked = thread::spawn(move || {
        previous_requests.join().unwrap();
        arrived.send(listener.accept().unwrap().0).unwrap();
    });
    tokio::select! {
        turn = review.send(question, FIRST, None) => panic!("unexpected completed turn: {turn:?}"),
        stream = pending => drop(stream.unwrap()),
    }
    blocked.join().unwrap();
}

#[tokio::test]
async fn an_interrupted_synthesis_keeps_the_supplemental_abstract_without_querying_again() {
    let review = Review::configured().await;
    let mcp = two_pubmed_papers(&review, Some(json!(SECOND_ABSTRACT)));
    let route = review.model(vec![SELECT]);
    interrupt_at_next_request(&review, QUESTION, &review.provider, route).await;
    mcp.join().unwrap();

    let store = ChatStore::new(review.directory.path().into());
    let (_, saved) = store.load().await.unwrap();
    review
        .assert_receipt_intent(saved.history().last().unwrap(), Some("synthesize"))
        .await;
    let cursor = saved.literature_cursor_for_receipt(None, FIRST).unwrap();
    assert_eq!(
        cursor["state"]["collected"]["evidence"][1]["text"],
        SECOND_ABSTRACT
    );

    let model = review.model(vec![r#"{"answer":"两篇已核对的摘要见 [1] 和 [2]。"}"#]);
    let turn = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    let requests = model.join().unwrap();
    let row = &requests[0]["context"]["observations"][1];
    assert_eq!(row["id"], 2);
    assert_eq!(row["text"], SECOND_ABSTRACT);
    assert_eq!(row["bibliography"]["journal"], "Supplement journal");
    assert_eq!(turn.agent_run.unwrap().tool_calls, 0);
    assert!(turn.answer.contains("两篇已核对的摘要见 [1] 和 [2]"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_inflight_first_supplement_precedes_available_topic_pages() {
    let review = Review::configured().await;
    let route = review.model(vec![SELECT]);
    let page = review.page(0, 2, 5);
    interrupt_at_next_request(&review, QUESTION, &review.connector, page).await;
    route.join().unwrap();

    let store = ChatStore::new(review.directory.path().into());
    let (_, saved) = store.load().await.unwrap();
    let cursor = saved.literature_cursor_for_receipt(None, FIRST).unwrap();
    assert_eq!(cursor["state"]["progress"]["has_more"], true);
    review
        .assert_receipt_intent(saved.history().last().unwrap(), Some("review_abstracts"))
        .await;

    let connector = review.connector.try_clone().unwrap();
    let lookup = thread::spawn(move || {
        serve_pages(
            connector,
            vec![],
            Some((&["102"], supplemental_metadata(&["102"]))),
            5,
        );
    });
    let model = review.model(vec![r#"{"answer":"摘要见 [1] 和 [2]。"}"#]);
    let turn = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    lookup.join().unwrap();
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert_eq!(model.join().unwrap()[0]["context"]["source_count"], 2);
    review.assert_receipt_intent(&turn, Some("search")).await;
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn interrupting_the_second_supplement_resumes_with_only_the_missing_abstract() {
    let review = review_for_eight_abstracts().await;
    let connector = review.connector.try_clone().unwrap();
    let first_batch = thread::spawn(move || serve_first_seven_abstracts(connector));
    let model = review.model(vec![SELECT, r#"{"action":"read_next","count":3}"#]);
    interrupt_at_next_request(&review, EIGHT_ABSTRACTS, &review.connector, first_batch).await;
    model.join().unwrap();

    let store = ChatStore::new(review.directory.path().into());
    let (_, saved) = store.load().await.unwrap();
    let checkpoint = saved.history().last().unwrap();
    review
        .assert_receipt_intent(checkpoint, Some("review_abstracts"))
        .await;
    assert!(checkpoint.answer.contains("核对已收录文献的摘要"));
    let cursor = saved.literature_cursor_for_receipt(None, FIRST).unwrap();
    assert_eq!(
        cursor["state"]["collected"]["evidence"][6]["text"],
        "Verified abstract for PMID 107."
    );

    // Stop a normal continuation while the remaining lookup is still in flight.
    let endpoint = format!("http://{}/mcp", review.connector.local_addr().unwrap());
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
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
    let connector = review.connector.try_clone().unwrap();
    let (arrived, pending) = tokio::sync::oneshot::channel();
    let holding = thread::spawn(move || arrived.send(connector.accept().unwrap().0).unwrap());
    let (stopped, held) = tokio::join!(
        FIXTURE_ENDPOINT.scope(
            endpoint,
            agent.continue_from_receipt("继续检索", Some(NEXT_TURN), FIRST)
        ),
        async {
            let stream = tokio::time::timeout(Duration::from_secs(6), pending)
                .await
                .unwrap()
                .unwrap();
            assert!(store.stop_research(NEXT_TURN));
            stream
        }
    );
    drop(held);
    holding.join().unwrap();
    let stopped = stopped.unwrap();
    assert!(stopped.answer.contains("核对已收录文献的摘要"));
    assert_eq!(
        stopped.agent_run.unwrap().stop_reason,
        StopReason::UserStopped
    );
    review
        .assert_receipt_intent(&stopped, Some("review_abstracts"))
        .await;

    let connector = review.connector.try_clone().unwrap();
    let missing = thread::spawn(move || serve_last_abstract(connector));
    let model = review.model(vec![r#"{"answer":"八篇摘要已核对，最新一篇见 [8]。"}"#]);
    let turn = review
        .send_from("继续检索", LAST, None, Some(NEXT_TURN))
        .await
        .unwrap();
    let requests = model.join().unwrap();
    missing.join().unwrap();
    let rows = requests[0]["context"]["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|row| row["level"] == "摘要"));
    assert_eq!(rows[7]["text"], "Verified abstract for PMID 108.");
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert_no_calls(&review.connector);
}
