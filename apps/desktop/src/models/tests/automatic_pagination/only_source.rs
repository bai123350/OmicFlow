use super::*;

#[tokio::test]
async fn an_exclusive_pubmed_request_overrides_a_wrong_index_and_prevents_the_extra_lookup() {
    let proposed = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"肝癌"},"secondary_index":"openalex"}"#;
    let (turn, _) = run(
        "请只用 PubMed 检索 3 篇肝癌论文",
        vec![proposed, r#"{"answer":"收录的论文见 [3]。"}"#],
        vec![(0, 3, false)],
        None,
    )
    .await;
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(turn.answer.contains("[3] Article 103"));
    assert_eq!(turn.source_urls.len(), 3);
    assert!(turn
        .source_urls
        .iter()
        .all(|url| url.starts_with("https://pubmed.ncbi.nlm.nih.gov/")));
}

#[tokio::test]
async fn an_exclusive_survey_can_page_without_offering_another_database_for_citations() {
    let route = r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌"}}"#;
    let (_, contexts) = run(
        "只查 PubMed，调研 7 篇肝癌文献",
        vec![
            route,
            r#"{"action":"finish"}"#,
            r#"{"answer":"最后一条是 [7]。"}"#,
        ],
        vec![(0, 5, false), (5, 2, false)],
        None,
    )
    .await;
    assert_eq!(contexts[1]["available_citation_sources"], json!([]));
    assert_eq!(contexts[1]["can_read_next"], true);
}

#[tokio::test]
async fn an_exclusive_pubmed_crossref_pair_keeps_openalex_out_of_the_paging_menu() {
    let route = r#"{"action":"research","tool":{"name":"pubmed_search","query":"肝癌"},"secondary_index":"crossref"}"#;
    let (_, contexts) = crate::research::sources::SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "crossref");
                assert_eq!(args["query"], "liver cancer");
                json!({"records":[{"id":"10.1234/supplement","title":"Supplement",
                    "url":"https://doi.org/10.1234/supplement"}],"has_more":false,"total":1})
            },
            run_fixture(
                "只用 PubMed 和 Crossref 检索 7 篇肝癌论文",
                vec![route, FINISH, r#"{"answer":"新增题录见 [7]。"}"#],
                Some(3),
                3,
                7,
                |mcp| serve_pages(mcp, vec![(0, 5, false), (5, 1, false)], None, 15),
            ),
        )
        .await;
    assert_eq!(contexts[1]["index_comparison"]["status"], "searched");
    assert_eq!(contexts[1]["can_read_next"], true);
    assert_eq!(contexts[1]["available_citation_sources"], json!([]));
}
