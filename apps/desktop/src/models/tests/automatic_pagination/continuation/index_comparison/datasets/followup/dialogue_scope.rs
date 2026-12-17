use super::*;

#[tokio::test]
async fn explanation_survives_links_and_clarification_only_for_the_same_selection() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let provider = review.model(vec![
        r#"{"items":[{"id":2,"purpose":"可以寻找组织不同区域各自活跃的基因。"}]}"#,
        r#"{"action":"clarify","message":"请问翻译成哪种语言？"}"#,
        r#"{"action":"discuss","message":"Compare active genes across tissue regions."}"#,
        r#"{"action":"discuss","message":"新的记录不带有前面的解释。"}"#,
    ]);
    let question = "请介绍上面的第2个数据集";
    review.send(question, NEXT_TURN, PROJECT).await.unwrap();
    let urls = review.send("给我这些的链接", LAST, PROJECT).await.unwrap();
    assert_eq!(urls.source_urls, first.source_urls[1..2]);
    review
        .send("把刚才那句说明翻译一下", AGAIN, PROJECT)
        .await
        .unwrap();
    review
        .send("英语", "00000000-0000-4000-8000-000000000213", PROJECT)
        .await
        .unwrap();
    review
        .send(
            "第3条的链接",
            "00000000-0000-4000-8000-000000000214",
            PROJECT,
        )
        .await
        .unwrap();
    review
        .send("这个呢", "00000000-0000-4000-8000-000000000215", PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    for call in &calls[1..=2] {
        let sources = &call["context"]["previous_sources"];
        assert_eq!(sources["discussion"]["question"], question);
        assert!(sources["discussion"]["reply"]
            .as_str()
            .unwrap()
            .contains("各自活跃的基因"));
        assert_eq!(sources["records"][0]["id"], 2);
        assert!(!call.to_string().contains("doi.org"));
    }
    let changed = &calls[3]["context"]["previous_sources"];
    assert_eq!(changed["records"][0]["id"], 3);
    assert!(changed.get("discussion").is_none());
}

#[tokio::test]
async fn a_one_turn_history_does_not_send_an_older_explanation_after_a_link() {
    let review = configured(4).await;
    lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    let provider = review.model(vec![
        r#"{"items":[{"id":2,"purpose":"仅在介绍时出现的说明。"}]}"#,
        r#"{"action":"discuss","message":"根据题名回答。"}"#,
    ]);
    review
        .send("请介绍上面的第2个数据集", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review.send("给我这些的链接", LAST, PROJECT).await.unwrap();
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":1,"compact":true}),
        )
        .await
        .unwrap();
    crate::session_context::scope(&store, review.send("这是什么类型", AGAIN, PROJECT))
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    let sources = &calls[1]["context"]["previous_sources"];
    assert_eq!(sources["records"][0]["id"], 2);
    assert!(sources.get("discussion").is_none());
    assert!(!calls[1].to_string().contains("仅在介绍时"));
}

#[tokio::test]
async fn dialogue_follows_its_project_across_reopened_sessions() {
    let review = configured(4).await;
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"这里用 ORCHID47 作为内部代号。"}"#,
        r#"{"action":"discuss","message":"这是另一项 SHELL92 研究。"}"#,
        r#"{"action":"discuss","message":"代号是 ORCHID47。"}"#,
        r#"{"action":"discuss","message":"还没有代号。"}"#,
    ]);
    review
        .send("给这项研究起个代号", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review
        .send("换一种说法", LAST, Some("other"))
        .await
        .unwrap();
    review.send("代号是什么", AGAIN, PROJECT).await.unwrap();
    review
        .send("请重复一次", "00000000-0000-4000-8000-000000000211", None)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    assert_eq!(calls[1]["context"]["recent_dialogue"], json!([]));
    let back = calls[2]["context"]["recent_dialogue"].to_string();
    assert!(back.contains("ORCHID47") && !back.contains("SHELL92"));
    assert_eq!(calls[3]["context"]["recent_dialogue"], json!([]));
}

#[tokio::test]
async fn explicit_and_model_topic_changes_end_only_the_previous_discussion() {
    let review = configured(4).await;
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"旧话题 A"}"#,
        r#"{"action":"discuss","message":"能量守恒 B"}"#,
        r#"{"action":"new_topic","message":"降水 C"}"#,
        r#"{"action":"discuss","message":"例如雨。"}"#,
    ]);
    review.send("谈谈动力学", NEXT_TURN, PROJECT).await.unwrap();
    review
        .send("换个话题，解释热力学", LAST, PROJECT)
        .await
        .unwrap();
    review.send("谈谈气象学", AGAIN, PROJECT).await.unwrap();
    review
        .send("举个例子", "00000000-0000-4000-8000-000000000212", PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    assert_eq!(calls[1]["context"]["recent_dialogue"], json!([]));
    assert_eq!(
        calls[2]["context"]["recent_dialogue"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(calls[2]["context"]["recent_dialogue"][0]["reply"]
        .as_str()
        .unwrap()
        .ends_with("能量守恒 B"));
    assert_eq!(
        calls[3]["context"]["recent_dialogue"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(calls[3]["context"]["recent_dialogue"][0]["reply"]
        .as_str()
        .unwrap()
        .ends_with("降水 C"));
}

#[tokio::test]
async fn the_middle_of_a_recent_answer_survives_when_there_is_room() {
    let review = configured(4).await;
    let answer = format!("{}ORCHID47{}", "前".repeat(225), "后".repeat(225));
    let provider = review.model(vec![
        json!({"action":"discuss","message":answer}).to_string(),
        json!({"action":"discuss","message":"代号是 ORCHID47。"}).to_string(),
    ]);
    review
        .send("请给一段详细说明", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review
        .send("上一条的代号是什么", LAST, PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    assert!(calls[1]["context"]["recent_dialogue"][0]["reply"]
        .as_str()
        .unwrap()
        .ends_with(&answer));
}
