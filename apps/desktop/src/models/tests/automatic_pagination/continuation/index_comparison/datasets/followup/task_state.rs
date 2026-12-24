use super::*;

#[tokio::test]
async fn an_empty_dataset_search_keeps_its_own_topic_for_discussion_and_retry() {
    let review = configured(4).await;
    lookup(&review).await;
    SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| json!({"records":[],"has_more":false,"total":0}),
            review.send("只查 DataCite，找代谢组数据集", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"本次查询的页面没有匹配记录。"}"#,
    ]);
    review.send("为什么没找到？", LAST, PROJECT).await.unwrap();
    let calls = provider.join().unwrap();
    let prior = &calls[0]["context"]["previous_sources"];
    assert_eq!(prior["records"], json!([]));
    assert_eq!(prior["count"], 0);
    assert_eq!(prior["dataset_task"]["status"], "no_results");
    assert_eq!(prior["dataset_task"]["repository"], "datacite");
    assert_eq!(prior["dataset_task"]["directions"][0]["topic"], "代谢组");
    assert!(!prior.to_string().contains("GWAS"));
    SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "geo");
                assert_eq!(args["query"], "metabolomics");
                json!({"records":[],"has_more":false})
            },
            review.send("换到 GEO 重新查", AGAIN, PROJECT),
        )
        .await
        .unwrap();
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn paper_ordinal_switches_back_to_the_bibliography_from_a_dataset_list() {
    let review = configured(4).await;
    let page = review.page(0, 5, 10);
    review.send("PubMed检索：肝癌", FIRST, None).await.unwrap();
    page.join().unwrap();
    let datasets = SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, NEXT_TURN, None))
        .await
        .unwrap();
    assert_eq!(datasets.source_urls.len(), 4);
    let links = review.send("给我第２篇的链接", LAST, None).await.unwrap();
    assert_eq!(links.source_urls, ["https://pubmed.ncbi.nlm.nih.gov/102/"]);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn paper_ordinal_never_sends_a_dataset_to_the_introduction_model() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"clarify","message":"请提供论文或书目。"}"#,
    ]);
    let turn = review
        .send("介绍一下第二篇", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    assert!(turn.source_urls.is_empty());
    assert!(calls[0]["context"].get("previous_sources").is_none());
    assert!(calls[0]["context"].get("records").is_none());
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn topic_boundary_blocks_implicit_links_but_allows_reopening_the_dataset_list() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"new_topic","message":"热力学第一定律描述能量守恒。"}"#,
    ]);
    review
        .send("热力学第一定律是什么？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    model.join().unwrap();
    let links = review.send("给我链接", LAST, PROJECT).await.unwrap();
    assert!(links.source_urls.is_empty(), "{}", links.answer);
    let explicit = review.send(LINKS, AGAIN, PROJECT).await.unwrap();
    assert_eq!(explicit.source_urls, first.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn topic_boundary_keeps_ordinary_ordinals_in_the_current_discussion() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"第一条，说明目的。第二条，删去重复内容。"}"#,
        r#"{"action":"discuss","message":"删去重复内容。"}"#,
    ]);
    review
        .send("换个话题，列出两条写作建议", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review
        .send("把第二条改成一句话", LAST, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let context = &calls[1]["context"];
    assert!(context.get("previous_sources").is_none());
    assert!(context["recent_dialogue"]
        .to_string()
        .contains("删去重复内容"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn archived_focus_reads_only_its_receipt_and_rejects_ambiguous_history_before_inference() {
    let review = configured(4).await;
    lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    for _ in 0..20 {
        chat.record_research("other", "unrelated".into());
    }
    store.save(revision, chat).await.unwrap();
    review
        .send("给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    // An unrelated archive row lacks the fields of a complete ChatTurn.
    store
        .run(|db| {
            db.execute(
                "INSERT INTO desktop_chat_archive(session_id,turn) VALUES(1,'{}')",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"题名没有明确提及物种。"}"#,
    ]);
    review
        .send("这个数据集的物种是什么？", LAST, PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    assert_eq!(
        calls[0]["context"]["previous_sources"]["records"][0]["id"],
        2
    );
    store
        .run(|db| {
            let inserted = db
                .execute(
                    "INSERT INTO desktop_chat_archive(session_id,turn)
            SELECT session_id,turn FROM desktop_chat_archive
            WHERE session_id=1 AND json_extract(turn,'$.request_id')=?1",
                    [FIRST],
                )
                .map_err(|e| e.to_string())?;
            assert_eq!(inserted, 1);
            Ok(())
        })
        .await
        .unwrap();
    let error = review
        .send("还有别的说明吗", AGAIN, PROJECT)
        .await
        .unwrap_err();
    assert!(error.contains("多条历史记录"), "{error}");
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_small_context_prioritizes_named_directions_without_changing_the_selection() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "agent",
            AgentSettings {
                max_context_sources: Some(1),
                ..AgentSettings::default()
            },
        )
        .await
        .unwrap();
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"该方向有一条记录。"}"#,
        r#"{"action":"discuss","message":"该方向同样有一条记录。"}"#,
        r#"{"action":"source_links","ids":[4]}"#,
    ]);
    review
        .send("GWAS 这个方向有哪一份？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review.send("第３个方向呢", LAST, PROJECT).await.unwrap();
    let links = review
        .send("上面这些里，给我 GWAS 的链接", AGAIN, PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    for (call, id) in calls.iter().zip([4usize, 3, 4]) {
        let sources = &call["context"]["previous_sources"];
        assert_eq!(sources["count"], 4);
        assert_eq!(sources["records"].as_array().unwrap().len(), 1);
        assert_eq!(sources["records"][0]["id"], id);
        assert_eq!(
            sources["dataset_task"]["directions"][id - 1]["visible_ids"],
            json!([id])
        );
    }
    assert_eq!(links.source_urls, first.source_urls[3..4]);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_direction_ordinal_does_not_select_one_row() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"discuss","message":"第2个方向是空间转录组。"}"#,
    ]);
    review
        .send("介绍第2个方向", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    assert_eq!(calls[0]["context"]["previous_sources"]["count"], 4);
    let links = review.send("给我这些的链接", LAST, PROJECT).await.unwrap();
    assert_eq!(links.source_urls, first.source_urls);
}

#[tokio::test]
async fn unrelated_topic_does_not_revive_a_dataset_introduction() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"new_topic","message":"这两种理论可分别展开。"}"#,
        r#"{"action":"discuss","message":"分别讨论两种理论。"}"#,
    ]);
    review
        .send("介绍两种热力学理论", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let next = review.send("分别介绍一下", LAST, PROJECT).await.unwrap();
    let calls = model.join().unwrap();
    assert!(next.source_urls.is_empty());
    assert!(calls[1]["context"].get("previous_sources").is_none());
    assert!(calls[1]["context"].get("records").is_none());
}

#[tokio::test]
async fn long_dialogue_yields_space_to_the_active_receipt_and_directions() {
    let review = configured(4).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    for index in 0..10 {
        let plan = kagent_core::chat::Plan {
            action: kagent_core::chat::Action::Discuss,
            message: Some("旧的冗长一般讨论".repeat(75)),
            host: None,
            metric: None,
            order: None,
        };
        chat.apply(
            plan,
            &format!("{}问题{index}", "过去的讨论".repeat(40)),
            &Default::default(),
            "model",
        )
        .unwrap();
        chat.bind_latest_dialogue(kagent_core::chat::DialogueScope {
            project: PROJECT,
            ..Default::default()
        });
    }
    store.save(revision, chat).await.unwrap();
    lookup(&review).await;
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":10,"compact":true}),
        )
        .await
        .unwrap();
    let model = review.model(vec![
        r#"{"action":"discuss","message":"标题没有注明物种。"}"#,
    ]);
    crate::session_context::scope(
        &store,
        review.send("这些里面有哪些来自人体？", NEXT_TURN, PROJECT),
    )
    .await
    .unwrap();
    let calls = model.join().unwrap();
    let ctx = &calls[0]["context"];
    assert_eq!(
        ctx["previous_sources"]["records"].as_array().unwrap().len(),
        4
    );
    assert_eq!(
        ctx["previous_sources"]["dataset_task"]["directions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(ctx.to_string().len() <= kagent_core::agent::memory::CONTEXT_BYTES);
    assert!(ctx["recent_dialogue"].as_array().unwrap().len() < 10);
    assert!(ctx["recent_dialogue"].to_string().contains("问题9"));
}

#[tokio::test]
async fn the_model_can_mark_an_unrelated_topic_without_a_magic_phrase() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"new_topic","message":"热力学第一定律描述能量守恒。"}"#,
        r#"{"action":"discuss","message":"可以用绝热过程举例。"}"#,
    ]);
    let reply = review
        .send("热力学第一定律是什么？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert!(reply.answer.contains("能量守恒"));
    review.send("举个例子", LAST, PROJECT).await.unwrap();
    let calls = model.join().unwrap();
    assert!(calls[1]["context"].get("previous_sources").is_none());
    assert!(calls[1]["context"]["recent_dialogue"]
        .to_string()
        .contains("能量守恒"));
}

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

async fn submit_discovery(review: &Review, project: &str) {
    let store = ChatStore::new(review.directory.path().into());
    crate::storage::studies::worker::submit(
        &store,
        project,
        Some(1),
        Some(NEXT_TURN),
        "联合检索 城市绿地与气温",
        "城市绿地与气温",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn study_discovery_progress_is_local_and_batch_links_do_not_cross_projects() {
    use crate::storage::studies::worker;
    for question in [
        "联合检索进度如何？",
        "联合检索的结果",
        "study search status",
        "study search links",
    ] {
        assert!(worker::public_topic(question).is_none(), "{question}");
    }
    assert_eq!(worker::public_topic("联合检索：进度预测"), Some("进度预测"));
    let review = configured(4).await;
    submit_discovery(&review, PROJECT.unwrap()).await;
    let pending = review
        .send("联合检索进度如何？", FIRST, PROJECT)
        .await
        .unwrap();
    assert!(pending.answer.contains("排队"));
    let store = ChatStore::new(review.directory.path().into());
    store.run(|db|worker::finish_fixture(&db,json!({
        "question":"城市绿地与气温","status":"completed","summary":"Done",
        "papers":[{"title":"Fixture","url":"https://doi.org/10.1234/river"}],"datasets":[]
    }))).await.unwrap();
    let done = review
        .send("study search status", LAST, PROJECT)
        .await
        .unwrap();
    assert!(done.answer.contains("已完成") && done.source_urls.is_empty());
    let next = review
        .send("Give me the links from this batch", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(next.source_urls, ["https://doi.org/10.1234/river"]);
    let chat = store.active_transcript(Some(1)).await.unwrap();
    let other = json!(crate::chat_receipt::ChatReceipt::from_history(
        &next,
        &chat,
        Some("other")
    ));
    assert!(!other.to_string().contains("river") && !other.to_string().contains("Fixture"));
    let current = json!(crate::chat_receipt::ChatReceipt::from_history(
        &next, &chat, PROJECT
    ));
    assert_eq!(
        current["joint_origin"],
        chat.research_focus().unwrap().origin
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn study_discovery_follows_only_the_selected_batch_across_restart_and_rechecks() {
    use crate::storage::studies::worker;
    let review = configured(4).await;
    let project = PROJECT.unwrap();
    let store = ChatStore::new(review.directory.path().into());
    let batch = |topic: &str| {
        json!({
            "question":topic,"status":"partial","summary":"Some providers failed",
            "papers":[
                {"title":format!("Primary {topic}"),"lanes":["primary"],"identifiers":[format!("https://doi.org/10.1234/{topic}")]},
                {"title":"Negative candidate","lanes":["counter"],"url":"https://pubmed.ncbi.nlm.nih.gov/132/"}
            ],
            "datasets":[{"title":"Samples","url":"https://zenodo.org/records/42"},{"title":"Local","url":"file:///etc"}]
        })
    };
    for (id, topic) in [(FIRST, "alpha"), (NEXT_TURN, "beta")] {
        worker::submit(
            &store,
            project,
            Some(1),
            Some(id),
            &format!("联合检索 {topic}"),
            topic,
        )
        .await
        .unwrap();
        if topic == "beta" {
            let pending = review.send("把这批链接给我", LAST, PROJECT).await.unwrap();
            assert!(
                pending.answer.contains("排队") && pending.source_urls.is_empty(),
                "{}",
                pending.answer
            );
        }
        let data = batch(topic);
        store
            .run(move |conn| worker::finish_fixture(&conn, data))
            .await
            .unwrap();
    }
    drop(store);
    let next = review.send("把这批链接给我", AGAIN, PROJECT).await.unwrap();
    assert_eq!(
        next.source_urls,
        [
            "https://doi.org/10.1234/beta",
            "https://pubmed.ncbi.nlm.nih.gov/132/",
            "https://zenodo.org/records/42"
        ]
    );
    for text in ["主文献", "反例线索", "数据集", "部分", "归档 v"] {
        assert!(next.answer.contains(text), "{}", next.answer)
    }
    assert!(!next.answer.contains("alpha") && !next.answer.contains("file:"));
    let query = "00000000-5544-4455-8833-abcdfed00001";
    let counter = review
        .send("只给我反例线索的链接", query, PROJECT)
        .await
        .unwrap();
    assert_eq!(
        counter.source_urls,
        ["https://pubmed.ncbi.nlm.nih.gov/132/"]
    );
    let store = ChatStore::new(review.directory.path().into());
    store.run(|db|{
        db.execute("UPDATE desktop_study_versions SET digest='bad' WHERE id=(SELECT max(id) FROM desktop_study_versions WHERE kind='discovery')",[]).unwrap();
        Ok(())
    }).await.unwrap();
    assert!(review
        .send("只给我反例线索的链接", query, PROJECT)
        .await
        .is_err());
    let blocked = review
        .send(
            "把这批链接给我",
            "00000000-5544-4455-8833-abcdfed00002",
            PROJECT,
        )
        .await
        .unwrap();
    assert!(
        blocked.source_urls.is_empty() && blocked.answer.contains("核"),
        "{}",
        blocked.answer
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn study_discovery_blocks_stale_links_but_allows_explicit_history() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    submit_discovery(&review, PROJECT.unwrap()).await;
    let next = review
        .send("把这些检索结果的链接给我", LAST, PROJECT)
        .await
        .unwrap();
    assert!(next.source_urls.is_empty(), "{}", next.answer);
    assert!(next.answer.contains("课题工作台"));
    let previous = review
        .send("给我之前的数据集链接", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(previous.source_urls, first.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn study_discovery_keeps_unrelated_sources_out_of_model_followups() {
    let review = configured(4).await;
    lookup(&review).await;
    submit_discovery(&review, PROJECT.unwrap()).await;
    let provider = review.model(vec![
        r#"{"action":"clarify","message":"请指定要比较的记录。"}"#,
    ]);
    review
        .send("这些数据集里哪条比较合适？", LAST, PROJECT)
        .await
        .unwrap();
    let calls = provider.join().unwrap();
    assert!(calls[0]["context"].get("previous_sources").is_none());
    let reply = review
        .send("离线介绍这些数据集", AGAIN, PROJECT)
        .await
        .unwrap();
    assert!(reply.source_urls.is_empty());
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn study_discovery_stops_summaries_at_the_project_boundary_even_in_the_archive() {
    let review = configured(4).await;
    lookup(&review).await;
    submit_discovery(&review, PROJECT.unwrap()).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    for _ in 0..17 {
        chat.record_research("other", "unrelated".into());
    }
    store.save(revision, chat).await.unwrap();
    let error = review
        .send("离线总结这些检索结果", LAST, PROJECT)
        .await
        .unwrap_err();
    assert!(error.contains("课题工作台"), "{error}");
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn study_discovery_in_another_project_keeps_the_current_projects_links() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    submit_discovery(&review, "other").await;
    let links = review
        .send("把这些检索结果的链接给我", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
