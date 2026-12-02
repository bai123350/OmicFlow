use super::*;

const QUESTION: &str = "请调研两篇肝癌论文并总结主要发现。";
const TITLE_ONLY: &str = r#"{"answer":"未经核实的结果 [2]。另有字面编号 `[1]`。"}"#;

#[tokio::test]
async fn failed_synthesis_delivers_a_bounded_excerpt_under_its_verified_source() {
    let review = Review::configured().await;
    let model = review.model(vec![SELECT, r#"{"unexpected":"unusable draft"}"#]);
    let pubmed = review.page(0, 2, 2);
    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    pubmed.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 2);
    assert!(turn.answer.contains("模型未按约定返回科研回答"));
    let (_, first) = turn.answer.split_once("[1] Article 101").unwrap();
    let (first, second) = first.split_once("[2] Article 102").unwrap();
    let (_, excerpt) = first.split_once("原文节选 · ").unwrap();
    let excerpt = excerpt.trim_end().strip_suffix('…').unwrap();
    assert!(excerpt.starts_with("Verified abstract."));
    assert!("Verified abstract. ".repeat(100).starts_with(excerpt));
    assert!(!second.contains("原文节选") && !turn.answer.contains("unusable draft"));
    assert!(turn.research_tool.unwrap().synthesis_sources.is_none());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn findings_citations_retry_when_only_a_title_is_cited() {
    let review = Review::configured().await;
    let model = review.model(vec![
        SELECT,
        TITLE_ONLY,
        r#"{"answer":"可核实的摘要内容见 [1]，第二篇仅核对题录 [2]。"}"#,
    ]);
    let pubmed = review.page(0, 2, 2);
    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    pubmed.join().unwrap();
    assert!(!turn.answer.contains("未经核实的结果"));
    assert!(turn.answer.contains("可核实的摘要内容见 [1]"));

    let requests = model.join().unwrap();
    let first = &requests[1]["context"];
    let retry = &requests[2]["context"];
    assert_eq!(first["observations"], retry["observations"]);
    assert_eq!(retry["observations"][0]["level"], "摘要");
    assert_eq!(retry["observations"][1]["level"], "题录");
    let feedback = retry["citation_feedback"].as_str().unwrap();
    assert!(feedback.contains("摘要"));
    assert!(!retry.to_string().contains("未经核实的结果"));
    assert_synthesis_sources(&turn, std::slice::from_ref(retry));
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::Completed);
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}

#[tokio::test]
async fn findings_citations_keep_sources_when_the_retry_still_cites_only_titles() {
    let review = Review::configured().await;
    let model = review.model(vec![SELECT, TITLE_ONLY, TITLE_ONLY]);
    let pubmed = review.page(0, 2, 2);
    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    pubmed.join().unwrap();
    assert!(!turn.answer.contains("未经核实的结果"));
    assert_eq!(model.join().unwrap().len(), 3);
    assert!(turn.answer.contains("[1] Article 101"));
    assert!(turn.answer.contains("[2] Article 102"));
    assert!(turn.answer.contains("原文节选 · Verified abstract."));
    assert_eq!(turn.source_urls.len(), 2);
    assert_eq!(turn.agent_run.unwrap().stop_reason, StopReason::ModelError);
    assert!(turn.research_tool.unwrap().synthesis_sources.is_none());
    assert_no_calls(&review.provider);
    assert_no_calls(&review.connector);
}
