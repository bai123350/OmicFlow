use super::*;

#[tokio::test]
async fn summary_keeps_original_numbers_across_exclusions_and_link_replay() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let summary = review
        .send(
            "总结这些检索结果中的第2至4条，排除第3条，不要联网",
            NEXT_TURN,
            PROJECT,
        )
        .await
        .unwrap();
    assert_eq!(
        summary.source_urls,
        [first.source_urls[1].clone(), first.source_urls[3].clone()]
    );
    let links = review.send(LINKS, LAST, PROJECT).await.unwrap();
    assert_eq!(links.source_urls, summary.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn plain_answers_about_directions_do_not_change_the_selected_rows() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"第一个和第三个方向各有一条。"}"#,
    ]);
    review
        .send("第一个和第三个方向各有几条？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        model.join().unwrap()[0]["context"]["previous_sources"]["count"],
        4
    );
    let links = review.send(LINKS, LAST, PROJECT).await.unwrap();
    assert_eq!(links.source_urls, first.source_urls);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn ranges_exclusions_and_explicit_reselection_keep_the_receipt_ids() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let links = review
        .send("把第 2 条到第 4 条数据集的链接给我", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls[1..4]);

    let intro = review
        .send("除了第3条，离线介绍其余数据集", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        intro.source_urls,
        [first.source_urls[1].clone(), first.source_urls[3].clone()]
    );

    let links = review
        .send("给我第1、3、99条数据集的链接", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        links.source_urls,
        [first.source_urls[0].clone(), first.source_urls[2].clone()]
    );
    assert!(links.answer.contains("未找到的编号有 99"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_explicit_list_limits_the_model_window_and_carries_into_followups() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"标题没有明确给出物种。"}"#,
    ]);
    review
        .send("第1、3条数据集的物种相同吗？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let sources = &calls[0]["context"]["previous_sources"];
    assert_eq!(sources["count"], 2);
    assert_eq!(sources["records"][0]["id"], 1);
    assert_eq!(sources["records"][1]["id"], 3);
    let links = review
        .send("除了第1条，其余链接给我", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls[2..3]);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_compound_model_citation_cannot_silently_add_an_unselected_row() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss_sources","ids":[1,3],"message":"见 [1–3]。"}"#,
    ]);
    let error = review
        .send("哪些涉及空间信息？", NEXT_TURN, PROJECT)
        .await
        .unwrap_err();
    assert!(error.contains("编号"), "{error}");
    model.join().unwrap();
    let links = review.send(LINKS, LAST, PROJECT).await.unwrap();
    assert_eq!(links.source_urls, first.source_urls);
    assert_no_calls(&review.connector);
}
