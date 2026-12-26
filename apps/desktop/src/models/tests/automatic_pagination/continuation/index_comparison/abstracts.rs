use super::*;

const ROUTE: &str = r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"liver cancer"},"secondary_index":"pubmed"}"#;
const EXTRA_ABSTRACT: &str = "Verified abstract read separately for PMID 102.";
const QUESTION: &str =
    "请用 Crossref 和 PubMed 检索三篇 liver cancer 文献，先读至少两篇相关摘要，再总结主要发现。";

fn crossref_paper(source: &str, args: &Value) -> Value {
    assert_eq!(source, "crossref");
    assert_eq!(args, &json!({"query":"liver cancer","papers_only":true}));
    json!({"records":[{
        "id":"10.1234/crossref-only", "title":"Crossref-only paper",
        "url":"https://doi.org/10.1234/crossref-only",
        "detail":"Text from Crossref catalogue metadata."
    }], "total":1, "has_more":false})
}

fn supplement_pmid_102(
    review: &Review,
    pages: Vec<(usize, usize, bool)>,
) -> thread::JoinHandle<()> {
    let listener = review.connector.try_clone().unwrap();
    thread::spawn(move || {
        serve_pages(
            listener,
            pages,
            Some((
                &["102"],
                json!({"structuredContent":{"articles":[
                    {"identifiers":{"pmid":"102","doi":"10.1234/supplement"},"abstract":EXTRA_ABSTRACT}
                ]}}),
            )),
            2,
        );
    })
}

#[tokio::test]
async fn crossref_primary_meets_an_abstract_minimum_with_verified_secondary_pubmed_evidence() {
    let review = configured(2).await;
    let model = review.model(vec![ROUTE, r#"{"answer":"两篇摘要的证据见 [2] 和 [3]。"}"#]);
    let pubmed = supplement_pmid_102(&review, vec![(0, 2, false)]);
    let turn = SEARCH_PAGE_FIXTURE
        .scope(crossref_paper, review.send(QUESTION, FIRST, None))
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
    assert!(turn
        .source_urls
        .iter()
        .any(|url| url == "https://doi.org/10.1234/supplement"));
    assert_synthesis_sources(&turn, std::slice::from_ref(context));
    let run = turn.agent_run.unwrap();
    assert_eq!(run.tool_calls, 3);
    assert_eq!(run.stop_reason, StopReason::Completed);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_conflicting_supplement_cannot_satisfy_an_abstract_minimum() {
    let review = configured(2).await;
    let model = review.model(vec![ROUTE]);
    let listener = review.connector.try_clone().unwrap();
    let pubmed = thread::spawn(move || {
        serve_pages(
            listener,
            vec![(0, 2, false)],
            Some((
                &["102"],
                json!({"structuredContent":{"articles":[
                    {"identifiers":{"pmid":"102","doi":"10.1234/crossref-only"},"abstract":EXTRA_ABSTRACT}
                ]}}),
            )),
            2,
        );
    });
    let turn = SEARCH_PAGE_FIXTURE
        .scope(crossref_paper, review.send(QUESTION, FIRST, None))
        .await
        .unwrap();
    pubmed.join().unwrap();
    model.join().unwrap();
    assert!(turn.answer.contains("冲突"), "{}", turn.answer);
    assert!(turn.answer.contains("未达到至少 2 篇"));
    assert!(!turn.answer.contains(EXTRA_ABSTRACT));
    assert_eq!(providers(&turn, 1), ["crossref"]);
    assert_eq!(providers(&turn, 3), ["pubmed"]);
    let receipt = turn.research_tool.unwrap().source_evidence.unwrap();
    assert!(receipt.sources[2].text.is_none());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn a_disabled_secondary_pubmed_preserves_the_pending_abstract_until_reenabled() {
    let review = Review::configured().await;
    let store = ChatStore::new(review.directory.path().into());
    let mut settings = AgentSettings {
        max_search_pages: Some(2),
        max_context_sources: Some(1),
        ..AgentSettings::default()
    };
    store
        .write_research_setting("agent", settings)
        .await
        .unwrap();
    let model = review.model(vec![ROUTE]);
    let page = review.page(0, 2, 2);
    let first = SEARCH_PAGE_FIXTURE
        .scope(crossref_paper, review.send(QUESTION, FIRST, None))
        .await
        .unwrap();
    page.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 1);
    assert!(first.research_tool.as_ref().unwrap().can_continue);
    assert!(first.answer.contains("未达到至少 2 篇"), "{}", first.answer);

    settings.max_context_sources = Some(3);
    store
        .write_research_setting("agent", settings)
        .await
        .unwrap();
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    let no_search_page: fn(&str, &Value) -> Value =
        |source, _| panic!("unexpected {source} search page during abstract review");
    let paused = SEARCH_PAGE_FIXTURE
        .scope(
            no_search_page,
            review.send_from("继续检索", NEXT_TURN, None, Some(FIRST)),
        )
        .await
        .unwrap();
    assert_eq!(paused.agent_run.as_ref().unwrap().tool_calls, 0);
    assert!(
        paused.answer.contains("PubMed MCP 已关闭，摘要补读已暂停"),
        "{}",
        paused.answer
    );
    assert!(paused.research_tool.as_ref().unwrap().can_continue);
    review
        .assert_receipt_intent(&paused, Some("review_abstracts"))
        .await;
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);

    ExtensionPreferences::set(&store, "pubmed", true)
        .await
        .unwrap();
    let model = review.model(vec![r#"{"answer":"核对了摘要 [2] 和 [3]。"}"#]);
    let abstracts = supplement_pmid_102(&review, vec![]);
    let resumed = SEARCH_PAGE_FIXTURE
        .scope(
            no_search_page,
            review.send_from("继续检索", LAST, None, Some(NEXT_TURN)),
        )
        .await
        .unwrap();
    abstracts.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    let context = &requests[0]["context"];
    assert_eq!(context["source_count"], 3);
    assert!(context["observations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == 3 && row["level"] == "摘要" && row["text"] == EXTRA_ABSTRACT));
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
