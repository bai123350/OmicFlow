use super::*;

#[tokio::test]
async fn offline_followups_reuse_only_the_selected_records_after_reopening() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    for (question, id) in [
        ("别联网，给我第2个数据集的链接", NEXT_TURN),
        ("无需联网，逐条介绍这些数据集", LAST),
        ("不要联网，总结这些检索结果", AGAIN),
    ] {
        let turn = SEARCH_PAGE_FIXTURE
            .scope(
                |_, _| panic!("offline request reached a repository"),
                review.send(question, id, PROJECT),
            )
            .await
            .unwrap();
        assert_eq!(turn.user, question);
        assert_eq!(turn.source_urls, first.source_urls[1..2], "{question}");
        if let Some(run) = turn.agent_run {
            assert_eq!(run.stop_reason, StopReason::LocalOnly);
            assert_eq!(run.iterations, 0);
            assert_eq!(run.tool_calls, 0);
        }
    }
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn offline_restriction_precedes_model_planning_and_public_search_even_without_a_noun() {
    let review = configured(4).await;
    lookup(&review).await;
    for (question, id) in [
        ("不要联网，比较一下这些的用途", NEXT_TURN),
        ("每类至少找3个，别联网", LAST),
        ("PubMed检索：cancer，不要联网", AGAIN),
    ] {
        let error = SEARCH_PAGE_FIXTURE
            .scope(
                |_, _| panic!("offline request reached a repository"),
                review.send(question, id, PROJECT),
            )
            .await
            .unwrap_err();
        assert!(error.contains("未联网"), "{question}: {error}");
    }
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);

    // A restriction applies to one turn. Asking to reuse earlier results
    // still allows a model answer and must not trigger a fresh retrieval.
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"按已保存的题名比较。"}"#,
    ]);
    review
        .send("不要重新检索，比较一下这些的用途", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let requests = provider.join().unwrap();
    assert_eq!(requests[0]["context"]["previous_sources"]["count"], 4);
    assert_no_calls(&review.connector);
}
