use super::*;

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
