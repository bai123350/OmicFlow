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
async fn interrupting_the_second_supplement_resumes_with_only_the_missing_abstract() {
    let review = review_for_eight_abstracts().await;
    let connector = review.connector.try_clone().unwrap();
    let first_batch = thread::spawn(move || serve_first_seven_abstracts(connector));
    let model = review.model(vec![SELECT, r#"{"action":"read_next","count":3}"#]);
    interrupt_at_next_request(&review, EIGHT_ABSTRACTS, &review.connector, first_batch).await;
    model.join().unwrap();

    let store = ChatStore::new(review.directory.path().into());
    let (_, saved) = store.load().await.unwrap();
    let cursor = saved.literature_cursor_for_receipt(None, FIRST).unwrap();
    assert_eq!(
        cursor["state"]["collected"]["evidence"][6]["text"],
        "Verified abstract for PMID 107."
    );

    let connector = review.connector.try_clone().unwrap();
    let missing = thread::spawn(move || serve_last_abstract(connector));
    let model = review.model(vec![r#"{"answer":"八篇摘要已核对，最新一篇见 [8]。"}"#]);
    let turn = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    let requests = model.join().unwrap();
    missing.join().unwrap();
    let rows = requests[0]["context"]["observations"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|row| row["level"] == "摘要"));
    assert_eq!(rows[7]["text"], "Verified abstract for PMID 108.");
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert_no_calls(&review.connector);
}
