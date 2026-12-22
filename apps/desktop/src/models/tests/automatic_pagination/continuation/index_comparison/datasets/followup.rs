use super::*;

mod dialogue_scope;
mod introductions;
mod offline;
mod related;
mod requery;
mod selection;
mod summary;
mod task_state;

const LINKS: &str = "上面你给我的数据集的链接地址";
const PROJECT: Option<&str> = Some("omics");
const AGAIN: &str = "00000000-0000-4000-8000-000000000206";

#[tokio::test]
async fn ncbi_example_replays_real_links_while_an_exclusive_request_reports_the_gap() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let similar = review
        .send("给我类似于 NCBI 的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert_eq!(similar.source_urls, first.source_urls);
    assert!(similar.answer.contains("DOI") && similar.answer.contains("未核实"));
    assert!(!similar.answer.contains("ncbi.nlm.nih.gov"));
    let strict = review
        .send(
            "只给我第二条数据集对应的 NCBI GEO 链接，不要联网",
            LAST,
            PROJECT,
        )
        .await
        .unwrap();
    assert!(strict.source_urls.is_empty());
    assert!(strict.answer.contains("[2]") && strict.answer.contains("GEO"));
    assert!(!strict.answer.contains("https://"));
    let doi = review.send("那就给我 DOI", AGAIN, PROJECT).await.unwrap();
    assert_eq!(doi.source_urls, first.source_urls[1..2]);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn geo_link_replay_keeps_original_ids_and_rejects_cross_project_records() {
    let review = configured(4).await;
    let first = SEARCH_PAGE_FIXTURE.scope(|source, args| {
        assert_eq!(source, "geo");
        let term = args["query"].as_str().unwrap();
        let n = TERMS.iter().position(|t| *t == term).unwrap() + 1;
        json!({"records":[{"id":format!("GSE{n}"), "title":format!("GSE{n} · {term} transcriptomics"),
            "url":format!("https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE{n}")}],
            "has_more":false})
    }, review.send(&format!("只查 GEO，{QUESTION}"), FIRST, PROJECT)).await.unwrap();
    let question = "请把上面第 2、4 条的 NCBI 官方链接发给我";
    let projected = review.send(question, NEXT_TURN, PROJECT).await.unwrap();
    assert_eq!(
        projected.source_urls,
        [first.source_urls[1].clone(), first.source_urls[3].clone()]
    );
    assert!(projected.answer.contains("[4] GSE4"));
    let next = review
        .send("类似于NCBI的链接", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(next.source_urls, projected.source_urls);
    let other = review.send(question, AGAIN, Some("other")).await.unwrap();
    assert!(other.source_urls.is_empty() && !other.answer.contains("GSE4"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn model_filtered_geo_request_cannot_substitute_a_doi_or_forge_an_address() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"source_links","ids":[2],"link_kind":"geo"}"#,
    ]);
    let reply = review
        .send("空间转录组那条如果有 GEO 入口，贴给我", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let previous = &calls[0]["context"]["previous_sources"];
    assert_eq!(previous["records"][1]["link_kind"], "doi");
    assert!(!previous.to_string().contains("doi.org"));
    assert!(reply.source_urls.is_empty() && reply.answer.contains("[2]"));
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn selected_scope_carries_explanations_into_reformatting_without_the_urls() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let provider = review.model(vec![
        r#"{"items":[{"id":2,"purpose":"可以寻找组织不同区域各自活跃的基因。"}]}"#,
        r#"{"action":"discuss_sources","ids":[2],"message":"| 编号 | 用途 |\n|---|---|\n| 2 | 比较各区域的基因表达 |"}"#,
    ]);
    let question = "请介绍上面的第2个数据集";
    let intro = review.send(question, NEXT_TURN, PROJECT).await.unwrap();
    assert_eq!(intro.source_urls, first.source_urls[1..2]);
    review
        .send("保留这句说明，整理成表格", LAST, PROJECT)
        .await
        .unwrap();
    let requests = provider.join().unwrap();
    let sources = &requests[1]["context"]["previous_sources"];
    assert_eq!(sources["discussion"]["question"], question);
    assert!(sources["discussion"]["reply"]
        .as_str()
        .unwrap()
        .contains("组织不同区域各自活跃"));
    assert!(!sources.to_string().contains("doi.org"));
}

#[tokio::test]
async fn selected_scope_applies_to_direct_links_until_the_original_list_is_requested() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let provider = review.model(vec![
        r#"{"action":"discuss_sources","ids":[2,3],"message":"第二、三条与空间位置有关。"}"#,
    ]);
    review
        .send("哪些与位置有关？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    provider.join().unwrap();
    let links = review
        .send("把这些的链接给我", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, first.source_urls[1..3]);
    let all = review
        .send("给我原始检索结果的全部链接", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(all.source_urls, first.source_urls);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn active_result_supports_implicit_questions_reformatting_and_changing_subject() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    let provider = review.model(vec![
        r#"{"action":"discuss_sources","ids":[2,3],"message":"从标题能确定空间测量的是第二条和第三条。"}"#,
        r#"{"action":"discuss_sources","ids":[2,3],"message":"| 编号 | 类型 |\n|---|---|\n| 2 | 转录组 |\n| 3 | 蛋白组 |"}"#,
        r#"{"action":"discuss","message":"换个话题讨论热力学。"}"#,
        r#"{"action":"discuss","message":"能量守恒。"}"#,
    ]);
    let question = "能看到组织位置的有哪几份？";
    let a = review.send(question, LAST, PROJECT).await.unwrap();
    assert_eq!(a.source_urls, first.source_urls[1..3]);
    let b = review.send("换成表格", AGAIN, PROJECT).await.unwrap();
    assert!(b.answer.contains("| 2 | 转录组 |"));
    review
        .send(
            "换个话题，解释热力学",
            "00000000-0000-4000-8000-000000000207",
            PROJECT,
        )
        .await
        .unwrap();
    review
        .send(
            "第一定律呢？",
            "00000000-0000-4000-8000-000000000208",
            PROJECT,
        )
        .await
        .unwrap();
    let requests = provider.join().unwrap();
    assert_eq!(requests[0]["context"]["previous_sources"]["count"], 4);
    let focus = &requests[1]["context"]["previous_sources"];
    assert_eq!(focus["count"], 2);
    assert_eq!(focus["records"][0]["id"], 2);
    assert_eq!(focus["discussion"]["question"], question);
    assert!(focus["discussion"]["reply"]
        .as_str()
        .unwrap()
        .contains("第二条和第三条"));
    assert!(!focus.to_string().contains("doi.org"));
    assert!(requests[3]["context"].get("previous_sources").is_none());
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn active_result_is_immediately_available_without_a_pronoun_or_a_tool_keyword() {
    let review = configured(4).await;
    lookup(&review).await;
    let provider = review.model(vec![
        r#"{"action":"discuss","message":"标题没有注明物种。"}"#,
    ]);
    review
        .send("哪个来自人体？", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let requests = provider.join().unwrap();
    assert_eq!(requests[0]["context"]["previous_sources"]["count"], 4);
}

async fn lookup(review: &Review) -> ChatTurn {
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap()
}

#[tokio::test]
async fn current_sources_follow_a_replayed_selection_across_restart_and_archive() {
    let review = configured(4).await;
    lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    for _ in 0..20 {
        chat.record_research("other", "unrelated".into());
    }
    store.save(revision, chat).await.unwrap();
    let replay = review
        .send("给我第 2 个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert_eq!(replay.source_urls.len(), 1);
    let model = review.model(vec![
        r#"{"action":"discuss","message":"题名没有标注物种。"}"#,
    ]);
    review
        .send("这个数据集的物种是什么？", LAST, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let sources = &calls[0]["context"]["previous_sources"];
    assert_eq!(sources["count"], 1);
    assert_eq!(sources["records"][0]["id"], 2);
    assert!(!calls[0].to_string().contains("10.1234/omics"));
    assert_eq!(
        store.active_transcript(None).await.unwrap().history().len(),
        23
    );
}

#[tokio::test]
async fn current_sources_keep_a_model_filtered_subset_as_the_next_turns_context() {
    let review = configured(4).await;
    lookup(&review).await;
    let model = review.model(vec![
        r#"{"action":"source_links","ids":[2,3]}"#,
        r#"{"action":"discuss","message":"两条都是空间组学数据。"}"#,
    ]);
    review
        .send("这些数据集只要空间组学相关的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    review
        .send("每个数据集涉及什么物种？", LAST, PROJECT)
        .await
        .unwrap();
    let calls = model.join().unwrap();
    let sources = &calls[1]["context"]["previous_sources"];
    assert_eq!(sources["count"], 2);
    assert_eq!(sources["records"][0]["id"], 2);
    assert_eq!(sources["records"][1]["id"], 3);
}

#[tokio::test]
async fn current_sources_do_not_widen_an_empty_link_selection() {
    let review = configured(4).await;
    lookup(&review).await;
    let turn = review
        .send("给我第 99 个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert!(turn.source_urls.is_empty());
    let model = review.model(vec![r#"{"action":"clarify","message":"请核对编号。"}"#]);
    review
        .send("这个数据集是什么物种？", AGAIN, PROJECT)
        .await
        .unwrap();
    assert!(model.join().unwrap()[0]["context"]
        .get("previous_sources")
        .is_none());
}

#[tokio::test]
async fn source_context_resolves_a_filtered_link_by_visible_id_and_reuses_the_receipt() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let question = "这些里面只给我空间转录组的链接";
    let model = review.model(vec![r#"{"action":"source_links","ids":[2]}"#]);
    let turn = review.send(question, NEXT_TURN, PROJECT).await.unwrap();
    let calls = model.join().unwrap();
    let previous = &calls[0]["context"]["previous_sources"];
    assert_eq!(previous["count"], 4);
    assert_eq!(
        previous["records"][1],
        json!({"id":2,"title":"spatial transcriptomics reference dataset","link_kind":"doi"})
    );
    assert!(!previous.to_string().contains("doi.org"));
    assert!(!calls[0].to_string().contains("titles.title:"));
    assert_eq!(turn.source_urls, first.source_urls[1..2]);
    assert_eq!(turn.mode, "replay");
    assert!(turn.answer.contains("[2] spatial transcriptomics"));
    let retry = review.send(question, NEXT_TURN, PROJECT).await.unwrap();
    assert_eq!(turn.answer, retry.answer);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn source_context_omits_other_projects_unrelated_dialogue_and_disabled_history() {
    let review = configured(4).await;
    lookup(&review).await;
    let query = "这些数据集里哪些是单细胞数据？";
    let store = ChatStore::new(review.directory.path().into());
    let reply = r#"{"action":"discuss","message":"请提供相关记录。"}"#;
    let model = review.model(vec![reply, reply, reply]);
    review
        .send(query, NEXT_TURN, Some("another"))
        .await
        .unwrap();
    review
        .send("热力学第一定律是什么？", LAST, PROJECT)
        .await
        .unwrap();
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":0,"compact":true}),
        )
        .await
        .unwrap();
    crate::session_context::scope(
        &store,
        review.send(query, "00000000-0000-4000-8000-000000000204", PROJECT),
    )
    .await
    .unwrap();
    for call in model.join().unwrap() {
        assert!(call["context"].get("previous_sources").is_none());
        assert!(!call.to_string().contains("reference dataset"));
    }
    let links = crate::session_context::scope(
        &store,
        review.send(LINKS, "00000000-0000-4000-8000-000000000205", PROJECT),
    )
    .await
    .unwrap();
    assert_eq!(links.source_urls.len(), 4);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn source_context_rejects_a_model_selection_outside_its_window() {
    let review = configured(4).await;
    lookup(&review).await;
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
    let model = review.model(vec![r#"{"action":"source_links","ids":[3]}"#]);
    let err = review
        .send("上面数据集中，给我蛋白组的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap_err();
    assert!(err.contains("编号"), "{err}");
    let calls = model.join().unwrap();
    assert_eq!(
        calls[0]["context"]["previous_sources"]["records"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_links_reopen_the_original_search_without_a_model_or_another_lookup() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    chat.record_crossref_search(
        NEXT_TURN,
        json!(["crossref", PROJECT]).to_string(),
        "检索文献：other",
        "Crossref 书目检索 · 1 条结果\n\n1. Other\nDOI：https://doi.org/10.1234/other".into(),
        vec!["https://doi.org/10.1234/other".into()],
    );
    store.save(revision, chat).await.unwrap();
    let replay = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("reissued lookup"),
            review.send(LINKS, LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(replay.mode, "replay");
    assert_eq!(replay.source_urls, first.source_urls);
    assert!(!replay.answer.contains("other"));
    for (index, url) in first.source_urls.iter().enumerate() {
        assert_eq!(replay.answer.matches(url).count(), 1);
        assert!(replay.answer.contains(&format!("[{}] ", index + 1)));
    }
    let retry = review.send(LINKS, LAST, PROJECT).await.unwrap();
    assert_eq!(retry.answer, replay.answer);
    assert!(review.send(LINKS, LAST, Some("different")).await.is_err());
    let (_, chat) = store.load().await.unwrap();
    assert_eq!(chat.history().len(), 3);
    assert_eq!(
        chat.latest_task().unwrap().request_id.as_deref(),
        Some(NEXT_TURN)
    );
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_links_respect_project_and_source_number_after_restart() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let other = review.send(LINKS, NEXT_TURN, Some("other")).await.unwrap();
    assert!(other.source_urls.is_empty() && !other.answer.contains("10.1234"));
    let selected = review
        .send("请把上面第 2 个数据集的 DOI 给我", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(selected.source_urls, first.source_urls[1..2]);
    assert!(selected.answer.contains("[2] spatial transcriptomics"));
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_links_stop_at_a_newer_empty_search() {
    let review = configured(4).await;
    lookup(&review).await;
    SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| json!({"records":[],"has_more":false,"total":0}),
            review.send("只查 DataCite，找代谢组数据集", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    let last = review
        .send("把刚才找到的数据集链接提取出来给我", LAST, PROJECT)
        .await
        .unwrap();
    assert!(last.source_urls.is_empty() && !last.answer.contains("10.1234"));
    assert!(last.answer.contains("没有可核对"));
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_links_recover_an_archived_zenodo_record_without_a_doi() {
    let review = configured(4).await;
    let first = SEARCH_PAGE_FIXTURE.scope(
        |source, _| {
            assert_eq!(source, "zenodo");
            json!({"records":[{"id":"47","title":"GWAS reference dataset","url":"https://zenodo.org/records/47"}],"total":1,"has_more":false})
        },
        review.send("只查 Zenodo，找 GWAS 数据集", FIRST, PROJECT),
    ).await.unwrap();
    assert_eq!(first.source_urls, ["https://zenodo.org/records/47"]);
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    assert!(
        crate::projects::literature_summary::sources_for_turn(&chat, &first, PROJECT).is_none()
    );
    for _ in 0..20 {
        chat.record_research("other", "unrelated".into());
    }
    store.save(revision, chat).await.unwrap();
    let turn = review.send(LINKS, NEXT_TURN, PROJECT).await.unwrap();
    assert_eq!(turn.source_urls, first.source_urls);
    assert!(turn
        .answer
        .contains("来源链接：https://zenodo.org/records/47"));
    assert_eq!(
        store.active_transcript(None).await.unwrap().history().len(),
        22
    );
    assert_no_calls(&review.provider);
}
