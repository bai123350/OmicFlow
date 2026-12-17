use super::*;

const LINKS: &str = "上面你给我的数据集的链接地址";
const PROJECT: Option<&str> = Some("omics");

async fn lookup(review: &Review) -> ChatTurn {
    SEARCH_PAGE_FIXTURE
        .scope(dataset, review.send(QUESTION, FIRST, PROJECT))
        .await
        .unwrap()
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
