use super::*;

const FALSE_REPORT: &str = r#"{"answer":"本轮无法执行实时检索，且未提供原检索式和已收录的 5 条清单，因此以下是基于可见资料整理的候选补充，尚不能确认哪些是去重后的新增记录。可见资料见 [6]。"}"#;
const HONEST_LIMITS: &str = "已核对新摘要 [6]。尚未查阅全文。对于未接入的其他数据库，本轮无法执行实时检索。也不能确认本轮已检全所有符合条件的文献。";

async fn melanoma_first_page() -> (Review, Value) {
    let review = Review::configured().await;
    let model = review.model(vec![r#"{"answer":"首批摘要见 [1]。"}"#]);
    let page = review.page_for_query(0, 5, 7, "melanoma");
    let first = review
        .send("继续调研黑色素瘤的文献", FIRST, None)
        .await
        .unwrap();
    assert_eq!(first.source_urls.len(), 5);
    assert!(first.research_tool.unwrap().can_continue);
    page.join().unwrap();
    let context = model.join().unwrap().remove(0)["context"].clone();
    (review, context)
}

fn next_melanoma_page(review: &Review) -> thread::JoinHandle<()> {
    let listener = review.connector.try_clone().unwrap();
    thread::spawn(move || {
        serve_pubmed_pages(listener, vec![(5, 5, false)], None, 7, "melanoma", |pmid| {
            Some(format!("Verified new abstract for PMID {pmid}."))
        });
    })
}

fn assert_progress(context: &Value, previous: usize, added: usize) {
    let progress = &context["retrieval_progress"];
    assert_eq!(progress["previous_source_count"], previous);
    assert_eq!(progress["added_source_count"], added);
    assert_eq!(progress["total_source_count"], previous + added);
    assert_eq!(progress["first_added_id"], previous + 1);
    assert_eq!(progress["last_added_id"], previous + added);
}

fn assert_displayed_progress(turn: &ChatTurn) {
    let (prose, _) = turn.answer.rsplit_once("\n\n来源\n\n").unwrap();
    assert!(prose
        .lines()
        .any(|line| line.contains("新增") && line.contains('2')));
    assert!(prose.lines().any(|line| line.contains('7')
        && ["累计", "总计", "合计", "共", "总数"]
            .iter()
            .any(|word| line.contains(word))));
}

#[tokio::test]
async fn false_host_search_denial_is_rewritten_with_the_same_observations() {
    let (review, first_context) = melanoma_first_page().await;
    let model = review.model(vec![
        FALSE_REPORT.to_owned(),
        json!({"answer": HONEST_LIMITS}).to_string(),
    ]);
    let page = next_melanoma_page(&review);
    let turn = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    page.join().unwrap();
    assert!(
        turn.answer.contains(HONEST_LIMITS),
        "the contradicted draft was not replaced"
    );
    assert!(!turn.answer.contains("未提供原检索式"));
    assert!(!turn.answer.contains("尚不能确认哪些是去重后的新增记录"));
    assert_displayed_progress(&turn);
    let run = turn.agent_run.unwrap();
    assert_eq!((run.iterations, run.tool_calls), (2, 1));
    assert_eq!(turn.source_urls.len(), 7);
    let requests = model.join().unwrap();
    let initial = &requests[0]["context"];
    let retry = &requests[1]["context"];
    assert_progress(&first_context, 0, 5);
    assert_progress(initial, 5, 2);
    assert_eq!(initial["retrieval_progress"], retry["retrieval_progress"]);
    assert_eq!(initial["observations"], retry["observations"]);
    assert_synthesis_sources(&turn, std::slice::from_ref(retry));
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn budget_exhaustion_preserves_verified_material_instead_of_a_false_denial() {
    let (review, _) = melanoma_first_page().await;
    ChatStore::new(review.directory.path().into())
        .write_research_setting(
            "agent",
            AgentSettings {
                max_iterations: 1,
                max_search_pages: Some(1),
                max_context_sources: None,
            },
        )
        .await
        .unwrap();
    let model = review.model(vec![FALSE_REPORT]);
    let page = next_melanoma_page(&review);
    let turn = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    page.join().unwrap();
    assert!(!turn.answer.contains("本轮无法执行实时检索"));
    assert!(!turn.answer.contains("尚不能确认哪些是去重后的新增记录"));
    assert_displayed_progress(&turn);
    assert_eq!(turn.agent_run.unwrap().iterations, 1);
    let tool = turn.research_tool.as_ref().unwrap();
    assert!(tool.synthesis_sources.is_none());
    let bibliography = tool.pubmed_bibliography.as_ref().unwrap();
    assert_eq!(bibliography.pmid(6), Some("106"));
    assert_eq!(bibliography.pmid(7), Some("107"));
    assert!(turn.answer.contains("[6] Article 106") && turn.answer.contains("[7] Article 107"));
    assert!(turn.answer.contains("原文节选"));
    assert_eq!(turn.source_urls.len(), 7);
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn legitimate_limits_on_full_text_other_indexes_and_coverage_are_accepted_once() {
    let (review, _) = melanoma_first_page().await;
    let model = review.model(vec![json!({"answer": HONEST_LIMITS}).to_string()]);
    let page = next_melanoma_page(&review);
    let turn = review.send("继续检索", NEXT_TURN, None).await.unwrap();
    page.join().unwrap();
    assert!(turn.answer.contains(HONEST_LIMITS));
    assert!(turn
        .research_tool
        .as_ref()
        .unwrap()
        .synthesis_sources
        .is_some());
    assert_eq!(turn.agent_run.unwrap().iterations, 1);
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_progress(&requests[0]["context"], 5, 2);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
