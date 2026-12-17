use super::*;

#[tokio::test]
async fn plain_answer_then_reformat_retains_only_verified_ids() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"根据标题，原编号第 2 条和第 3 条属于空间组学。"}"#,
        r#"{"action":"discuss","message":"| 类型 | 内容 |\n|--|--|\n| 空间 | RNA 和蛋白 |"}"#,
    ]);
    review
        .send("哪两份是空间组学？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review.send("换成表格", LAST, PROJECT).await.unwrap();
    let calls = model.join().unwrap();
    let focus = &calls[1]["context"]["previous_sources"];
    assert_eq!(focus["count"], 2);
    assert_eq!(focus["records"][0]["id"], 2);
    assert_eq!(focus["records"][1]["id"], 3);
    let links = review
        .send("把这些的链接给我", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls[1..3]);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn clarification_retains_selection_and_pending_question_across_reloads() {
    let review = configured(4).await;
    lookup(&review).await;
    review
        .send("把第2个和第3个数据集的链接给我", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"action":"clarify","message":"你想看哪种组织？"}"#,
        r#"{"action":"discuss","message":"标题没有写明组织。"}"#,
    ]);
    review
        .send("哪些可以当对照？", LAST, PROJECT)
        .await
        .unwrap();
    review.send("胃组织", AGAIN, PROJECT).await.unwrap();
    let calls = model.join().unwrap();
    let ctx = &calls[1]["context"];
    assert_eq!(ctx["previous_sources"]["count"], 2);
    assert_eq!(
        ctx["previous_sources"]["dataset_task"]["directions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(ctx["previous_sources"]["awaiting_clarification"], true);
    assert!(ctx["recent_dialogue"].to_string().contains("想看哪种组织"));
    assert!(!ctx.to_string().contains("doi.org"));
}

#[tokio::test]
async fn mismatched_citations_do_not_replace_the_selection() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss_sources","ids":[2],"message":"答案是 [3]。"}"#,
    ]);
    let error = review
        .send("哪些属于空间组学？", NEXT_TURN, PROJECT)
        .await
        .unwrap_err();
    assert!(error.contains("编号"));
    model.join().unwrap();
    let links = review.send("这些的链接", LAST, PROJECT).await.unwrap();
    assert_eq!(links.source_urls.len(), 4);
}

#[tokio::test]
async fn paper_links_never_substitute_datasets() {
    let review = configured(4).await;
    lookup(&review).await;
    let reply = review
        .send("给我前面的论文链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert!(reply.source_urls.is_empty());
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn original_numbers_resolve_even_outside_the_last_projection() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review
        .send("给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let reply = review
        .send("请给我第 1 个和第4个数据集的链接", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        reply.source_urls,
        [first.source_urls[0].clone(), first.source_urls[3].clone()]
    );
    assert_no_calls(&review.provider);
}
