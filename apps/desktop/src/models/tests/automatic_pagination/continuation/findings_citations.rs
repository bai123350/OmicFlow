use super::*;

const QUESTION: &str = "请调研两篇肝癌论文并总结主要发现。";
const TITLE_ONLY: &str = r#"{"answer":"未经核实的结果 [2]。另有字面编号 `[1]`。"}"#;

#[tokio::test]
async fn opposing_passages_and_their_conditions_survive_reopening_the_research_turn() {
    let review = Review::configured().await;
    let conclusion = "评分可能得到改善 [1] [2]。";
    let response = json!({
        "answer": conclusion,
        "claims": [{"text": conclusion, "conditions": "", "evidence": [
            {"source_id":1,"relation":"supports","quote":"Scores improved.","condition":"Small samples."},
            {"source_id":2,"relation":"contradicts","quote":"Scores fell.","condition":"Large samples."}
        ]}]
    });
    let model = review.model(vec![SELECT.to_owned(), response.to_string()]);
    let connector = review.connector.try_clone().unwrap();
    let pubmed = thread::spawn(move || {
        serve_pubmed_pages(
            connector,
            vec![(0, 2, false)],
            None,
            2,
            "liver cancer",
            |id| {
                Some(
                    if id == "101" {
                        "Small samples. Scores improved."
                    } else {
                        "Large samples. Scores fell."
                    }
                    .into(),
                )
            },
        );
    });
    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    pubmed.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 2);
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    let saved = chat
        .history()
        .iter()
        .find(|t| t.request_id.as_deref() == Some(FIRST))
        .unwrap();
    for receipt in [&turn, saved] {
        let activity = serde_json::to_value(&receipt.research_tool).unwrap();
        let claims = &activity["source_evidence"]["claims"];
        assert_eq!(claims[0]["text"], conclusion);
        assert_eq!(claims[0]["evidence"], response["claims"][0]["evidence"]);
    }
}

#[tokio::test]
async fn failed_synthesis_delivers_a_bounded_excerpt_under_its_verified_source() {
    let review = Review::configured().await;
    let model = review.model(vec![SELECT, r#"{"unexpected":"unusable draft"}"#]);
    let opening = "Objective: Assess a change in symptoms.";
    let conclusion = "Conclusion: No improvement was observed.";
    let abstract_text = format!("{opening} {}{conclusion}", "随访记录已核对。 ".repeat(350));
    let supplement = json!({"structuredContent":{"articles":[
        {"identifiers":{"pmid":"102"},"abstract":abstract_text},
        {"identifiers":{"pmid":"103"},"abstract":null}
    ]}});
    let connector = review.connector.try_clone().unwrap();
    let pubmed = thread::spawn(move || {
        serve_pages(
            connector,
            vec![(0, 3, false)],
            Some((&["102", "103"], supplement)),
            3,
        );
    });
    let turn = review
        .send(
            "请调研三篇肝癌论文，先读至少两篇相关摘要，再总结主要发现。",
            FIRST,
            None,
        )
        .await
        .unwrap();
    pubmed.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 2);
    assert!(turn.answer.contains("模型未按约定返回科研回答"));
    let (first, rest) = turn.answer.split_once("[2] Article 102").unwrap();
    let (second, third) = rest.split_once("[3] Article 103").unwrap();
    let (_, excerpt) = second.split_once("原文节选 · ").unwrap();
    let excerpt = excerpt.trim_end();
    assert!(excerpt.len() <= 500 && !excerpt.contains('\n'));
    assert!(excerpt.starts_with(opening) && excerpt.ends_with(conclusion));
    let (head, tail) = excerpt.split_once(" …（摘要中段已省略）… ").unwrap();
    assert!(abstract_text.starts_with(head) && abstract_text.ends_with(tail));
    assert!(!first.contains(conclusion) && !third.contains("原文节选"));
    assert!(!turn.answer.contains("unusable draft"));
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
