//! The model runs on loopback. Both literature pages come from public PubMed.
use super::*;
use kagent_core::agent::research_loop::ResearchToolStatus;

const QUESTION: &str = "继续调研黑色素瘤的文献";

async fn public_turn(review: &Review, id: &str) -> ChatTurn {
    tokio::time::timeout(
        Duration::from_secs(90),
        review.run_turn(QUESTION, id, None, None),
    )
    .await
    .expect("public PubMed turn timed out")
    .expect("research turn failed")
}

fn bibliography(turn: &ChatTurn, cited: usize) -> Vec<String> {
    let tool = turn.research_tool.as_ref().expect("research receipt");
    assert_eq!(tool.status, ResearchToolStatus::Succeeded);
    assert_eq!(tool.label, "PubMed MCP · 查题录");
    assert!(tool.can_continue);
    let bib = tool
        .pubmed_bibliography
        .as_ref()
        .expect("PubMed bibliography");
    let mut pmids = Vec::new();
    for source in &bib.sources {
        assert_eq!(source.id, pmids.len() + 1);
        assert_eq!(bib.pmid(source.id), Some(source.pmid.as_str()));
        assert!(turn
            .source_urls
            .contains(&format!("https://pubmed.ncbi.nlm.nih.gov/{}/", source.pmid)));
        pmids.push(source.pmid.clone());
    }
    assert!(pmids.len() >= cited);
    assert!(tool
        .synthesis_sources
        .as_ref()
        .unwrap()
        .iter()
        .any(|row| row.id == cited));
    let (prose, _) = turn
        .answer
        .rsplit_once("\n\n来源\n\n")
        .expect("host source list");
    assert!(prose.contains(&format!("本次取得的题录见 [{cited}]。")));
    pmids
}

async fn offset(review: &Review) -> u64 {
    let (_, chat) = ChatStore::new(review.directory.path().into())
        .load()
        .await
        .unwrap();
    let state = chat
        .literature_cursor(None)
        .expect("saved literature cursor");
    let cursor = &state["state"]["progress"]["pubmed_cursor"];
    assert_eq!(cursor["original_query"], "黑色素瘤");
    assert_eq!(cursor["sent_query"], "melanoma");
    assert_eq!(cursor["reformulated"], false);
    cursor["offset"].as_u64().expect("committed PubMed offset")
}

#[tokio::test]
#[ignore = "requires the public PubMed MCP service, uses a scripted loopback model"]
async fn live_pubmed_chinese_melanoma_continuation_keeps_verified_papers() {
    let review = Review::configured().await;
    let model = review.model(vec![
        r#"{"action":"research","tool":{"name":"pubmed_search","query":"黑色素瘤"}}"#,
        r#"{"answer":"本次取得的题录见 [1]。"}"#,
    ]);
    let first = public_turn(&review, FIRST).await;
    // Confirm the final scripted answer was consumed before joining the provider.
    // A failed live lookup may stop the agent before it requests synthesis.
    let first_pmids = bibliography(&first, 1);
    let first_offset = offset(&review).await;
    assert!(first_offset >= first_pmids.len() as u64);
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 2, "only routing and synthesis need a model");
    assert!(requests[1]["context"]["observations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| {
            let fields = &row["bibliography"];
            row["title"]
                .as_str()
                .is_some_and(|title| !title.is_empty() && title != "PubMed 未提供题名")
                && fields["authors"]
                    .as_array()
                    .is_some_and(|names| !names.is_empty())
                && fields["journal"].is_string()
                && fields["publication_date"].is_string()
        }));

    let next = first_pmids.len() + 1;
    let model = review.model(vec![
        json!({"answer":format!("本次取得的题录见 [{next}]。")}).to_string(),
    ]);
    let resumed = public_turn(&review, NEXT_TURN).await;
    let pmids = bibliography(&resumed, next);
    let next_offset = offset(&review).await;
    assert!(pmids.starts_with(&first_pmids));
    assert!(pmids[next - 1..]
        .iter()
        .all(|pmid| !first_pmids.contains(pmid)));
    assert!(next_offset > first_offset);
    assert_eq!(resumed.agent_run.unwrap().iterations, 1);
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 1, "the saved search resumes at synthesis");
    assert_eq!(requests[0]["context"]["source_count"], pmids.len());
    eprintln!(
        "verified PubMed papers {} -> {}, offsets {first_offset} -> {next_offset}",
        first_pmids.len(),
        pmids.len()
    );
}
