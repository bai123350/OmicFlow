use super::*;

#[tokio::test]
async fn dataset_budget_retry_visits_untried_directions_before_repeating_a_page() {
    let review = local(1).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            dataset,
            review.send(
                "只查 DataCite，找GWAS、空转数据集，每个方向至少两个",
                FIRST,
                PROJECT,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        first.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    assert_eq!(first.source_urls.len(), 1);
    let next = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(
                    args["query"],
                    expected_query(source, "spatial transcriptomics")
                );
                three(source, args)
            },
            review.send("继续检索", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert!(next.source_urls.starts_with(&first.source_urls));
    assert_eq!(next.agent_run.unwrap().tool_calls, 1);
    let filled = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                assert_eq!(args["query"], expected_query(source, "GWAS"));
                three(source, args)
            },
            review.send("继续找", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert!(
        filled.answer.contains("2/2 个方向已达标"),
        "{}",
        filled.answer
    );
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_budget_retry_uses_another_repository_for_an_exhausted_topic() {
    let review = local(1).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            dataset,
            review.send("找GWAS数据集，至少两个", FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(
        first.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    assert_eq!(first.source_urls.len(), 1);
    let next = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "zenodo");
                three(source, args)
            },
            review.send("至少 2 个数据集", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert!(next.source_urls.starts_with(&first.source_urls));
    assert_eq!(next.source_urls.len(), 2, "{}", next.answer);
    assert_eq!(next.agent_run.unwrap().tool_calls, 1);
    assert_eq!(providers(&next, 2), ["zenodo"]);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_budget_retry_restarts_the_plan_when_the_user_changes_the_target() {
    let review = local(1).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            dataset,
            review.send("找GWAS数据集，至少两个", FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(
        first.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    let next = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "datacite");
                three(source, args)
            },
            review.send("合计至少 3 个数据集", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(next.source_urls.len(), 3);
    assert!(next
        .research_tool
        .unwrap()
        .dataset_search
        .unwrap()
        .cursor
        .is_none());
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_budget_retry_carries_the_unmatched_page_limit_across_turns() {
    let review = local(1).await;
    let unrelated = |source: &str, args: &Value| {
        assert_eq!(source, "datacite");
        let mut page = dataset(source, args);
        page["records"][0]["title"] = json!("Unrelated data");
        page["has_more"] = json!(true);
        page["total"] = json!(100);
        page
    };
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            unrelated,
            review.send("找GWAS数据集，至少一个", FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert!(first.source_urls.is_empty());
    let second = SEARCH_PAGE_FIXTURE
        .scope(unrelated, review.send("继续检索", NEXT_TURN, PROJECT))
        .await
        .unwrap();
    let receipts = &second.research_tool.unwrap().database_searches;
    assert_eq!(receipts[0].batches.last().unwrap().page, 2);
    let found = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "zenodo");
                dataset(source, args)
            },
            review.send("继续找", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(found.source_urls.len(), 1, "{}", found.answer);
    assert_eq!(providers(&found, 1), ["zenodo"]);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_budget_retry_keeps_failures_until_the_interrupted_round_finishes() {
    let review = local(1).await;
    let first = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| json!({"malformed":true}),
            review.send(
                "只查 DataCite，找GWAS、空转数据集，每个方向至少一个",
                FIRST,
                PROJECT,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        first.agent_run.unwrap().stop_reason,
        StopReason::SearchPageLimit
    );
    let next = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(
                    args["query"],
                    expected_query(source, "spatial transcriptomics")
                );
                dataset(source, args)
            },
            review.send("继续检索", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(next.agent_run.unwrap().stop_reason, StopReason::ToolError);
    assert!(
        next.answer.contains("查询失败，未能核实"),
        "{}",
        next.answer
    );
    assert_eq!(
        next.research_tool.unwrap().status,
        ResearchToolStatus::Failed
    );
    let filled = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(args["query"], expected_query(source, "GWAS"));
                dataset(source, args)
            },
            review.send("继续检索", LAST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(filled.source_urls.len(), 2);
    assert_eq!(
        filled.research_tool.unwrap().status,
        ResearchToolStatus::Succeeded
    );
    assert!(!filled.answer.contains("查询失败"), "{}", filled.answer);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn dataset_budget_retry_rebuilds_legacy_or_invalid_queues_within_the_original_scope() {
    for replacement in [
        None,
        Some(json!({"repository":"zenodo", "pending":[[1,0]]})),
        Some(json!({"repository":"datacite", "pending":[[99,0]]})),
        Some(json!({"repository":"datacite", "pending":[[1,255]]})),
    ] {
        let review = local(1).await;
        SEARCH_PAGE_FIXTURE
            .scope(
                dataset,
                review.send(
                    "只查 DataCite，找GWAS、空转数据集，每个方向至少两个",
                    FIRST,
                    PROJECT,
                ),
            )
            .await
            .unwrap();
        let store = ChatStore::new(review.directory.path().into());
        let (revision, chat) = store.load().await.unwrap();
        let mut raw = serde_json::to_value(chat).unwrap();
        let task = &mut raw["turns"][0]["research_tool"]["dataset_search"];
        assert!(task["cursor"].is_object());
        if let Some(mut value) = replacement {
            value["outcomes"] = task["cursor"]["outcomes"].take();
            task["cursor"] = value;
        } else {
            task.as_object_mut().unwrap().remove("cursor");
        }
        store
            .save(revision, serde_json::from_value(raw).unwrap())
            .await
            .unwrap();
        let next = SEARCH_PAGE_FIXTURE
            .scope(
                |source, args| {
                    assert_eq!(source, "datacite");
                    assert_eq!(args["query"], expected_query(source, "GWAS"));
                    three(source, args)
                },
                review.send("继续检索", NEXT_TURN, PROJECT),
            )
            .await
            .unwrap();
        assert_eq!(next.source_urls.len(), 3, "{}", next.answer);
        assert_eq!(next.agent_run.unwrap().tool_calls, 1);
        assert_no_calls(&review.provider);
    }
}
