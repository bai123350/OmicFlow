use super::*;

#[tokio::test]
async fn offline_summary_of_all_links_keeps_the_original_reopenable() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    let question = "总结这些检索结果，不要联网";
    let summary = review.send(question, LAST, PROJECT).await.unwrap();
    assert_ne!(summary.mode, "replay");
    assert_eq!(summary.source_urls, first.source_urls);
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    chat.record_research("unrelated", "unrelated".into());
    store.save(revision, chat).await.unwrap();
    let second = review.send(question, AGAIN, PROJECT).await.unwrap();
    assert_eq!(second.source_urls, first.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn summary_uses_the_selected_original_ids_and_keeps_the_same_scope_for_links() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review
        .send("给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let model = review.model(vec![r#"{"answer":"第 2 条题名涉及空间转录组 [2]。"}"#]);
    let summary = review
        .send("总结这些检索结果", LAST, PROJECT)
        .await
        .unwrap();
    let packets = model.join().unwrap();
    let context = &packets[0]["context"];
    assert_eq!(context["source_count"], 1);
    assert_eq!(context["observations"].as_array().unwrap().len(), 1);
    assert_eq!(context["observations"][0]["id"], 2);
    assert!(summary.answer.contains("第 2 条题名"), "{}", summary.answer);
    assert_eq!(summary.source_urls, first.source_urls[1..2]);
    let links = review
        .send("把这些的链接给我", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls[1..2]);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_empty_selection_never_summarizes_the_unfiltered_task() {
    let review = configured(4).await;
    lookup(&review).await;
    review
        .send("第99个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let error = review
        .send("总结这些检索结果", LAST, PROJECT)
        .await
        .unwrap_err();
    assert!(error.contains("编号") || error.contains("选择"));
    assert_no_calls(&review.provider);
}
