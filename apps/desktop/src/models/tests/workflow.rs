use super::*;
use crate::{
    agent::{dispatcher::Dispatcher, service::DesktopAgent, templates},
    models::picker::ModelPicker,
    projects::ProjectStore,
    servers::local_console::{LocalConsole, Scope},
    storage::chat::ChatStore,
};
use kagent_core::{agent::research_loop::StopReason, monitor::FleetMonitor};

mod checkpoints;
mod scheduling;

#[tokio::test]
async fn workflow_uses_only_declared_inputs_and_replays_its_partial_receipt() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let witness = thread::spawn(move || {
        for _ in 0..15 {
            mock_exchange(&listener, "200 OK", |_, wire| {
                let body: Value =
                    serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
                let task = body["question"].as_str().unwrap();
                let material = &body["context"]["material"];
                assert!(!material["workflow"]["goal"].as_str().unwrap().is_empty());
                assert!(!material["workflow"]["title"].as_str().unwrap().is_empty());
                let predecessors = material["predecessor_outputs"].as_array().unwrap();
                let answer = if material["user_material"] == "按所给材料编排证据" {
                    let step = material["step_id"].as_str().unwrap();
                    let expected: &[&str] = match step {
                        "scope" | "source-index" => &[],
                        "supporting-evidence" | "contrary-evidence" => &["scope", "source-index"],
                        "evidence-matrix" => &["supporting-evidence", "contrary-evidence"],
                        "synthesis" => &["scope", "evidence-matrix"],
                        _ => panic!("unexpected synthesis step: {step}"),
                    };
                    assert_eq!(predecessors.len(), expected.len());
                    for (input, dependency) in predecessors.iter().zip(expected) {
                        assert_eq!(input["step_id"].as_str(), Some(*dependency));
                        assert_eq!(input["answer"], format!("fixture:{dependency}"));
                        assert_eq!(input["excerpted"], false);
                    }
                    assert_eq!(
                        body["context"]["instructions"]
                            .as_str()
                            .unwrap()
                            .contains("专家分工"),
                        matches!(step, "contrary-evidence" | "synthesis")
                    );
                    json!({"answer":format!("fixture:{step}")}).to_string()
                } else if material["user_material"] == "验证独立分支" {
                    match task {
                        "失败分支" => "{\"wrong\":true}".to_owned(),
                        "独立分支" => json!({"answer":"已收集的观察"}).to_string(),
                        "独立分支复核" => {
                            assert_eq!(predecessors.len(), 1);
                            assert_eq!(predecessors[0]["answer"], "已收集的观察");
                            json!({"answer":"独立分支结果"}).to_string()
                        }
                        _ => panic!("unexpected workflow step: {task}"),
                    }
                } else if material["user_material"] == "验证后继停止" {
                    assert_eq!(task, "梳理方法");
                    "{\"wrong\":true}".to_owned()
                } else if task == "核对证据" {
                    assert_eq!(material["user_material"], "验证所给材料");
                    assert_eq!(predecessors.len(), 2);
                    assert_eq!(predecessors[0]["answer"], "提取结论");
                    assert_eq!(predecessors[1]["answer"], "整理依据");
                    "{\"wrong\":true}".to_owned()
                } else if task == "复核清单" {
                    assert_eq!(predecessors.len(), 1);
                    assert_eq!(predecessors[0]["answer"], "梳理方法");
                    json!({"answer":"最终检查结果"}).to_string()
                } else {
                    assert!(predecessors.is_empty());
                    if task == "梳理方法" {
                        assert!(body["context"]["instructions"]
                            .as_str()
                            .unwrap()
                            .contains("专家分工"));
                    }
                    json!({"answer":task}).to_string()
                };
                reply(&answer, "stop").to_string()
            });
        }
    });
    let data = tempfile::tempdir().unwrap();
    let store = ChatStore::new(data.path().into());
    let projects = ProjectStore::new(data.path().into());
    let project = projects.test_project(data.path(), "workflow");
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
        projects: &projects,
        session_id: Some(1),
        model_selection: Some(&model),
        max_iterations: Some(2),
        progress: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        console: Scope {
            console: &LocalConsole::default(),
            project: Some(&project),
        },
    };
    let id = Some("00000000-0000-4000-8000-000000000045");
    assert!(
        templates::execute(&agent, "evidence-review", "验证所给材料", id)
            .await
            .unwrap_err()
            .contains("需要 3 轮")
    );
    let agent = DesktopAgent {
        max_iterations: Some(3),
        ..agent
    };
    let recorder = crate::servers::local_console::trace::Recorder::new(
        agent.console.console.clone(),
        Some(project.clone()),
        |_| {},
    );
    let turn = recorder
        .run(templates::execute(
            &agent,
            "evidence-review",
            "验证所给材料",
            id,
        ))
        .await
        .unwrap();
    assert!(
        turn.answer.contains("证据审读")
            && turn.answer.contains("2 / 3")
            && turn.answer.contains("核对证据")
    );
    let run = turn.agent_run.unwrap();
    assert_eq!(run.stop_reason, StopReason::ModelError);
    assert_eq!(run.iterations, 3);
    let reopened = ChatStore::new(data.path().into());
    let saved = reopened.load().await.unwrap().1;
    let trace = serde_json::to_value(&saved.history()[0].execution_trace).unwrap();
    assert_eq!(trace, serde_json::to_value(&turn.execution_trace).unwrap());
    let steps = trace["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    let review = &steps[2];
    assert_eq!(review["dispatch"]["project"], project);
    let workflow = &review["dispatch"]["workflow"];
    assert_eq!(workflow["step_id"], "review");
    assert_eq!(workflow["title"], "核对证据");
    assert_eq!(
        workflow["predecessor_outputs"],
        json!([
            {"step_id":"claims","answer":"提取结论","excerpted":false},
            {"step_id":"evidence","answer":"整理依据","excerpted":false}
        ])
    );
    assert_eq!(review["state"], "failed");
    assert!(review["output"].as_str().unwrap().contains("模型"));
    assert!(review["dispatch"]["reply"].is_null());
    for step in &steps[..2] {
        assert_eq!(
            step["dispatch"]["reply"],
            step["dispatch"]["workflow"]["title"]
        );
        assert!(step["finished_ms"].as_u64().unwrap() <= review["started_ms"].as_u64().unwrap());
    }
    let agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    assert_eq!(
        templates::execute(&agent, "evidence-review", "验证所给材料", id)
            .await
            .unwrap()
            .answer,
        turn.answer
    );
    assert!(
        templates::execute(&agent, "methods-review", "验证所给材料", id)
            .await
            .is_err()
    );
    assert!(
        templates::execute(&agent, "evidence-review", "其他材料", id)
            .await
            .is_err()
    );
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 1);
    let complete = crate::servers::local_console::trace::Recorder::new(
        agent.console.console.clone(),
        Some(project.clone()),
        |_| {},
    )
    .run(templates::execute(
        &agent,
        "methods-review",
        "验证所给材料",
        Some("00000000-0000-4000-8000-000000000046"),
    ))
    .await
    .unwrap();
    let trace = serde_json::to_value(&complete.execution_trace).unwrap();
    let call = &trace["steps"][0]["dispatch"];
    assert_eq!(call["specialist"]["name"], "研究方法审读");
    assert!(call["instructions"].as_str().unwrap().contains("专家分工"));
    assert_eq!(trace["steps"][1]["dispatch"]["reply"], "最终检查结果");
    assert!(complete.answer.contains("2 / 2") && complete.answer.contains("最终检查结果"));
    assert_eq!(
        complete.agent_run.unwrap().stop_reason,
        StopReason::Completed
    );
    assert!(complete.answer.contains("前置步骤 · method"));
    let stopped = templates::execute(
        &agent,
        "methods-review",
        "验证后继停止",
        Some("00000000-0000-4000-8000-000000000047"),
    )
    .await
    .unwrap();
    assert!(
        stopped.answer.contains("未执行步骤 · 复核清单") && stopped.answer.contains("执行失败")
    );

    reopened
        .write_research_setting(
            "workflow_templates",
            json!({"branch-review": {
                "id":"branch-review", "title":"分支复核", "description":"分别复核结论与观察",
                "steps":[
                    {"id":"error", "title":"失败分支", "instructions":"提取结论"},
                    {"id":"independent", "title":"独立分支", "instructions":"整理观察"},
                    {"id":"blocked", "title":"受阻的复核", "instructions":"复核结论", "depends_on":["error"]},
                    {"id":"finish", "title":"独立分支复核", "instructions":"复核观察", "depends_on":["independent"]}
                ]
            }}),
        )
        .await
        .unwrap();
    let agent = DesktopAgent {
        max_iterations: Some(4),
        ..agent
    };
    let partial = templates::execute(
        &agent,
        "branch-review",
        "验证独立分支",
        Some("00000000-0000-4000-8000-000000000048"),
    )
    .await
    .unwrap();
    assert!(
        partial.answer.contains("独立分支结果"),
        "the independent branch lost its follow-up result: {}",
        partial.answer
    );
    assert!(partial.answer.contains("未执行步骤 · 受阻的复核"));
    let run = partial.agent_run.unwrap();
    assert_eq!(run.stop_reason, StopReason::ModelError);
    assert_eq!(run.iterations, 3);
    let agent = DesktopAgent {
        max_iterations: Some(6),
        ..agent
    };
    let synthesis = templates::execute(
        &agent,
        "literature-evidence-synthesis",
        "按所给材料编排证据",
        Some("00000000-0000-4000-8000-000000000049"),
    )
    .await
    .unwrap();
    assert!(synthesis.answer.contains("完成 6 / 6 步"));
    assert!(synthesis.answer.contains("fixture:synthesis"));
    let run = synthesis.agent_run.unwrap();
    assert_eq!(run.stop_reason, StopReason::Completed);
    assert_eq!(run.iterations, 6);
    reopened.run(|conn| {
        let receipts:String = conn.query_row(
            "SELECT group_concat(receipt,',') FROM (SELECT receipt FROM workflow_skill_proposals ORDER BY id)",
            [], |r| r.get(0)).unwrap();
        assert_eq!(receipts, "00000000-0000-4000-8000-000000000046,00000000-0000-4000-8000-000000000049");
        Ok(())
    }).await.unwrap();
    witness.join().unwrap();
}
