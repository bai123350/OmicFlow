use super::*;
use kagent_core::chat::trace::StepState;

const QUESTION: &str = "请调研两篇肝癌论文并总结主要发现。";
const TEMPORARY: &str = "500 Internal Server Error";
const SUCCESS: &str = "200 OK";
const ANSWER: &str = r#"{"answer":"核对第一篇摘要所得的发现见 [1]。"}"#;

fn provider(
    review: &Review,
    responses: Vec<(&'static str, Option<&'static str>)>,
) -> thread::JoinHandle<Vec<Value>> {
    let listener = review.provider.try_clone().unwrap();
    thread::spawn(move || {
        mock_exchange(&listener, SUCCESS, |_, _| reply(SELECT, "stop").to_string());
        responses
            .into_iter()
            .map(|(status, answer)| {
                let (_, packet) = mock_exchange(&listener, status, |_, _| {
                    if let Some(answer) = answer {
                        reply(answer, "stop").to_string()
                    } else {
                        json!({"error":{"message":"untrusted upstream error body"}}).to_string()
                    }
                });
                packet["messages"].clone()
            })
            .collect()
    })
}

#[tokio::test]
async fn synthesis_http_500_retries_once_against_the_same_observations() {
    let review = Review::configured().await;
    let model = provider(&review, vec![(TEMPORARY, None), (SUCCESS, Some(ANSWER))]);
    let pubmed = review.page(0, 2, 2);
    let turn = review.send(QUESTION, FIRST, None).await.unwrap();
    pubmed.join().unwrap();
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (3, 1, StopReason::Completed)
    );
    let requests = model.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    let input: Value = serde_json::from_str(requests[0][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(input["context"]["observations"][0]["level"], "摘要");
    assert_synthesis_sources(&turn, &[input["context"].clone()]);
    assert!(turn.answer.contains("核对第一篇摘要所得的发现见 [1]"));
    assert_eq!(turn.source_urls.len(), 2);
    let attempts: Vec<_> = turn
        .execution_trace
        .as_ref()
        .unwrap()
        .steps
        .iter()
        .filter(|step| step.label.starts_with("整理科研答复"))
        .map(|step| step.state)
        .collect();
    assert_eq!(attempts, [StepState::Failed, StepState::Succeeded]);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
}

#[tokio::test]
async fn unrecoverable_synthesis_preserves_evidence_and_obeys_attempt_and_budget_limits() {
    for (status, max_iterations, attempts) in [
        ("401 Unauthorized", 4, 1),
        ("400 Bad Request", 4, 1),
        ("429 Too Many Requests", 4, 1),
        ("501 Not Implemented", 4, 1),
        (SUCCESS, 4, 1), // A successful HTTP response without a chat completion.
        (TEMPORARY, 2, 1),
        (TEMPORARY, 5, 2),
    ] {
        let review = Review::configured().await;
        let store = ChatStore::new(review.directory.path().into());
        store
            .write_research_setting(
                "agent",
                AgentSettings {
                    max_iterations,
                    ..AgentSettings::default()
                },
            )
            .await
            .unwrap();
        let model = provider(&review, vec![(status, None); attempts]);
        let pubmed = review.page(0, 2, 2);
        let turn = review.send(QUESTION, FIRST, None).await.unwrap();
        pubmed.join().unwrap();
        let run = turn.agent_run.unwrap();
        assert_eq!(
            run.iterations,
            1 + attempts as u32,
            "{status}, budget {max_iterations}"
        );
        assert_eq!(
            (run.tool_calls, run.stop_reason),
            (1, StopReason::ModelError)
        );
        assert_eq!(model.join().unwrap().len(), attempts);
        let error = if status == SUCCESS {
            "模型响应格式无效"
        } else {
            status.split_whitespace().next().unwrap()
        };
        assert!(turn.answer.contains(error), "{status}: {}", turn.answer);
        assert!(!turn.answer.contains("untrusted upstream error body"));
        assert!(turn.answer.contains("原文节选 · Verified abstract."));
        assert!(turn.answer.contains("[2] Article 102"));
        assert_eq!(turn.source_urls.len(), 2);
        assert!(turn
            .research_tool
            .as_ref()
            .unwrap()
            .synthesis_sources
            .is_none());
        let replay = review.send(QUESTION, FIRST, None).await.unwrap();
        assert_eq!(replay.answer, turn.answer);
        assert_eq!(replay.source_urls, turn.source_urls);
        assert_no_calls(&review.connector);
        assert_no_calls(&review.provider);
    }
}

#[tokio::test]
async fn retrying_a_failed_report_after_reopen_uses_its_saved_papers() {
    const BAD_CITATION: &str = r#"{"answer":"这条结论引用了未取得的来源 [99]。"}"#;
    for (total, responses) in [
        (2, vec![("401 Unauthorized", None)]),
        (12, vec![(SUCCESS, Some(BAD_CITATION)); 2]),
    ] {
        let review = Review::configured().await;
        let model = provider(&review, responses);
        let pubmed = review.page(0, 2, total);
        let first = review.send(QUESTION, FIRST, None).await.unwrap();
        pubmed.join().unwrap();
        model.join().unwrap();
        assert_eq!(first.agent_run.unwrap().stop_reason, StopReason::ModelError);
        assert!(
            first.research_tool.as_ref().unwrap().can_continue,
            "failed report must remain resumable"
        );
        review
            .assert_receipt_intent(&first, Some("synthesize"))
            .await;

        let model = review.model(vec![ANSWER]);
        let resumed = review
            .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
            .await
            .unwrap();
        assert_eq!(resumed.agent_run.unwrap().tool_calls, 0);
        assert_eq!(resumed.source_urls, first.source_urls);
        assert_eq!(
            resumed.research_tool.as_ref().unwrap().can_continue,
            total > 2
        );
        assert!(resumed.answer.contains("核对第一篇摘要所得的发现"));
        assert_eq!(model.join().unwrap()[0]["context"]["source_count"], 2);
        assert_no_calls(&review.connector);
    }
}

#[tokio::test]
async fn stopping_after_a_failed_synthesis_keeps_sources_and_suppresses_the_retry() {
    resume_stopped_synthesis(false).await;
}

#[tokio::test]
async fn legacy_stopped_checkpoint_can_deliver_an_archived_summary() {
    resume_stopped_synthesis(true).await;
}

async fn resume_stopped_synthesis(legacy: bool) {
    use kagent_core::agent::research_loop::ResearchToolStatus;
    let review = Review::configured().await;
    let model = provider(&review, vec![(TEMPORARY, None)]);
    let pubmed = review.page(0, 2, 2);
    let store = ChatStore::new(review.directory.path().into());
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &ProjectStore::new(review.directory.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&review.selection),
        console: Scope {
            console: &console,
            project: None,
        },
    };
    let stopper = store.clone();
    let recorder = Recorder::new(console.clone(), None, move |trace| {
        if trace.steps.last().is_some_and(|step| {
            step.label.starts_with("整理科研答复") && step.state == StepState::Failed
        }) {
            stopper.stop_research(FIRST);
        }
    });
    let endpoint = format!("http://{}/mcp", review.connector.local_addr().unwrap());
    let turn = tokio::time::timeout(
        Duration::from_secs(6),
        FIXTURE_ENDPOINT.scope(
            endpoint,
            recorder.run(respond(&agent, QUESTION, Some(FIRST))),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let run = turn.agent_run.unwrap();
    assert_eq!(
        (run.iterations, run.tool_calls, run.stop_reason),
        (2, 1, StopReason::UserStopped)
    );
    assert!(turn.answer.contains("已停止") && turn.answer.contains("[2] Article 102"));
    assert_eq!(turn.source_urls.len(), 2);
    assert!(turn
        .research_tool
        .as_ref()
        .unwrap()
        .synthesis_sources
        .is_none());
    let replay = review.send(QUESTION, FIRST, None).await.unwrap();
    assert_eq!(replay.answer, turn.answer);
    assert_eq!(replay.source_urls, turn.source_urls);
    pubmed.join().unwrap();
    assert_eq!(model.join().unwrap().len(), 1);
    assert_no_calls(&review.connector);
    assert_no_calls(&review.provider);
    assert!(turn.research_tool.as_ref().unwrap().can_continue);
    review
        .assert_receipt_intent(&turn, Some("synthesize"))
        .await;
    let (revision, mut chat) = store.load().await.unwrap();
    let mut cursor = chat.literature_cursor(None).unwrap().clone();
    let status = &mut cursor["state"]["collected"]["research_tool"]["status"];
    assert_eq!(*status, "succeeded");
    if legacy {
        *status = json!("stopped");
        chat.remember_literature_cursor(None, FIRST, cursor);
        store.save(revision, chat).await.unwrap();
    }
    let recovery = review.model(vec![ANSWER]);
    let resumed = review
        .send_from("继续检索", NEXT_TURN, None, Some(FIRST))
        .await
        .unwrap();
    assert_eq!(resumed.agent_run.unwrap().tool_calls, 0);
    assert_eq!(resumed.source_urls, turn.source_urls);
    assert_eq!(recovery.join().unwrap()[0]["context"]["source_count"], 2);
    assert_no_calls(&review.connector);
    assert_eq!(
        resumed.agent_run.unwrap().stop_reason,
        StopReason::Completed
    );
    assert_eq!(
        resumed.research_tool.as_ref().unwrap().status,
        ResearchToolStatus::Succeeded
    );
    crate::projects::literature_summary::capture(&store, agent.projects, None, None, &resumed)
        .await
        .unwrap();
    let reopened = ChatStore::new(review.directory.path().into());
    let saved = reopened.active_transcript(None).await.unwrap();
    assert_eq!(
        saved.history()[0].research_tool.as_ref().unwrap().status,
        ResearchToolStatus::Stopped
    );
    assert_eq!(
        saved.history()[1].research_tool.as_ref().unwrap().status,
        ResearchToolStatus::Succeeded
    );
    let markdown: String = reopened
        .run(|conn| {
            conn.query_row(
                "SELECT markdown FROM literature_summaries WHERE receipt=?1",
                [format!("id:{NEXT_TURN}")],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    assert!(markdown.contains(r"核对第一篇摘要所得的发现见 \[1\]。"));
}
