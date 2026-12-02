//! The model runs on loopback. Both literature pages come from public PubMed.
use super::*;
use kagent_core::agent::research_loop::ResearchToolStatus;

const QUESTION: &str = "继续调研黑色素瘤的文献";

async fn public_turn(review: &Review, id: &str) -> ChatTurn {
    let turn = tokio::time::timeout(
        Duration::from_secs(90),
        review.run_turn(QUESTION, id, None, None),
    )
    .await
    .expect("public PubMed turn timed out")
    .expect("research turn failed");
    // A failed live lookup may finish the turn before it contacts the provider.
    assert!(
        turn.research_tool
            .as_ref()
            .and_then(|tool| tool.synthesis_sources.as_ref())
            .is_some(),
        "turn did not complete synthesis: {}",
        turn.answer
    );
    turn
}

fn model_for_page(review: &Review, previous_count: usize) -> thread::JoinHandle<(usize, Value)> {
    let listener = review.provider.try_clone().unwrap();
    thread::spawn(move || {
        if previous_count == 0 {
            mock_exchange(&listener, "200 OK", |_, _| {
                reply(
                    r#"{"action":"research","tool":{"name":"pubmed_search","query":"黑色素瘤"}}"#,
                    "stop",
                )
                .to_string()
            });
        }
        let mut observation = None;
        mock_exchange(&listener, "200 OK", |_, packet| {
            let input: Value =
                serde_json::from_str(packet["messages"][1]["content"].as_str().unwrap()).unwrap();
            let rows = input["context"]["observations"]
                .as_array()
                .expect("expected synthesis");
            let row = rows
                .iter()
                .find(|row| {
                    row["id"]
                        .as_u64()
                        .is_some_and(|id| id > previous_count as u64)
                        && row["level"] == "摘要"
                        && row["text"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty())
                })
                .expect("no newly admitted readable PubMed abstract in the live synthesis window");
            let cited = row["id"].as_u64().unwrap() as usize;
            observation = Some((cited, input["context"].clone()));
            reply(
                &json!({"answer":format!("本轮核对的新增摘要见 [{cited}]。")}).to_string(),
                "stop",
            )
            .to_string()
        });
        observation.unwrap()
    })
}

fn bibliography(turn: &ChatTurn, cited: usize, context: &Value) -> Vec<String> {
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
        .any(|row| row.id == cited && row.level == "摘要"));
    let observed = context["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == cited)
        .unwrap();
    let pmid = &pmids[cited - 1];
    let (prose, sources) = turn
        .answer
        .rsplit_once("\n\n来源\n\n")
        .expect("host source list");
    assert!(prose.contains(&format!("本轮核对的新增摘要见 [{cited}]。")));
    let prefix = format!("[{cited}] ");
    let entry = sources
        .split("\n\n")
        .find_map(|entry| entry.strip_prefix(&prefix))
        .unwrap();
    assert!(entry.starts_with(observed["title"].as_str().unwrap()));
    assert!(entry.contains(&format!(
        " · 摘要\nPMID {pmid} · https://pubmed.ncbi.nlm.nih.gov/{pmid}/"
    )));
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
    let model = model_for_page(&review, 0);
    let first = public_turn(&review, FIRST).await;
    let (first_cited, first_context) = model.join().unwrap();
    let first_pmids = bibliography(&first, first_cited, &first_context);
    let first_offset = offset(&review).await;
    assert!(first_offset >= first_pmids.len() as u64);
    assert_eq!(
        first.agent_run.unwrap().iterations,
        2,
        "only routing and synthesis need a model"
    );
    assert!(first_context["observations"]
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
    let model = model_for_page(&review, first_pmids.len());
    let resumed = public_turn(&review, NEXT_TURN).await;
    let (next_cited, next_context) = model.join().unwrap();
    assert!(next_cited >= next);
    let pmids = bibliography(&resumed, next_cited, &next_context);
    let next_offset = offset(&review).await;
    assert!(pmids.starts_with(&first_pmids));
    assert!(pmids[next - 1..]
        .iter()
        .all(|pmid| !first_pmids.contains(pmid)));
    assert!(next_offset > first_offset);
    assert_eq!(resumed.agent_run.unwrap().iterations, 1);
    assert_eq!(next_context["source_count"], pmids.len());
    assert_no_calls(&review.provider);
    eprintln!(
        "verified PubMed papers {} -> {}, offsets {first_offset} -> {next_offset}; cited abstracts [{first_cited}] PMID {} and [{next_cited}] PMID {}",
        first_pmids.len(),
        pmids.len(),
        first_pmids[first_cited-1],
        pmids[next_cited-1],
    );
}
