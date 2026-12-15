use super::*;
use std::sync::mpsc;
use tokio::sync::mpsc as channel;

struct Request {
    step: String,
    predecessors: Value,
    release: mpsc::Sender<()>,
}

async fn next_request(
    requests: &mut channel::UnboundedReceiver<Request>,
    message: &str,
) -> Request {
    tokio::time::timeout(Duration::from_secs(3), requests.recv())
        .await
        .expect(message)
        .expect("model server stopped")
}

#[tokio::test]
async fn available_slot_starts_the_next_step_while_the_next_stage_waits() {
    check_schedule(false).await;
}

#[tokio::test]
async fn stopping_with_two_steps_in_flight_keeps_the_completed_sibling() {
    check_schedule(true).await;
}

async fn check_schedule(cancel_after_refill: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let (incoming, mut requests) = channel::unbounded_channel();
    let mut servers = Vec::new();
    let expected_calls = if cancel_after_refill { 3 } else { 4 };
    for _ in 0..expected_calls {
        let listener = listener.try_clone().unwrap();
        let incoming = incoming.clone();
        servers.push(thread::spawn(move || {
            mock_exchange(&listener, "200 OK", |_, wire| {
                let body: Value =
                    serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
                let material = &body["context"]["material"];
                let step = material["step_id"].as_str().unwrap();
                let (release, wait) = mpsc::channel();
                incoming
                    .send(Request {
                        step: step.to_owned(),
                        predecessors: material["predecessor_outputs"].clone(),
                        release,
                    })
                    .unwrap();
                wait.recv_timeout(Duration::from_secs(8)).unwrap();
                reply(
                    &json!({"answer":format!("record-{step}")}).to_string(),
                    "stop",
                )
                .to_string()
            });
        }));
    }
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    store.write_research_setting("workflow_templates", json!({"parallel-review": {
        "id":"parallel-review", "title":"并行复核", "steps":[
            {"id":"a", "title":"分析甲", "instructions":"提取甲组观察"},
            {"id":"b", "title":"分析乙", "instructions":"提取乙组观察"},
            {"id":"c", "title":"分析丙", "instructions":"提取丙组观察"},
            {"id":"report", "title":"汇总", "instructions":"核对乙组观察", "depends_on":["b"]}
        ]
    }})).await.unwrap();
    let model = ModelPicker::default()
        .add(
            &store,
            ModelSelection {
                provider: Provider::Custom,
                model: Some("workflow-fixture".into()),
                base_url: Some(endpoint),
            },
        )
        .await
        .unwrap();
    let agent = DesktopAgent {
        store: &store,
        projects: &ProjectStore::new(root.path().into()),
        session_id: Some(1),
        model_selection: Some(&model),
        max_iterations: Some(4),
        progress: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        console: Scope {
            console: &LocalConsole::default(),
            project: None,
        },
    };
    let request_id = "00000000-0000-4000-8000-000000000050";
    let run = templates::execute(
        &agent,
        "parallel-review",
        "分别核对三组观察",
        Some(request_id),
    );
    let drive = async {
        let first = next_request(&mut requests, "first step did not start").await;
        let second = next_request(&mut requests, "second step did not start").await;
        let (a, b) = if first.step == "a" {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!((a.step.as_str(), b.step.as_str()), ("a", "b"));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), requests.recv())
                .await
                .is_err(),
            "more than two model requests are in flight"
        );
        b.release.send(()).unwrap();
        let c = next_request(
            &mut requests,
            "C did not use B's free slot while A was held",
        )
        .await;
        assert_eq!(c.step, "c");
        if cancel_after_refill {
            assert!(store.stop_research(request_id));
            a.release.send(()).unwrap();
            c.release.send(()).unwrap();
            // Let the sockets flush before the client observes the stop and drops both requests.
            for server in servers.drain(..) {
                server.join().unwrap();
            }
            return;
        }
        c.release.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), requests.recv())
                .await
                .is_err(),
            "the report crossed the stage barrier while A was held"
        );
        a.release.send(()).unwrap();
        let report = next_request(&mut requests, "report did not start after the stage").await;
        assert_eq!(report.step, "report");
        assert_eq!(
            report.predecessors,
            json!([{"step_id":"b", "answer":"record-b", "excerpted":false}])
        );
        report.release.send(()).unwrap();
    };
    let recorder = crate::servers::local_console::trace::Recorder::new(
        agent.console.console.clone(),
        None,
        |_| {},
    );
    let (turn, ()) = tokio::join!(recorder.run(run), drive);
    for server in servers {
        server.join().unwrap();
    }
    let turn = turn.unwrap();
    let trace = serde_json::to_value(&turn.execution_trace).unwrap();
    let steps = trace["steps"].as_array().unwrap();
    assert_eq!(steps.len(), expected_calls as usize);
    for step in steps {
        let id = step["dispatch"]["workflow"]["step_id"].as_str().unwrap();
        if cancel_after_refill && id != "b" {
            assert_eq!(step["state"], "stopped");
            assert!(step["dispatch"]["reply"].is_null());
        } else {
            assert_eq!(step["dispatch"]["reply"], format!("record-{id}"));
        }
    }
    let run = turn.agent_run.unwrap();
    assert_eq!(run.iterations, expected_calls);
    if cancel_after_refill {
        assert_eq!(run.stop_reason, StopReason::UserStopped);
        assert!(turn.answer.contains("完成 1 / 4 步"));
        assert!(turn.answer.contains("record-b"));
        assert!(turn.answer.contains("未执行步骤 · 汇总"));
        return;
    }
    assert_eq!(run.stop_reason, StopReason::Completed);
    let ids: Vec<_> = turn
        .answer
        .lines()
        .filter(|line| line.starts_with("### "))
        .collect();
    assert_eq!(
        ids,
        [
            "### 分析甲 (`a`)",
            "### 分析乙 (`b`)",
            "### 分析丙 (`c`)",
            "### 汇总 (`report`)"
        ]
    );
}
