use super::*;
use crate::research::extensions::ExtensionPreferences;

const REQUERY: &str = "换到 NCBI GEO 重新查";

#[tokio::test]
#[ignore = "queries NCBI GEO public series metadata by topic"]
async fn live_geo_requery_then_offline_link_replay() {
    let review = configured(1).await;
    let prior = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| {
                assert_eq!(source, "datacite");
                json!({"records":[{"id":"10.1234/fixture","title":"Single-cell test record",
                "url":"https://doi.org/10.1234/fixture"}],"has_more":false})
            },
            review.send("找单细胞数据集", FIRST, PROJECT),
        )
        .await
        .unwrap();
    assert_eq!(prior.source_urls.len(), 1);
    let turn = review
        .send("换到 GEO 重新查", NEXT_TURN, PROJECT)
        .await
        .unwrap();
    assert!(!turn.source_urls.is_empty(), "{}", turn.answer);
    assert!(turn
        .source_urls
        .iter()
        .all(|url| crate::research::sources::datasets::geo::accession(url).is_some()));
    let urls = review
        .send("给我类似于 NCBI 的链接，不要联网", LAST, PROJECT)
        .await
        .unwrap();
    assert_eq!(urls.source_urls, turn.source_urls);
    assert_eq!(urls.mode, "replay");
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn explicit_repository_change_reuses_public_directions_and_starts_new_numbering() {
    let review = configured(4).await;
    let first = lookup(&review).await;
    let strict = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("a request for links must not trigger a fresh search"),
            review.send("查一下这些数据集的 NCBI 链接", NEXT_TURN, PROJECT),
        )
        .await
        .unwrap();
    assert!(strict.source_urls.is_empty() && strict.answer.contains("换到 GEO 重新查"));
    let result = SEARCH_PAGE_FIXTURE.scope(|source, args| {
        assert_eq!(source, "geo");
        assert!(args.get("page_index").is_none());
        let term = args["query"].as_str().unwrap();
        let index = TERMS.iter().position(|&t| t == term).unwrap() + 1;
        json!({"records":[{"id":format!("GSE{index}"),"title":format!("GSE{index} · {term} transcriptomics"),
          "url":format!("https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE{index}")}],"has_more":false})
    }, review.send(REQUERY, LAST, PROJECT)).await.unwrap();
    assert!(result.answer.contains("新候选") && result.answer.contains("NCBI GEO"));
    assert_eq!(result.source_urls.len(), 4);
    assert!(result
        .source_urls
        .iter()
        .all(|url| !first.source_urls.contains(url)));
    let tool = result.research_tool.as_ref().unwrap();
    assert_eq!(tool.database_searches.len(), 1);
    let task = tool.dataset_search.as_ref().unwrap();
    assert_eq!(task.repository.as_deref(), Some("geo"));
    assert_eq!(task.groups[0].ids, [1]);
    let retry = SEARCH_PAGE_FIXTURE
        .scope(|_, _| panic!("repeat"), review.send(REQUERY, LAST, PROJECT))
        .await
        .unwrap();
    assert_eq!(retry.answer, result.answer);
    let links = review
        .send("只给我第 2 条的 GEO 链接", AGAIN, PROJECT)
        .await
        .unwrap();
    assert_eq!(links.source_urls, result.source_urls[1..2]);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn repository_change_requires_active_project_enabled_source_and_online_turn() {
    let review = configured(4).await;
    lookup(&review).await;
    let store = ChatStore::new(review.directory.path().into());
    SEARCH_PAGE_FIXTURE
        .scope(|_, _| panic!("forbidden search"), async {
            assert!(review
                .send(REQUERY, NEXT_TURN, Some("other"))
                .await
                .is_err());
            assert!(review
                .send("不要联网，换到 GEO 重新查", NEXT_TURN, PROJECT)
                .await
                .is_err());
            ExtensionPreferences::set(&store, "geo", false)
                .await
                .unwrap();
            let error = review.send(REQUERY, NEXT_TURN, PROJECT).await.unwrap_err();
            assert!(error.contains("已关闭"), "{error}");
            ExtensionPreferences::set(&store, "geo", true)
                .await
                .unwrap();
            store
                .write_research_setting(
                    "session_context_preferences",
                    json!({"dialogue":0,"compact":true}),
                )
                .await
                .unwrap();
            let disabled =
                crate::session_context::scope(&store, review.send(REQUERY, LAST, PROJECT))
                    .await
                    .unwrap_err();
            assert!(disabled.contains("没有可沿用"), "{disabled}");
        })
        .await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
