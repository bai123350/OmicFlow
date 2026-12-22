use super::*;

const PROJECT: Option<&str> = Some("omics");
const ASK: &str = "每个方向至少找3个";
const CLARIFY: &str = "至少 3 个数据集";
const AGAIN: &str = "00000000-0000-4000-8000-000000000306";

mod budget;

#[tokio::test]
async fn model_can_refine_a_paraphrase_only_against_the_bound_public_task() {
    let review = configured(8).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    let decision =
        r#"{"action":"refine_datasets","goal":{"count":3,"per_topic":true,"additional":false}}"#;
    let model = review.model(vec![decision, decision, decision]);
    for (request, id) in [
        ("每类只要显示3条，不要再搜", NEXT_TURN),
        ("麻烦沿用原计划，每类补够2份", LAST),
    ] {
        let error = SEARCH_PAGE_FIXTURE
            .scope(
                |_, _| panic!("unverified proposal"),
                review.send(request, id, PROJECT),
            )
            .await
            .unwrap_err();
        assert!(error.contains("未联网检索"), "{error}");
    }
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            three,
            review.send("仍按之前划分的方向，劳烦每类都补够三份", AGAIN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.source_urls.len(), 12);
    assert!(turn.source_urls.starts_with(&first.source_urls));
    let run = turn.agent_run.unwrap();
    assert_eq!(run.iterations, 1);
    assert_eq!(run.tool_calls, 4);
    let calls = model.join().unwrap();
    assert_eq!(
        calls[2]["context"]["previous_sources"]["dataset_task"]["directions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn dataset_quota_recovers_the_scope_of_a_legacy_clarification() {
    use kagent_core::chat::{Action, Plan};
    let review = local(8).await;
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    let store = ChatStore::new(review.directory.path().into());
    let (revision, chat) = store.load().await.unwrap();
    let mut raw = serde_json::to_value(chat).unwrap();
    raw["turns"][0]["research_tool"]
        .as_object_mut()
        .unwrap()
        .remove("dataset_search");
    let mut chat: kagent_core::chat::Conversation = serde_json::from_value(raw).unwrap();
    chat.apply(
        Plan {
            action: Action::Clarify,
            message: Some("请贴出前三条记录的主题。".into()),
            host: None,
            metric: None,
            order: None,
        },
        ASK,
        &Default::default(),
        "model",
    )
    .unwrap();
    store.save(revision, chat).await.unwrap();
    let turn = SEARCH_PAGE_FIXTURE
        .scope(three, review.send(CLARIFY, LAST, PROJECT))
        .await
        .unwrap();
    assert_eq!(turn.source_urls.len(), 12, "{}", turn.answer);
    assert_eq!(turn.agent_run.unwrap().tool_calls, 4);
    let retry = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("same request"),
            review.send(CLARIFY, LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.answer, retry.answer);
}

#[tokio::test]
async fn dataset_quota_scopes_automatic_retrieval_to_the_active_project_and_context() {
    let review = local(8).await;
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    let store = ChatStore::new(review.directory.path().into());
    store
        .write_research_setting(
            "session_context_preferences",
            json!({"dialogue":0,"compact":true}),
        )
        .await
        .unwrap();
    let no_history = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("disabled history"),
            crate::session_context::scope(&store, review.send(ASK, NEXT_TURN, PROJECT)),
        )
        .await
        .unwrap();
    assert!(no_history.source_urls.is_empty());
    let other = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("another project"),
            review.send(ASK, LAST, Some("other")),
        )
        .await
        .unwrap();
    assert!(other.source_urls.is_empty());
}

#[tokio::test]
async fn dataset_quota_exposes_directions_separately_from_visible_result_ids() {
    let review = configured(4).await;
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    review
        .send("只给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let provider = review.model(vec![r#"{"action":"discuss","message":"共四个方向。"}"#]);
    review
        .send("前面分了几个方向？", LAST, PROJECT)
        .await
        .unwrap();
    let requests = provider.join().unwrap();
    let focus = &requests[0]["context"]["previous_sources"];
    assert_eq!(focus["count"], 1);
    let groups = focus["dataset_task"]["directions"].as_array().unwrap();
    assert_eq!(groups.len(), 4);
    assert_eq!(
        groups[1],
        json!({"topic":"空转","count":1,"visible_ids":[2]})
    );
    assert_eq!(
        groups[3],
        json!({"topic":"gwas","count":1,"visible_ids":[]})
    );
    assert!(!focus.to_string().contains("doi.org"));

    let followup = SEARCH_PAGE_FIXTURE
        .scope(three, review.send("每个方向至少找三个吧", AGAIN, PROJECT))
        .await
        .unwrap();
    assert_eq!(followup.source_urls.len(), 12, "{}", followup.answer);
    assert_eq!(followup.agent_run.unwrap().tool_calls, 4);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_additions_are_deduplicated_and_counted_from_the_previous_total() {
    let review = local(4).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    assert_eq!(first.source_urls.len(), 4);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(three, review.send("再找3个数据集", NEXT_TURN, PROJECT))
        .await
        .unwrap();
    assert!(turn.source_urls.starts_with(&first.source_urls));
    assert_eq!(turn.source_urls.len(), 7, "{}", turn.answer);
    assert!(turn.answer.contains("本次新增 3 条"));
    let check = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("already met"),
            review.send("合计至少七个，可以吗？", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(check.source_urls, turn.source_urls);
    assert!(check.answer.contains("合计至少 7 个"));
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_resumes_only_outstanding_group_increments_then_accepts_total_override() {
    let review = local(4).await;
    let question = format!("只查 DataCite，{QUESTION}");
    // First group has two records, all others have one.
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                if args["query"].as_str().unwrap().contains("single-cell") {
                    let mut page = three(source, args);
                    page["records"].as_array_mut().unwrap().pop();
                    page["total"] = json!(2);
                    return page;
                }
                dataset(source, args)
            },
            review.send(&question, FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(first.source_urls.len(), 5);
    let partial = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                if args["query"].as_str().unwrap().contains("GWAS") {
                    return dataset(source, args);
                }
                three(source, args)
            },
            review.send("每个方向再找一个", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(partial.source_urls.len(), 8, "{}", partial.answer);
    assert!(partial.answer.contains("还差 1 个"));
    let filled = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(args["query"], expected_query(source, "GWAS"));
                three(source, args)
            },
            review.send("继续检索", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(filled.source_urls.len(), 9, "{}", filled.answer);
    assert_eq!(filled.agent_run.unwrap().tool_calls, 1);
    assert!(filled.answer.contains("4/4 个方向已达标"));
    let total = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("explicit total overrides a prior per-topic request"),
            review.send("合计至少找9个数据集", AGAIN, PROJECT),
        )
        .await
        .unwrap();
    assert!(total.answer.contains("合计至少 9 个"), "{}", total.answer);
    assert_eq!(total.source_urls, filled.source_urls);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_continue_search_keeps_repository_and_pages_through_selected_links() {
    let review = local(4).await;
    let question = format!("只查 DataCite，{QUESTION}");
    SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                let mut page = dataset(source, args);
                page["total"] = json!(9);
                page["has_more"] = json!(true);
                page
            },
            review.send(&question, FIRST, PROJECT),
        )
        .await
        .unwrap();
    review
        .send("只给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let more = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(args["page_index"], 1);
                three(source, args)
            },
            review.send("继续检索", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(more.source_urls.len(), 8, "{}", more.answer);
    assert_eq!(more.agent_run.unwrap().tool_calls, 4);
    // The previous increment consumed only part of page two. Stay on that
    // page and keep its unconsumed records without assigning duplicate IDs.
    let again = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(args["page_index"], 1);
                three(source, args)
            },
            review.send("继续检索", AGAIN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(again.source_urls.len(), 12, "{}", again.answer);
    assert!(again.source_urls.starts_with(&more.source_urls));
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_does_not_submit_a_count_as_a_public_topic_without_a_bound_task() {
    let review = local(4).await;
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("a quantity is not a topic"),
            review.send("找3个数据集", FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.action, kagent_core::chat::Action::Clarify);
    assert_eq!(turn.mode, "local");
    assert!(turn.answer.contains("方向"));
    assert!(turn.source_urls.is_empty());
    assert_no_calls(&review.provider);
}

async fn local(pages: u32) -> Review {
    let mut review = configured(pages).await;
    let store = ChatStore::new(review.directory.path().into());
    review.selection = ModelPicker::default()
        .select(&store, ModelSelection::local())
        .await
        .unwrap();
    review
}

fn three(source: &str, args: &Value) -> Value {
    let first = dataset(source, args);
    let mut records = Vec::new();
    for i in 0..3 {
        let mut row = first["records"][0].clone();
        if i > 0 {
            let id = format!("{}-{i}", row["id"].as_str().unwrap());
            row["title"] = json!(format!("{} {i}", row["title"].as_str().unwrap()));
            row["url"] = json!(format!("https://doi.org/{id}"));
            row["id"] = json!(id);
        }
        records.push(row);
    }
    json!({"records":records,"has_more":false,"total":3})
}

#[tokio::test]
async fn dataset_quota_restores_all_directions_after_a_single_link_then_only_fills_the_gap() {
    let review = local(8).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                if args["query"].as_str().unwrap().contains("single-cell") {
                    let mut page = dataset(source, args);
                    page["total"] = json!(9);
                    page["has_more"] = json!(true);
                    page
                } else {
                    three(source, args)
                }
            },
            review.send(QUESTION, FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(first.source_urls.len(), 10);
    review
        .send("只给我第2个数据集的链接", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(args["page_index"], 1);
                assert_eq!(args["query"], expected_query(source, "single-cell"));
                three(source, args)
            },
            review.send(ASK, LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.source_urls.len(), 12, "{}", turn.answer);
    assert!(turn.source_urls.starts_with(&first.source_urls));
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(cites_topic(&turn.answer, "单细胞", 11) && cites_topic(&turn.answer, "单细胞", 12));
    let again = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("already met"),
            review.send(CLARIFY, AGAIN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(again.source_urls, turn.source_urls);
    assert_eq!(again.agent_run.unwrap().tool_calls, 0);
    assert!(
        again.answer.contains("每个方向至少 3 个") && again.answer.contains("已达标"),
        "{}",
        again.answer
    );
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_shares_page_budget_and_carries_shortfalls_into_the_correction() {
    let review = local(4).await;
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap();
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                dataset(source, args)
            },
            review.send(ASK, NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(
        turn.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    assert_eq!(turn.source_urls.len(), 4);
    assert!(turn.answer.contains("还差 2 个"), "{}", turn.answer);
    let again = SEARCH_PAGE_FIXTURE
        .scope(three, review.send(CLARIFY, LAST, PROJECT))
        .await
        .unwrap();
    assert_eq!(again.source_urls.len(), 12, "{}", again.answer);
    assert_eq!(again.agent_run.unwrap().tool_calls, 4);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_quota_in_fresh_query_respects_a_single_repository_and_ignores_duplicates() {
    let review = local(8).await;
    let question =
        "只查 DataCite，找单细胞、空转、空间蛋白、gwas等组学相关数据集，每个方向至少三个";
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                let mut page = three(source, args);
                let records = page["records"].as_array_mut().unwrap();
                records[2] = records[0].clone();
                page
            },
            review.send(question, FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(turn.source_urls.len(), 8, "{}", turn.answer);
    assert_eq!(turn.answer.matches("还差 1 个").count(), 4);
    let again = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                three(source, args)
            },
            review.send(CLARIFY, NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(again.source_urls.len(), 12);
    assert_no_calls(&review.provider);
}
