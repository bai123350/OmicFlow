use super::*;

const RELATED: &str = "在 NCBI GEO 上找这个方向的数据集";

fn geo(source: &str, args: &Value) -> Value {
    assert_eq!(source, "geo");
    let topic = args["query"].as_str().unwrap();
    assert!(
        matches!(topic, "spatial transcriptomics" | "liver cancer"),
        "{topic}"
    );
    json!({"records":[{"id":"GSE100","title":format!("GSE100 · {topic}"),
        "url":"https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE100"}],"has_more":false})
}

#[tokio::test]
async fn related_datasets_use_the_selected_direction_and_requested_repository() {
    let review = configured(4).await;
    lookup(&review).await;
    review
        .send("给我第2条的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let turn = SEARCH_PAGE_FIXTURE
        .scope(geo, review.send(RELATED, LAST, PROJECT))
        .await
        .unwrap();
    let task = turn.research_tool.unwrap().dataset_search.unwrap();
    assert_eq!(task.groups.len(), 1);
    assert_eq!(task.groups[0].label, "空转");
    assert_eq!(task.repository.as_deref(), Some("geo"));
    let links = review.send("给我链接", AGAIN, PROJECT).await.unwrap();
    assert_eq!(links.source_urls, turn.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn related_datasets_clarify_multiple_directions_then_resolve_a_short_answer() {
    let review = configured(4).await;
    lookup(&review).await;
    let clarify = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("ambiguous search"),
            review.send(RELATED, NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(clarify.action, kagent_core::chat::Action::Clarify);
    assert_eq!(clarify.mode, "local");
    assert!(clarify.answer.contains("空转") && clarify.answer.contains("方向"));
    let invalid = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("out of range"),
            review.send("第九个方向", AGAIN, PROJECT),
        )
        .await
        .unwrap_err();
    assert!(invalid.contains("只有 4 个方向"));
    let turn = SEARCH_PAGE_FIXTURE
        .scope(geo, review.send("第二个方向", LAST, PROJECT))
        .await
        .unwrap();
    assert_eq!(
        turn.research_tool.unwrap().dataset_search.unwrap().groups[0].label,
        "空转"
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn related_datasets_require_enabled_history_source_and_online_request() {
    let review = configured(4).await;
    lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    let query = "在 GEO 上找第二个方向的数据集";
    SEARCH_PAGE_FIXTURE
        .scope(|_, _| panic!("forbidden lookup"), async {
            assert!(review
                .send(&format!("不要联网，{query}"), NEXT_TURN, PROJECT)
                .await
                .is_err());
            crate::research::extensions::ExtensionPreferences::set(&store, "geo", false)
                .await
                .unwrap();
            let error = review.send(query, NEXT_TURN, PROJECT).await.unwrap_err();
            assert!(error.contains("启用"), "{error}");
            crate::research::extensions::ExtensionPreferences::set(&store, "geo", true)
                .await
                .unwrap();
            store
                .write_research_setting(
                    "session_context_preferences",
                    json!({"dialogue":0,"compact":true}),
                )
                .await
                .unwrap();
            let model = review.model(vec![
                r#"{"action":"clarify","message":"请写明要查询的公开主题。"}"#,
            ]);
            let response =
                crate::session_context::scope(&store, review.send(query, NEXT_TURN, PROJECT))
                    .await
                    .unwrap();
            assert_eq!(response.action, kagent_core::chat::Action::Clarify);
            let calls = model.join().unwrap();
            assert_eq!(calls[0]["context"]["recent_dialogue"], json!([]));
            assert!(!calls[0].to_string().contains("空转"));
        })
        .await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn related_datasets_reuse_the_public_literature_query_not_the_title_or_model_answer() {
    let review = Review::first_page(10).await;
    let turn = SEARCH_PAGE_FIXTURE
        .scope(geo, review.send("在 GEO 上找相关数据集", NEXT_TURN, None))
        .await
        .unwrap();
    assert_eq!(
        turn.research_tool.unwrap().dataset_search.unwrap().groups[0].label,
        "liver cancer"
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn related_datasets_use_dialogue_for_clarification_without_publishing_private_terms() {
    let review = configured(1).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"可以先讨论队列设计。"}"#,
        r#"{"action":"clarify","message":"是指刚才讨论的骨质疏松吗？请提供可以公开检索的关键词。"}"#,
    ]);
    review
        .send("我在研究骨质疏松，内部代号 ORCHID47", FIRST, PROJECT)
        .await
        .unwrap();
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("private topic escaped"),
            review.send(RELATED, NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.action, kagent_core::chat::Action::Clarify);
    assert!(turn.answer.contains("骨质疏松"));
    let calls = model.join().unwrap();
    let fields = &calls[1]["context"];
    assert_eq!(fields["dataset_topic_required"], true);
    assert!(fields["recent_dialogue"].to_string().contains("骨质疏松"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn related_datasets_cannot_search_a_pronoun_or_reuse_another_project() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![r#"{"action":"research","tool":{"name":"source_search","source":"geo","query":"这个方向"}}"#]);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("wrong project"),
            review.send(RELATED, NEXT_TURN, Some("other")),
        )
        .await
        .unwrap();
    assert_eq!(turn.action, kagent_core::chat::Action::Clarify);
    assert!(turn.source_urls.is_empty());
    let calls = model.join().unwrap();
    assert!(!calls[0].to_string().contains("空转"));
    assert_no_calls(&review.connector);
}
