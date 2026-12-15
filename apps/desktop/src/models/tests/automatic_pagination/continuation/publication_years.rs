use super::*;
use crate::research::publication_years::TODAY_FIXTURE;
use crate::research::sources::SEARCH_PAGE_FIXTURE;
use chrono::NaiveDate;
use std::cell::RefCell;

const SELECT_MELANOMA: &str =
    r#"{"action":"research","tool":{"name":"pubmed_search","query":"黑色素瘤"}}"#;
const FIRST_SUMMARY: &str = r#"{"answer":"本次题录见 [1] 和 [5]。"}"#;

fn pubmed_page(
    review: &Review,
    offset: usize,
    total: usize,
    query: &'static str,
) -> thread::JoinHandle<()> {
    review.page_for_query(offset, 5, total, query)
}

fn assert_applied_years(turn: &ChatTurn, request: &Value, from: u16, to: u16, lookups: usize) {
    assert_applied_scope(
        turn,
        request,
        &json!({"from":from,"to":to}),
        &format!("发表年份 · {from}–{to} 年"),
        lookups,
    );
}

fn assert_applied_scope(
    turn: &ChatTurn,
    request: &Value,
    expected: &Value,
    label: &str,
    lookups: usize,
) {
    assert_eq!(&request["context"]["publication_years"], expected);
    let steps = &turn.execution_trace.as_ref().unwrap().steps;
    assert_eq!(
        steps
            .iter()
            .filter(|step| step.output.contains(label))
            .count(),
        lookups,
        "each actual lookup reports its publication years"
    );
}

#[tokio::test]
async fn a_relative_period_is_fixed_at_search_start_and_recomputed_for_a_fresh_search() {
    let review = Review::configured().await;
    let started = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
    let later = started.succ_opt().unwrap();
    let question = "请查近三年发表的 5 篇黑色素瘤文献。";
    let first_query = "(melanoma) AND 2023/12/02:2026/12/02[dp]";
    let first_scope = json!({"from_date":"2023-12-02","to_date":"2026-12-02"});

    let model = review.model(vec![SELECT_MELANOMA, FIRST_SUMMARY]);
    let mcp = pubmed_page(&review, 0, 10, first_query);
    let first = TODAY_FIXTURE
        .scope(started, review.send(question, FIRST, None))
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests[0]["context"]["publication_years"], first_scope);
    assert_eq!(requests[1]["context"]["publication_years"], first_scope);
    assert!(first
        .execution_trace
        .as_ref()
        .unwrap()
        .steps
        .iter()
        .any(|step| step.output.contains("发表日期 · 2023-12-02 至 2026-12-02")));
    assert!(first.research_tool.as_ref().unwrap().can_continue);

    let model = review.model(vec![r#"{"answer":"续查题录见 [1] 和 [10]。"}"#]);
    let mcp = pubmed_page(&review, 5, 10, first_query);
    let resumed = TODAY_FIXTURE
        .scope(
            later,
            review.send("继续调研近三年发表的黑色素瘤文献", NEXT_TURN, None),
        )
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests[0]["context"]["publication_years"], first_scope);
    assert_eq!(resumed.source_urls.len(), 10);
    let history = json!(resumed.research_tool.as_ref().unwrap().database_searches);
    assert_eq!(history[0]["batches"][0]["query"], first_query);
    assert_eq!(history[0]["batches"][1]["query"], first_query);
    assert_eq!(&resumed.source_urls[..5], &first.source_urls);

    let model = review.model(vec![SELECT_MELANOMA, FIRST_SUMMARY]);
    let mcp = pubmed_page(&review, 0, 5, "(melanoma) AND 2023/12/03:2026/12/03[dp]");
    let fresh = TODAY_FIXTURE
        .scope(later, review.send(question, LAST, None))
        .await
        .unwrap();
    mcp.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(
        requests[1]["context"]["publication_years"],
        json!({"from_date":"2023-12-03","to_date":"2026-12-03"})
    );
    assert_eq!(fresh.source_urls.len(), 5);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn pubmed_year_scope_survives_translation_and_reopen_until_the_user_changes_it() {
    const SELECT_UVEITIS: &str =
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"葡萄膜炎"}}"#;
    const UVEITIS: &str = r#"{"query":"uveitis"}"#;
    let review = Review::configured().await;
    let model = review.model(vec![SELECT_UVEITIS, UVEITIS, FIRST_SUMMARY]);
    let first_page = pubmed_page(&review, 0, 15, "(uveitis) AND 2024:2025[dp]");
    let first = review
        .send(
            "请查 2024 年至 2025 年发表的 5 篇葡萄膜炎文献。",
            FIRST,
            None,
        )
        .await
        .unwrap();
    first_page.join().unwrap();
    let requests = model.join().unwrap();
    assert_eq!(requests[1]["question"], "葡萄膜炎");
    assert_eq!(requests[1]["context"], json!({"previous_query":null}));
    assert_applied_years(&first, &requests[2], 2024, 2025, 1);
    assert!(first.research_tool.as_ref().unwrap().can_continue);
    assert_eq!(first.source_urls.len(), 5);

    // A legacy date-bounded question was saved without actually sending its
    // year filter. That bibliography cannot be relabeled as filtered on reopen.
    let store = ChatStore::new(review.directory.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let saved = chat.literature_cursor(None).unwrap().clone();
    let mut legacy = saved.clone();
    for path in ["/origin", "/state/progress/pubmed_cursor"] {
        legacy
            .pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("publication_years")
            .unwrap();
    }
    chat.remember_literature_cursor(None, FIRST, legacy);
    store.save(revision, chat).await.unwrap();
    let error = review
        .send("下一页", "00000000-0000-4000-8000-000000000204", None)
        .await
        .expect_err("a legacy bibliography without an applied filter needs a fresh search");
    assert!(error.contains("未应用当前发表年份条件"), "{error}");
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
    let (revision, mut chat) = store.load().await.unwrap();
    chat.remember_literature_cursor(None, FIRST, saved);
    store.save(revision, chat).await.unwrap();

    let model = review.model(vec![r#"{"answer":"继续检索 [1] 和 [10]。"}"#]);
    let next_page = pubmed_page(&review, 5, 15, "(uveitis) AND 2024:2025[dp]");
    let resumed = review
        .send("继续调研2024年至2025年的葡萄膜炎文献", NEXT_TURN, None)
        .await
        .unwrap();
    next_page.join().unwrap();
    let requests = model.join().unwrap();
    assert_applied_years(&resumed, &requests[0], 2024, 2025, 1);
    assert_eq!(requests[0]["context"]["source_count"], 10);
    assert_eq!(resumed.source_urls.len(), 10);
    assert_eq!(&resumed.source_urls[..5], &first.source_urls);
    assert!(resumed.research_tool.as_ref().unwrap().can_continue);
    assert!(resumed.answer.contains("[10] Article 110"));

    // A new qualifier must start at offset zero even though the earlier
    // bibliography has an unread page for this same subject.
    let model = review.model(vec![SELECT_UVEITIS, UVEITIS, FIRST_SUMMARY]);
    let new_page = pubmed_page(&review, 0, 5, "(uveitis) AND 2020:2021[dp]");
    let narrowed = review
        .send(
            "继续调研 2020 年至 2021 年发表的 5 篇葡萄膜炎文献。",
            LAST,
            None,
        )
        .await
        .unwrap();
    new_page.join().unwrap();
    let requests = model.join().unwrap();
    assert_applied_years(&narrowed, &requests[2], 2020, 2021, 1);
    assert_eq!(requests[2]["context"]["source_count"], 5);
    assert_eq!(narrowed.source_urls.len(), 5);
    assert!(!narrowed.research_tool.as_ref().unwrap().can_continue);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

tokio::task_local! {
    static INDEX_CALLS: RefCell<Vec<(String, usize, Value)>>;
}

fn period_index(source: &str, args: &Value) -> Value {
    assert_eq!(args["query"], "melanoma");
    let page = args
        .get("page_index")
        .map_or(0, |v| v.as_u64().unwrap() as usize);
    INDEX_CALLS.with(|calls| {
        calls
            .borrow_mut()
            .push((source.to_owned(), page, args["publication_years"].clone()))
    });
    match (source, page) {
        ("crossref", 0) => {
            assert_eq!(args["papers_only"], true);
            json!({"records":[],"total":0,"has_more":false})
        }
        ("openalex", 0 | 1) => {
            assert!(args.get("papers_only").is_none());
            let records: Vec<_> = (page * 5 + 1..=(page * 5 + 5).min(8))
                .map(|n| {
                    let id = format!("W{}", 10000000 + n);
                    json!({"id":id,"title":format!("OpenAlex paper {n}"),
                           "url":format!("https://openalex.org/{id}"),"detail":null})
                })
                .collect();
            json!({"records":records,"total":8,"has_more":page == 0})
        }
        _ => panic!("unexpected index {source} at page {page}"),
    }
}

#[tokio::test]
async fn the_backup_index_uses_the_same_publication_scope_on_its_saved_next_page() {
    let started = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
    let later = started.succ_opt().unwrap();
    for (question, expected, label) in [
        (
            "请在 Crossref 和 OpenAlex 查询 2024 年至 2025 年发表的 8 篇 melanoma 论文。",
            json!({"from":2024,"to":2025}),
            "发表年份 · 2024–2025 年",
        ),
        (
            "请在 Crossref 和 OpenAlex 查询近3年发表的 8 篇 melanoma 论文。",
            json!({"from_date":"2023-12-02","to_date":"2026-12-02"}),
            "发表日期 · 2023-12-02 至 2026-12-02",
        ),
    ] {
        let review = Review::configured().await;
        ChatStore::new(review.directory.path().into())
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_search_pages: Some(2),
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();
        INDEX_CALLS
        .scope(
            RefCell::new(Vec::new()),
            SEARCH_PAGE_FIXTURE.scope(period_index, async {
                let first_model = review.model(vec![
                    r#"{"action":"research","tool":{"name":"source_search","source":"crossref","query":"melanoma"},"secondary_index":"openalex"}"#,
                    FIRST_SUMMARY,
                ]);
                let first = TODAY_FIXTURE.scope(started, review.send(question, FIRST, None)).await.unwrap();
                let requests = first_model.join().unwrap();
                assert_applied_scope(&first, &requests[1], &expected, label, 2);
                assert_eq!(first.agent_run.unwrap().stop_reason, StopReason::SearchPageLimit);
                assert_eq!(first.source_urls.len(), 5);
                assert!(first.research_tool.as_ref().unwrap().can_continue);

                let resumed_model = review.model(vec![r#"{"answer":"两批题录见 [1] 和 [8]。"}"#]);
                let resumed = TODAY_FIXTURE.scope(later, review.send("继续", NEXT_TURN, None)).await.unwrap();
                let requests = resumed_model.join().unwrap();
                assert_applied_scope(&resumed, &requests[0], &expected, label, 1);
                assert_eq!(resumed.agent_run.unwrap().tool_calls, 1);
                assert_eq!(resumed.source_urls.len(), 8);
                assert_eq!(&resumed.source_urls[..5], &first.source_urls);
                assert!(resumed.answer.contains("[8] OpenAlex paper 8"));
                assert!(!resumed.research_tool.as_ref().unwrap().can_continue);
                INDEX_CALLS.with(|calls| assert_eq!(
                    *calls.borrow(),
                    [("crossref".into(), 0, expected.clone()), ("openalex".into(), 0, expected.clone()), ("openalex".into(), 1, expected.clone())],
                ));
            })
        )
        .await;
        assert_no_calls(&review.provider);
        assert_no_calls(&review.connector);
    }
}

#[tokio::test]
async fn year_scoped_search_skips_an_unsupported_backup_with_an_explicit_note() {
    let review = Review::configured().await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"melanoma"},"secondary_index":"arxiv"}"#,
        FIRST_SUMMARY,
    ]);
    let primary = pubmed_page(&review, 0, 5, "(melanoma) AND 2024:2025[dp]");
    let turn = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected source {source}"),
            review.send(
                "请查 2024 年至 2025 年发表的 5 篇 melanoma 论文，补充 arXiv 检索结果。",
                FIRST,
                None,
            ),
        )
        .await
        .unwrap();
    primary.join().unwrap();
    let requests = model.join().unwrap();
    assert_applied_years(&turn, &requests[1], 2024, 2025, 1);
    assert_eq!(turn.source_urls.len(), 5);
    assert_eq!(turn.agent_run.unwrap().tool_calls, 1);
    assert!(turn.answer.contains("无法限定发表年份，已跳过该补充来源"));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn an_exclusive_index_rejects_an_unavailable_year_filter_before_searching() {
    let review = Review::configured().await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"source_search","source":"arxiv","query":"melanoma"}}"#,
    ]);
    let result = SEARCH_PAGE_FIXTURE
        .scope(
            |source, _| panic!("unexpected source {source}"),
            review.send(
                "请只查 arXiv 上 2024 年至 2025 年发表的 melanoma 论文。",
                FIRST,
                None,
            ),
        )
        .await;
    model.join().unwrap();
    let error =
        result.expect_err("an unsupported exclusive source must say the filter is unavailable");
    assert!(error.contains("发表年份"), "{error}");
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
