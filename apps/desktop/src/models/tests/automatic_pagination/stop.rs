use super::*;
use kagent_core::chat::trace::StepState;
use std::time::Duration;

// Signal only after the request reaches the fixture, and keep the connection
// open until the caller has obtained its stopped receipt.
fn hold_request(
    listener: &TcpListener,
    ready: tokio::sync::oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
) {
    let (_socket, _) = listener.accept().unwrap();
    ready.send(()).unwrap();
    release.recv_timeout(Duration::from_secs(8)).unwrap();
}

async fn stop_during(second_page: bool) {
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let model_url = format!("http://{}/v1/", first.local_addr().unwrap());
    let pubmed = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", pubmed.local_addr().unwrap());
    let (connected, ready) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let stalled = if second_page {
        pubmed.try_clone().unwrap()
    } else {
        first.try_clone().unwrap()
    };
    let provider = thread::spawn(move || {
        if second_page {
            mock_exchange(&first, "200 OK", |_, _| reply(NEXT, "stop").to_string());
        }
    });
    let connector = thread::spawn(move || {
        serve_pages(
            pubmed,
            vec![(0, 5, false)],
            None,
            if second_page { 15 } else { 5 },
        );
        hold_request(&stalled, connected, released);
    });
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    if !second_page {
        // The exhausted PubMed page should lead straight to the synthesis we hold open.
        crate::research::extensions::ExtensionPreferences::set(&store, "openalex", false)
            .await
            .unwrap();
    }
    let model = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: Provider::Custom,
                model: Some("scripted".into()),
                base_url: Some(model_url),
            },
        )
        .await
        .unwrap();
    let console = LocalConsole::default();
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &ProjectStore::new(root.path().into()),
        session_id: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: Some(&model),
        console: Scope {
            console: &console,
            project: None,
        },
    };
    let id = "00000000-0000-4000-8000-000000000046";
    let question = "帮我调研一下肝癌相关文献";
    let replay =
        || Recorder::new(console.clone(), None, |_| {}).run(respond(&agent, question, Some(id)));
    let other = store.start_review("another-paper-command").unwrap();
    assert!(!store.stop_research(id));
    let turn = FIXTURE_ENDPOINT.scope(endpoint, async {
        let work = replay();
        tokio::pin!(work);
        tokio::select! {
            response = &mut work => panic!("research completed before the held request: {:?}", response.is_ok()),
            result = tokio::time::timeout(Duration::from_secs(8), ready) => result.unwrap().unwrap(),
        }
        assert!(!store.stop_research("another-paper-command"));
        assert!(store.stop_research(id));
        tokio::time::timeout(Duration::from_secs(2), work).await.unwrap().unwrap()
    }).await;
    release.send(()).unwrap();
    provider.join().unwrap();
    connector.join().unwrap();
    drop(other);
    assert!(!store.stop_research(id));
    let run = turn.agent_run.unwrap();
    assert_eq!(run.stop_reason, StopReason::UserStopped);
    assert_eq!(
        (run.tool_calls, run.iterations),
        (if second_page { 2 } else { 1 }, 1)
    );
    assert_eq!(turn.source_urls.len(), 5);
    assert!(turn
        .research_tool
        .as_ref()
        .unwrap()
        .synthesis_sources
        .is_none());
    assert!(turn.answer.contains("已停止") && turn.answer.contains("[5] Article 105"));
    let steps = &turn.execution_trace.as_ref().unwrap().steps;
    let interrupted = steps
        .iter()
        .find(|step| step.state == StepState::Stopped)
        .unwrap();
    assert!(
        interrupted.label.starts_with(if second_page {
            "PubMed MCP"
        } else {
            "整理科研答复"
        }),
        "{steps:?}"
    );
    assert!(!steps
        .iter()
        .any(|step| matches!(step.state, StepState::Running | StepState::Failed)));
    let saved = ChatStore::new(root.path().into()).load().await.unwrap().1;
    assert_eq!(saved.history().last().unwrap().answer, turn.answer);
    assert_eq!(
        saved.history().last().unwrap().research_tool,
        turn.research_tool
    );
    assert_eq!(replay().await.unwrap().answer, turn.answer);
}

#[tokio::test]
async fn stops_a_pending_mcp_page_and_preserves_previous_sources() {
    stop_during(true).await;
}

#[tokio::test]
async fn stops_a_pending_synthesis_and_preserves_its_evidence() {
    stop_during(false).await;
}
