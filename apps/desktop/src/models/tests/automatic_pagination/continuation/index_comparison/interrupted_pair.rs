use super::*;

#[tokio::test]
async fn reaching_a_one_paper_limit_preserves_the_unfinished_second_index_after_interruption() {
    let review = configured(2).await;
    let scenario = async {
        let route = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;
        let model = review.model(vec![route]);
        let listener = review.connector.try_clone().unwrap();
        let (arrived, secondary_in_progress) = tokio::sync::oneshot::channel();
        let blocked = thread::spawn(move || arrived.send(listener.accept().unwrap().0).unwrap());
        tokio::select! {
            turn = review.send("请从 Crossref 和 PubMed 查 liver cancer 相关论文，只要1篇。", FIRST, None) => {
                panic!("unexpected completed turn: {turn:?}");
            }
            stream = secondary_in_progress => drop(stream.unwrap()),
        }
        blocked.join().unwrap();
        model.join().unwrap();
        CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));

        let missing_index = pubmed(&review, 0, 1, 1, 1);
        let model = comparison_model(&review);
        let resumed = review.send("继续检索", NEXT_TURN, None).await.unwrap();
        assert_eq!(
            resumed.agent_run.unwrap().tool_calls,
            1,
            "{}",
            resumed.answer
        );
        assert_eq!(providers(&resumed, 1), ["crossref", "pubmed"]);
        assert_eq!(
            resumed
                .research_tool
                .as_ref()
                .unwrap()
                .source_providers
                .len(),
            1
        );
        assert_eq!(
            model.join().unwrap().last().unwrap()["context"]["source_count"],
            1
        );
        missing_index.join().unwrap();
        CROSSREF_CALLS.with(|n| assert_eq!(*n.borrow(), 1));
        assert_no_calls(&review.connector);
    };
    CROSSREF_CALLS
        .scope(
            RefCell::new(0),
            SEARCH_PAGE_FIXTURE.scope(crossref, scenario),
        )
        .await;
}
