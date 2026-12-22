use super::*;
use crate::research::extensions::ExtensionPreferences;

const URL: &str = "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE100";

fn series(source: &str, args: &Value) -> Value {
    assert_eq!(source, "geo");
    assert_eq!(args["query"], "single-cell");
    json!({"records":[{"id":"GSE100", "title":"GSE100 · Single-cell test fixture","url":URL}],
        "has_more":false})
}

#[tokio::test]
async fn direct_ncbi_requests_keep_the_series_page_and_source_scope() {
    for question in [
        "只查 NCBI GEO，找单细胞数据集",
        "找单细胞数据集，给我类似于 NCBI 的链接",
        "在 NCBI 上找单细胞数据集",
    ] {
        let review = configured(4).await;
        let turn = search(&review, question, series).await;
        assert_eq!(turn.source_urls, [URL]);
        assert!(turn.answer.contains(URL));
        assert_eq!(providers(&turn, 1), ["geo"]);
        let task = turn.research_tool.unwrap().dataset_search.unwrap();
        assert_eq!(task.repository.as_deref(), Some("geo"));
        assert_eq!(task.groups[0].label, "单细胞");
        let links = review
            .send("给我第1个数据集的链接", NEXT_TURN, None)
            .await
            .unwrap();
        assert_eq!(links.source_urls, [URL]);
        assert_no_calls(&review.provider);
    }
}

#[tokio::test]
async fn no_geo_results_or_disabled_source_never_substitutes_another_repository() {
    let review = configured(4).await;
    let question = "只查 NCBI，找单细胞数据集";
    let turn = search(&review, question, |source, _| {
        assert_eq!(source, "geo");
        json!({"records":[], "has_more":false})
    })
    .await;
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(turn.source_urls.is_empty());
    let store = ChatStore::new(review.directory.path().into());
    ExtensionPreferences::set(&store, "geo", false)
        .await
        .unwrap();
    let err = SEARCH_PAGE_FIXTURE
        .scope(
            |_, _| panic!("disabled GEO"),
            review.send(question, NEXT_TURN, None),
        )
        .await
        .unwrap_err();
    assert!(err.contains("启用"), "{err}");
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn series_number_routes_to_geo_without_a_database_prefix_or_fallback() {
    for question in ["找 GSE100 数据集", "给我 gse100 的链接"] {
        let review = configured(4).await;
        let turn = search(&review, question, |source, args| {
            assert_eq!(source, "geo");
            assert!(args["query"]
                .as_str()
                .unwrap()
                .eq_ignore_ascii_case("GSE100"));
            json!({"records":[], "has_more":false})
        })
        .await;
        assert!(turn.source_urls.is_empty());
        assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    }
}

#[tokio::test]
#[ignore = "queries NCBI GEO public metadata"]
async fn live_geo_series_page() {
    let review = configured(1).await;
    let turn = review
        .run_turn("给我 GSE100 的链接", FIRST, None, None)
        .await
        .unwrap();
    assert_eq!(turn.source_urls, [URL], "{turn:#?}");
    let links = review
        .send("给我类似于 NCBI 的链接", NEXT_TURN, None)
        .await
        .unwrap();
    assert_eq!(links.source_urls, [URL]);
    assert_eq!(links.mode, "replay");
    assert_no_calls(&review.provider);
}
