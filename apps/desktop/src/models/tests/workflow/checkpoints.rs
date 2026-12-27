use super::*;
use templates::checkpoint::{apply, Request};

async fn checkpoint(store: &ChatStore, project: &str, request: Request) -> Result<Value, String> {
    let current = store.clone();
    let p = project.to_owned();
    store
        .run(move |c| apply(&c, &current, &p, 1, request))
        .await
}

#[tokio::test]
async fn checkpoint_reuses_only_verified_steps_and_requires_fresh_review() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let witness = thread::spawn(move || {
        let mut calls = Vec::new();
        for _ in 0..6 {
            mock_exchange(&listener, "200 OK", |_, wire| {
                let body: Value =
                    serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
                let step = body["context"]["material"]["step_id"].as_str().unwrap();
                let failed = step == "c" && !calls.contains(&"c".to_owned());
                calls.push(step.to_owned());
                reply(
                    &if failed {
                        "{}".to_owned()
                    } else {
                        json!({"answer":step}).to_string()
                    },
                    "stop",
                )
                .to_string()
            });
        }
        calls
    });
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let projects = ProjectStore::new(root.path().into());
    let project = projects.test_project(root.path(), "workflow");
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
        max_iterations: Some(4),
        progress: None,
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        console: Scope {
            console: &LocalConsole::default(),
            project: Some(&project),
        },
    };
    let template = |text| {
        json!({"branch":{"id":"branch","title":"核对","steps":[
            {"id":"a","title":"界定","instructions":"界定研究范围"},
            {"id":"b","title":"整理","instructions":text,"depends_on":["a"]},
            {"id":"c","title":"复核","instructions":"核对证据","depends_on":["a"]},
            {"id":"d","title":"汇总","instructions":"汇总发现","depends_on":["b","c"]}
        ]}})
    };
    store
        .write_research_setting("workflow_templates", template("整理观察"))
        .await
        .unwrap();
    checkpoint(&store, &project, Request::Allow { review: true })
        .await
        .unwrap();
    let id = |n| format!("00000000-0000-4000-8000-0000000000{n:02}");
    let first = templates::execute(&agent, "branch", "材料", Some(&id(1)))
        .await
        .unwrap();
    assert_eq!(first.agent_run.unwrap().iterations, 3);
    let reopened = ChatStore::new(root.path().into());
    let agent = DesktopAgent {
        store: &reopened,
        ..agent
    };
    let list = || checkpoint(&reopened, &project, Request::List);
    let row = list().await.unwrap()["items"][0].clone();
    assert_eq!(row["steps"]["c"]["status"], "failed");
    assert_eq!(row["steps"]["b"]["answer"], "b");
    let resume = row["resume"].as_str().unwrap();
    assert!(templates::execute(&agent, resume, "其他材料", Some(&id(2)))
        .await
        .is_err());
    let second = templates::execute(&agent, resume, "材料", Some(&id(2)))
        .await
        .unwrap();
    let run = second.agent_run.unwrap();
    assert_eq!(run.iterations, 1);
    assert_eq!(run.stop_reason, StopReason::Checkpoint);
    assert!(templates::execute(&agent, resume, "材料", Some(&id(3)))
        .await
        .is_err());
    let approve = |digest: String| {
        checkpoint(
            &reopened,
            &project,
            Request::Approve {
                id: id(1),
                digest,
                step: "d".into(),
            },
        )
    };
    let hash = list().await.unwrap()["items"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let ready = approve(hash.clone()).await.unwrap();
    assert!(approve(hash).await.is_err());
    // A fresh approval cannot authorize a changed provider context. Both snapshots
    // are task-local, and a rejected attempt must leave the original version intact.
    let resume = ready["items"][0]["resume"].as_str().unwrap();
    reopened
        .write_research_setting(
            "global_user_habits",
            json!({
                "revision":1,"enabled":true,"entries":[{"id":"habit","text":"仅采用国际单位制"}]
            }),
        )
        .await
        .unwrap();
    let changed_habits = crate::user_habits::scope(
        &reopened,
        Box::pin(templates::execute(&agent, resume, "材料", Some(&id(3)))),
    )
    .await
    .unwrap_err();
    assert!(changed_habits.contains("全局习惯"));
    crate::project_context::scope(&reopened, Some(&project), Some(1), async { Ok(()) })
        .await
        .unwrap();
    reopened
        .run(|c| {
            c.execute(
                "UPDATE desktop_session_instructions SET text='核实实验条件' WHERE session_id=1",
                [],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
    let changed_context = crate::project_context::scope(
        &reopened,
        Some(&project),
        Some(1),
        Box::pin(templates::execute(&agent, resume, "材料", Some(&id(3)))),
    )
    .await
    .unwrap_err();
    assert!(changed_context.contains("项目指令"));
    assert_eq!(list().await.unwrap()["items"][0]["resume"], resume);
    reopened
        .write_research_setting("workflow_templates", template("改为整理独立观察"))
        .await
        .unwrap();
    let resume = ready["items"][0]["resume"].as_str().unwrap();
    let changed = templates::execute(&agent, resume, "材料", Some(&id(3)))
        .await
        .unwrap();
    let run = changed.agent_run.unwrap();
    assert_eq!(run.iterations, 1);
    assert_eq!(run.stop_reason, StopReason::Checkpoint);
    let ready = approve(
        list().await.unwrap()["items"][0]["digest"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
    .await
    .unwrap();
    let resume = ready["items"][0]["resume"].as_str().unwrap();
    let final_turn = templates::execute(&agent, resume, "材料", Some(&id(4)))
        .await
        .unwrap();
    assert_eq!(final_turn.agent_run.unwrap().iterations, 1);
    assert!(final_turn.answer.contains("4 / 4"));
    assert!(list().await.unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    let calls = witness.join().unwrap();
    assert_eq!(&calls[3..], ["c", "b", "d"]);
}
