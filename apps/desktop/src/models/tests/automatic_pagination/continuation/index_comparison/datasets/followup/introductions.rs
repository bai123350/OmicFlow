use super::*;

const ASK: &str = "每个数据集是干嘛的，简单介绍下1";
const CORRECT: &str = "上面的数据集";
const REPEAT: &str = "就是这些数据集给我介绍一下";

fn complete(turn: &ChatTurn, first: &ChatTurn) {
    assert_eq!(turn.source_urls, first.source_urls, "{}", turn.answer);
    for (i, url) in first.source_urls.iter().enumerate() {
        let number = format!("[{}] ", i + 1);
        let row = turn
            .answer
            .split("\n\n")
            .find(|b| b.starts_with(&number))
            .unwrap();
        assert!(
            row.contains(url) && row.chars().filter(|c| ('一'..='龥').contains(c)).count() >= 8,
            "{row}"
        );
    }
}

#[tokio::test]
async fn dataset_intro_local_reopens_each_screenshot_turn_and_follows_the_selected_item() {
    let mut review = configured(4).await;
    let first = lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    review.selection = ModelPicker::default()
        .select(&store, ModelSelection::local())
        .await
        .unwrap();
    review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    for (i, q) in [ASK, CORRECT, REPEAT].into_iter().enumerate() {
        let id = format!("00000000-0000-4000-8000-00000000031{i}");
        let turn = review.send(q, &id, PROJECT).await.unwrap();
        complete(&turn, &first);
        assert!(turn.answer.contains("蛋白质") && turn.answer.contains("遗传"));
        assert_eq!(
            review.send(q, &id, PROJECT).await.unwrap().answer,
            turn.answer
        );
    }
    review
        .send("请把上面第 2 个数据集的 DOI 给我", LAST, PROJECT)
        .await
        .unwrap();
    let one = review
        .send("这个数据集有什么用", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(one.source_urls, first.source_urls[1..2]);
    assert!(one.answer.contains("[2] ") && !one.answer.contains("[1] "));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_uses_numbered_titles_in_batches_and_fills_missing_items_locally() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(2),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    let model = review.model(vec![
        r#"{"items":[{"id":2,"purpose":"用来查看组织各处的基因表达。"},{"id":1,"purpose":"用来分辨不同类型的细胞。"}]}"#,
        r#"{"items":[{"id":3,"purpose":"用来查看组织里面的蛋白质分布。"},{"id":4,"purpose":"https://invalid.example/fiction"}]}"#,
    ]);
    let turn = review.send(ASK, LAST, PROJECT).await.unwrap();
    complete(&turn, &first);
    assert!(!turn.answer.contains("invalid.example"));
    assert!(turn.answer.contains("用来分辨不同类型的细胞") && turn.answer.contains("遗传"));
    assert_eq!(turn.agent_run.unwrap().iterations, 2);
    for (i, request) in model.join().unwrap().iter().enumerate() {
        assert_eq!(request["question"], ASK);
        let context = &request["context"];
        assert_eq!(context["records"].as_array().unwrap().len(), 2);
        assert_eq!(context["records"][0]["id"], 2 * i + 1);
        for field in [
            "research_extensions",
            "recent_dialogue",
            "hosts",
            "project_instructions",
        ] {
            assert!(context.get(field).is_none());
        }
        assert!(!request.to_string().contains("doi.org"));
    }
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_preserves_grouping_and_language_across_batches() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(2),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"items":[{"id":1,"group":"Other","purpose":"Compare cells."},{"id":2,"group":"Spatial","purpose":"Map RNA."}]}"#,
        r#"{"items":[{"id":3,"group":"Spatial","purpose":"Map proteins."},{"id":4,"group":"Other","purpose":"Study associations."}]}"#,
    ]);
    let q = "每个数据集用英语介绍，按是否有空间信息分组";
    let turn = review.send(q, NEXT_TURN, PROJECT).await.unwrap();
    assert_eq!(turn.agent_run.as_ref().unwrap().iterations, 2);
    for request in model.join().unwrap() {
        assert_eq!(request["question"], q);
        assert!(!request.to_string().contains("doi.org"));
    }
    let (other, spatial) = turn.answer.split_once("Spatial").unwrap();
    assert!(other.contains("Other") && other.contains("Compare cells."));
    assert!(other.contains("Study associations.") && !other.contains("Map RNA."));
    assert!(spatial.contains("Map RNA.") && spatial.contains("Map proteins."));
    assert_eq!(turn.answer.matches("Spatial").count(), 1);
    for url in first.source_urls {
        assert_eq!(turn.answer.matches(&url).count(), 1);
    }
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_resolves_multiple_original_ids_after_a_selection_and_keeps_the_new_scope() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review
        .send("给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"items":[{"id":1,"group":"https://invalid.example","purpose":"按表达区分细胞。"},{"id":3,"purpose":"比较不同区域的蛋白质水平。"}]}"#,
    ]);
    let q = "请用表格分别介绍第1个和第3个数据集，重点说明物种";
    let turn = review.send(q, LAST, PROJECT).await.unwrap();
    assert_eq!(turn.agent_run.as_ref().unwrap().iterations, 1);
    let call = &model.join().unwrap()[0];
    assert_eq!(call["question"], q);
    let records = call["context"]["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["id"], 1);
    assert_eq!(records[1]["id"], 3);
    assert!(turn.answer.contains("| [1] |") && turn.answer.contains("| [3] |"));
    assert!(!turn.answer.contains("invalid.example"));
    let links = review
        .send("把这些的链接给我", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        links.source_urls,
        [first.source_urls[0].clone(), first.source_urls[2].clone()]
    );
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_offline_reports_missing_ids_without_widening_the_selection() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let turn = review
        .send("不联网，分别介绍[3]和[99]的数据集", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert!(turn.answer.contains("未找到的编号有 99"));
    assert_eq!(turn.source_urls, first.source_urls[2..3]);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_handles_a_failed_model_and_never_retries_against_a_search_engine() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    let server = review.provider.try_clone().unwrap();
    let peer = thread::spawn(move || {
        mock_exchange(&server, "504 Gateway Timeout", |_, _| "timeout".into())
    });
    let turn = review.send(REPEAT, LAST, PROJECT).await.unwrap();
    peer.join().unwrap();
    complete(&turn, &first);
    assert!(turn.answer.contains("本地") && turn.answer.contains("标题"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_intro_never_sends_disabled_history_or_uses_a_different_project() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":0,"compact":true}),
        )
        .await
        .unwrap();
    let local = crate::session_context::scope(&store, review.send(ASK, NEXT_TURN, PROJECT))
        .await
        .unwrap();
    complete(&local, &first);
    let other = review.send(REPEAT, LAST, Some("another")).await.unwrap();
    assert!(other.source_urls.is_empty() && !other.answer.contains("reference dataset"));
    assert_no_calls(&review.provider);
}
