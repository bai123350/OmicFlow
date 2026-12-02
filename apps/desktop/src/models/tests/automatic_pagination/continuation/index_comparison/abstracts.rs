use super::*;

const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;
const EXTRA_ABSTRACT: &str = "Verified abstract read separately for PMID 102.";

#[tokio::test]
async fn crossref_primary_meets_an_abstract_minimum_with_verified_secondary_pubmed_evidence() {
    let review = configured(2).await;
    let model = review.model(vec![ROUTE, r#"{"answer":"两篇摘要的证据见 [2] 和 [3]。"}"#]);
    let listener = review.connector.try_clone().unwrap();
    let pubmed = thread::spawn(move || {
        serve_pages(
            listener,
            vec![(0, 2, false)],
            Some((
                &["102"],
                json!({"structuredContent":{"articles":[
                    {"identifiers":{"pmid":"102"},"abstract":EXTRA_ABSTRACT}
                ]}}),
            )),
            2,
        );
    });
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, args| {
                assert_eq!(source, "crossref");
                assert_eq!(args, &json!({"query":"liver cancer","papers_only":true}));
                json!({"records":[{
                    "id":"10.1234/crossref-only", "title":"Crossref-only paper",
                    "url":"https://doi.org/10.1234/crossref-only",
                    "detail":"Text from Crossref catalogue metadata."
                }], "total":1, "has_more":false})
            },
            review.send(
                "请用 Crossref 和 PubMed 检索三篇 liver cancer 文献，先读至少两篇相关摘要，再总结主要发现。",
                FIRST,
                None,
            ),
        )
        .await
        .unwrap();
    assert!(
        turn.answer.contains("两篇摘要的证据见 [2] 和 [3]"),
        "{}",
        turn.answer
    );
    pubmed.join().unwrap();
    let requests = model.join().unwrap();
    let context = &requests[1]["context"];
    assert_eq!(context["source_count"], 3);
    let abstracts: Vec<_> = context["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["level"] == "摘要")
        .collect();
    assert_eq!(abstracts.len(), 2);
    for (id, text) in [(2, "Verified abstract."), (3, EXTRA_ABSTRACT)] {
        let row = abstracts.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(row["providers"], json!(["pubmed"]));
        assert!(row["text"].as_str().unwrap().contains(text));
        assert_eq!(providers(&turn, id), ["pubmed"]);
    }
    assert_eq!(providers(&turn, 1), ["crossref"]);
    assert_synthesis_sources(&turn, std::slice::from_ref(context));
    let run = turn.agent_run.unwrap();
    assert_eq!(run.tool_calls, 3);
    assert_eq!(run.stop_reason, StopReason::Completed);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
