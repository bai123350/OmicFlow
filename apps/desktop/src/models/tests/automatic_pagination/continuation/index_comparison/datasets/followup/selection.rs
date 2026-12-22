use super::*;

async fn read_second_paper(review: &Review, id: &str) {
    let connector = review.connector.try_clone().unwrap();
    let paper = json!({"structuredContent":{"articles":[{
        "identifiers":{"pmid":"102"},"title":"Article 102","abstract":"Second paper abstract."
    }]}});
    let peer = thread::spawn(move || serve_pages(connector, vec![], Some((&["102"], paper)), 0));
    let turn = review.send("读第2篇摘要", id, None).await.unwrap();
    peer.join().unwrap();
    assert!(turn.answer.contains("Second paper abstract."));
    let read = turn.research_tool.unwrap().pubmed_read.unwrap();
    assert_eq!(read.bibliography_request_id, FIRST);
    assert_eq!(read.source_id, 2);
}

#[tokio::test]
async fn pubmed_focus_reuses_only_the_read_paper_for_implicit_links() {
    let review = Review::first_page(10).await;
    read_second_paper(&review, NEXT_TURN).await;
    let links = review.send("给我链接", LAST, None).await.unwrap();
    assert_eq!(links.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/102/"]);
    let other = review.send("给我第4篇的链接", AGAIN, None).await.unwrap();
    assert_eq!(other.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/104/"]);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn pubmed_focus_preserves_numbered_reads_after_a_link_replay() {
    let review = Review::first_page(10).await;
    let links = review
        .send("给我第2篇的链接", NEXT_TURN, None)
        .await
        .unwrap();
    assert_eq!(links.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/102/"]);
    assert!(review
        .send("读第2篇摘要", LAST, Some("other"))
        .await
        .is_err());
    assert_no_calls(&review.connector);
    read_second_paper(&review, AGAIN).await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn pubmed_focus_restores_an_archived_bibliography_only_after_explicit_replay() {
    let review = Review::first_page(10).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    for _ in 0..16 {
        chat.record_job_report("作业状态", "完成".into());
    }
    store.save(revision, chat).await.unwrap();
    assert!(review.send("读第2篇摘要", NEXT_TURN, None).await.is_err());
    assert_no_calls(&review.connector);
    let links = review
        .send("给我前面第2篇论文的链接", LAST, None)
        .await
        .unwrap();
    assert_eq!(links.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/102/"]);
    read_second_paper(&review, AGAIN).await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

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
