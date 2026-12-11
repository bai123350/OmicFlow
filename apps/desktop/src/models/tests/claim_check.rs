use super::*;
use crate::{
    agent::claim_checks,
    models::picker::ModelPicker,
    research::{extensions::ExtensionPreferences, sources::ARXIV_FIXTURE_ENDPOINT},
    storage::{chat::ChatStore, claim_checks::ClaimKey},
};
use kagent_core::agent::research_loop::AgentSettings;

// Follow a real saved turn through scoped lookup, both HTTP clients, verdict and replay.
// Neither listener contacts a public endpoint. The test also counts actual searches.
#[tokio::test]
async fn scoped_claim_check_uses_new_passage_and_replays_without_network() {
    scoped_check(1).await;
}

#[tokio::test]
async fn paired_claim_searches_persist_their_verified_increment_on_reopen() {
    scoped_check(2).await;
}

async fn scoped_check(pages: u32) {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let provider = TcpListener::bind("127.0.0.1:0").unwrap();
    let index = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/atom", index.local_addr().unwrap());
    let selected = ModelSelection {
        provider: Provider::Custom,
        base_url: Some(format!("http://{}/v1/", provider.local_addr().unwrap())),
        model: Some("fixture".into()),
    };
    ModelPicker::default().add(&store, selected).await.unwrap();
    ExtensionPreferences::set(&store, "pubmed", false)
        .await
        .unwrap();
    store
        .write_research_setting(
            "literature",
            json!({
                "rows":5,"sort":"newest","from_year":2023,"to_year":2024,"work_type":"all"
            }),
        )
        .await
        .unwrap();
    const PROJECT: &str = "private-project-label";
    const CLAIM: &str = "The method improves external accuracy [1].";
    const ORIGINAL: &str = "12345678-1234-4123-8123-123456789021";
    const REQUEST: &str = "12345678-1234-4123-8123-123456789022";
    const ARTICLE: &str = "https://arxiv.org/abs/2401.12345";
    const RESULT: &str = "External accuracy did not improve on the independent dataset.";
    const INTERNAL: &str = "Only the internal training dataset was evaluated.";
    store
        .set_project_agent_settings(
            PROJECT.into(),
            Some(AgentSettings {
                max_search_pages: Some(pages),
                max_context_sources: Some(2 * pages),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    let (revision, mut chat) = store.load().await.unwrap();
    let answer = format!("{CLAIM}\n\nprivate-unrelated-result\n\n来源\n\n[1] Validation of the method · 题录\n来源链接：{ARTICLE}");
    let tool = serde_json::from_value(json!({
        "label":"arXiv", "status":"succeeded",
        "source_providers":[{"id":1,"providers":["arxiv"]}],
        "source_evidence":{"project":PROJECT,
            "sources":[{"id":1,"title":"Validation of the method","level":"bibliography","truncated":false}],
            "claims":[{"text":CLAIM,"conditions":"independent dataset","evidence":[],"missing_source_ids":[1]}]
        }
    })).unwrap();
    chat.record_pubmed_result(
        Some((
            ORIGINAL,
            json!(["automatic-research", PROJECT, {}, null]).to_string(),
        )),
        "private-unrelated-question",
        answer.clone(),
        vec![ARTICLE.into()],
        Some(tool),
    );
    store.save(revision, chat).await.unwrap();
    let key = ClaimKey {
        project: PROJECT.into(),
        session_id: 1,
        source_request_id: Some(ORIGINAL.into()),
        question: None,
        answer: None,
        claim_index: 0,
        claim_text: CLAIM.into(),
    };

    let model = thread::spawn(move || {
        let mut evidence =
            vec![json!({"id":1,"relation":"contradicts","quote":RESULT,"condition":null})];
        if pages == 2 {
            evidence.push(json!({"id":2,"relation":"incomparable","quote":INTERNAL,"condition":"internal training dataset"}));
        }
        for response in [
            json!({"neutral":"external accuracy", "counterevidence":"independent validation"}),
            json!({"evidence":evidence}),
        ] {
            let (_, packet) = mock_exchange(&provider, "200 OK", |_, _| {
                reply(&response.to_string(), "stop").to_string()
            });
            let packet = packet.to_string();
            assert!(packet.contains("independent dataset"));
            assert!(!packet.contains("private-unrelated") && !packet.contains(PROJECT));
        }
    });
    let api = thread::spawn(move || {
        for page in 0..pages {
            let (mut socket, _) = index.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let request = lines.next().unwrap().unwrap();
            assert!(request.starts_with("GET /atom?") && request.contains("max_results=2"));
            assert!(
                request.contains("sortBy=submittedDate")
                    && request.contains("202301010000")
                    && request.contains("202412312359")
            );
            assert!(!request.contains("private-"));
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let (id, title, passage, expected_term) = if page == 0 {
                (ARTICLE, "Validation of the method", RESULT, "external")
            } else {
                (
                    "https://arxiv.org/abs/2401.22345",
                    "Internal assessment",
                    INTERNAL,
                    "independent",
                )
            };
            assert!(request.contains(expected_term));
            let body = format!("<feed><entry><id>{id}</id><title>{title}</title><summary>{passage}</summary><published>2024-01-01T00:00:00Z</published></entry></feed>");
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/atom+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let record = ARXIV_FIXTURE_ENDPOINT
        .scope(
            endpoint,
            claim_checks::run(&store, key.clone(), REQUEST.into()),
        )
        .await
        .unwrap();
    assert_eq!(record.status, "completed", "{:?}", record.error);
    let result = record.result.unwrap();
    assert_eq!(result.verdict, "contradicted", "{result:?}");
    assert_eq!(result.queries.len(), pages as usize);
    let gain = if pages == 2 {
        json!({"contradicts":[],"incomparable":[2]})
    } else {
        Value::Null
    };
    assert_eq!(json!(result)["counterevidence_gain"], gain);
    assert_eq!(result.sources[0].quote.as_deref(), Some(RESULT));
    assert!(result.sources[0].previously_seen && result.sources[0].new_evidence);
    api.join().unwrap();
    model.join().unwrap();
    let reopened = ChatStore::new(dir.path().into());
    assert_eq!(
        claim_checks::run(&reopened, key.clone(), REQUEST.into())
            .await
            .unwrap()
            .request_id,
        REQUEST
    );
    let history = reopened.claim_check_history(key).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(json!(history[0].result)["counterevidence_gain"], gain);
    let (_, chat) = reopened.load().await.unwrap();
    assert_eq!(chat.history().last().unwrap().answer, answer);
}
