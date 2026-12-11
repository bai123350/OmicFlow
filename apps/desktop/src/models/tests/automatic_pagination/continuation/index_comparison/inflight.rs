use super::*;

fn five_crossref_records(source: &str, args: &Value) -> Value {
    let mut page = crossref(source, args);
    let rows = page["records"].as_array_mut().unwrap();
    for suffix in ["c", "d"] {
        let doi = format!("10.1234/extra-{suffix}");
        rows.push(
            json!({"id":doi, "title":format!("Only in Crossref {}", suffix.to_uppercase()),
            "url":format!("https://doi.org/{doi}")}),
        );
    }
    page["total"] = json!(5);
    page
}

async fn interrupt_before_reply(review: &Review, question: &str, primary_total: usize) {
    let first_page = pubmed(review, 0, 5, 5, primary_total);
    let provider = review.provider.try_clone().unwrap();
    let (arrived, waiting_for_model) = tokio::sync::oneshot::channel();
    let first_model = thread::spawn(move || {
        mock_exchange(&provider, "200 OK", |_, _| reply(ROUTE, "stop").to_string());
        let (held_response, _) = provider.accept().unwrap();
        arrived.send(held_response).unwrap();
    });
    // Dropping the whole host future bypasses both cooperative stop and the final chat save.
    let held_response = tokio::select! {
        turn = review.send(question, FIRST, None) => panic!("unexpected completed turn: {turn:?}"),
        stream = waiting_for_model => stream.unwrap(),
    };
    drop(held_response);
    first_model.join().unwrap();
    first_page.join().unwrap();
    CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
}

fn assert_first_nine(turn: &ChatTurn) {
    assert_eq!(providers(turn, 1), ["crossref", "pubmed"]);
    for id in 1..=5 {
        assert!(turn
            .answer
            .contains(&format!("[{id}] PubMed article {}", 100 + id)));
    }
    for (id, suffix) in (6..=9).zip(["A", "B", "C", "D"]) {
        assert!(turn
            .answer
            .contains(&format!("[{id}] Only in Crossref {suffix}")));
        assert_eq!(providers(turn, id), ["crossref"]);
    }
    CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1, "successful Crossref page repeated"));
}

#[tokio::test]
async fn reopening_an_interrupted_search_resumes_after_both_committed_first_pages() {
    let review = configured(2).await;
    let scenario = async {
        let question = "请从 PubMed 和 Crossref 检索 11 篇 liver cancer 论文";
        interrupt_before_reply(&review, question, 15).await;
        let next_page = pubmed(&review, 5, 2, 2, 15);
        let next_model = comparison_model(&review);
        // send reopens the database and constructs a new DesktopAgent on each call.
        let resumed = review.send("继续检索", NEXT_TURN, None).await.unwrap();
        assert_eq!(
            resumed.agent_run.unwrap().tool_calls,
            1,
            "{}",
            resumed.answer
        );
        assert_first_nine(&resumed);
        assert!(resumed.answer.contains("[10] PubMed article 106"));
        assert!(resumed.answer.contains("[11] PubMed article 107"));
        assert_eq!(
            resumed
                .research_tool
                .as_ref()
                .unwrap()
                .source_providers
                .len(),
            11
        );
        next_page.join().unwrap();
        assert_eq!(
            next_model.join().unwrap().last().unwrap()["context"]["source_count"],
            11
        );
        assert_no_calls(&review.connector);
    };
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(five_crossref_records, scenario),
        )
        .await;
}

#[tokio::test]
async fn the_interrupted_receipt_delivers_nine_papers_after_both_indexes_are_exhausted() {
    let review = configured(2).await;
    let scenario = async {
        let question = "请从 PubMed 和 Crossref 检索 9 篇 liver cancer 论文";
        interrupt_before_reply(&review, question, 5).await;
        let store = ChatStore::new(review.directory.path().into());
        let chat = store.active_transcript(None).await.unwrap();
        let saved = chat.history().last().unwrap();
        review
            .assert_receipt_intent(saved, Some("synthesize"))
            .await;
        assert!(saved.answer.contains("整理"));
        let model = comparison_model(&review);
        let resumed = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        assert_eq!(resumed.agent_run.unwrap().tool_calls, 0);
        assert_first_nine(&resumed);
        assert_eq!(
            resumed
                .research_tool
                .as_ref()
                .unwrap()
                .source_providers
                .len(),
            9
        );
        assert!(!resumed.research_tool.as_ref().unwrap().can_continue);
        assert!(resumed.answer.contains("本次对照"), "{}", resumed.answer);
        assert_eq!(
            model.join().unwrap().last().unwrap()["context"]["source_count"],
            9
        );
        assert_no_calls(&review.connector);
    };
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(five_crossref_records, scenario),
        )
        .await;
}

#[tokio::test]
async fn a_model_finished_search_resumes_synthesis_without_querying_another_page() {
    use std::io::BufRead;

    let review = configured(3).await;
    let question = "只用 Crossref 查找 liver cancer 论文举例";
    let route = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"}}"#;
    let decisions = review.model(vec![route, FINISH]);
    let provider = review.provider.try_clone().unwrap();
    let (reached, synthesis) = tokio::sync::oneshot::channel();
    let server = thread::spawn(move || {
        let requests = decisions.join().unwrap();
        let paging = &requests[1]["context"];
        assert_eq!(paging["can_read_next"], true);
        assert!(
            paging["minimum_sources"].as_u64().unwrap() <= paging["source_count"].as_u64().unwrap()
        );
        assert!(paging["maximum_sources"].is_null());

        let (stream, _) = provider.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = std::io::BufReader::new(&stream);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut header).unwrap(), 0);
        }
        let body = serde_json::Deserializer::from_reader(reader)
            .into_iter::<Value>()
            .next()
            .unwrap()
            .unwrap();
        let input: Value =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert!(
            input["context"]["observations"].is_array()
                && input["context"].get("pages_read").is_none()
        );
        reached.send(stream).unwrap();
    });
    let initial = SEARCH_PAGE_FIXTURE.scope(|source, args| {
        assert_eq!(source, "crossref");
        assert!(args.get("page_index").is_none());
        json!({"records":[{"id":"10.1234/initial","title":"First paper","url":"https://doi.org/10.1234/initial"}],
               "total":20,"has_more":true})
    }, review.send(question, FIRST, None));
    let waiting = tokio::select! {
        result = initial => panic!("unexpected finished turn: {result:?}"),
        waiting = synthesis => waiting.unwrap(),
    };
    drop(waiting);
    server.join().unwrap();

    let model = review.model(vec![r#"{"answer":"初次检索已取得来源 [1]。"}"#]);
    let resumed = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| panic!("finished retrieval unexpectedly queried {source}: {args}"),
            review.send_from("继续检索", NEXT_TURN, None, Some(FIRST)),
        )
        .await
        .unwrap();
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 0);
    assert_eq!(providers(&resumed, 1), ["crossref"]);
    assert_eq!(model.join().unwrap()[0]["context"]["source_count"], 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn interrupting_the_secondary_request_preserves_the_first_committed_index() {
    let review = configured(2).await;
    let scenario = async {
        let route = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;
        let model = review.model(vec![route]);
        let listener = review.connector.try_clone().unwrap();
        let (arrived, secondary_in_progress) = tokio::sync::oneshot::channel();
        let stalled_pubmed =
            thread::spawn(move || arrived.send(listener.accept().unwrap().0).unwrap());
        let held_response = tokio::select! {
            turn = review.send("请从 Crossref 和 PubMed 检索 10 篇 liver cancer 文献", FIRST, None) => {
                panic!("unexpected completed turn: {turn:?}");
            }
            stream = secondary_in_progress => stream.unwrap(),
        };
        drop(held_response);
        stalled_pubmed.join().unwrap();
        model.join().unwrap();
        CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));

        let missing_page = pubmed(&review, 0, 5, 5, 5);
        let model = comparison_model(&review);
        let resumed = review.send("继续检索", NEXT_TURN, None).await.unwrap();
        assert_eq!(
            resumed.agent_run.unwrap().tool_calls,
            1,
            "{}",
            resumed.answer
        );
        assert_eq!(providers(&resumed, 1), ["crossref", "pubmed"]);
        assert!(resumed.answer.contains("[5] Only in Crossref D"));
        assert!(resumed.answer.contains("[9] PubMed article 105"));
        assert_eq!(
            model.join().unwrap().last().unwrap()["context"]["source_count"],
            9
        );
        missing_page.join().unwrap();
        CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
        assert_no_calls(&review.connector);
    };
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(five_crossref_records, scenario),
        )
        .await;
}
