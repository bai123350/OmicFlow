use super::*;
use crate::{
    agent::service::DesktopAgent,
    servers::local_console::{LocalConsole, Scope},
};
use kagent_core::{agent::respond, monitor::FleetMonitor};
use serde_json::Value;

fn pending_receipt(packet: &Value) -> Value {
    let id = packet["run_id"].as_str().unwrap();
    json!({
        "run_id": id,
        "run_dir": format!("/srv/stations/.omicflow-runs/{id}"),
        "status": "running",
        "metrics": {},
        "artifacts": [],
        "stdout_tail": "",
        "stderr_tail": ""
    })
}

#[tokio::test]
async fn dataset_control_uses_latest_dataset_after_a_metrics_experiment() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let projects = ProjectStore::new(dir.path().into());
    let project = projects.test_project(dir.path(), "baselines");
    let metrics = sample_recipe("/srv/stations", &"a".repeat(64));
    let dataset = Recipe {
        name: "extract".into(),
        dataset_output: Some("paired.tsv".into()),
        ..metrics.clone()
    };
    let mut bases = Vec::new();
    for (recipe, hash) in [(&dataset, "b"), (&metrics, "c")] {
        catalog::save_recipe(&store, &project, recipe.clone())
            .await
            .unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let run = records::reserve(
            &store,
            &project,
            1,
            &id,
            &recipe.name,
            "observations",
            &[("subset".into(), "all".into())].into(),
            20,
            "remote/kagent_experiment.py",
            None,
            None,
            recipe,
        )
        .await
        .unwrap();
        let (values, file) = match &recipe.dataset_output {
            Some(output) => (json!({}), output.as_str()),
            None => (json!({"count":3}), "metrics.csv"),
        };
        let receipt = json!({"run_id":id,"run_dir":format!("/srv/stations/.omicflow-runs/{id}"),
            "status":"succeeded","script_sha256":recipe.script_sha256,"input_sha256":hash.repeat(64),
            "metrics":values,"artifacts":[{"name":file,"sha256":"d".repeat(64)}],"stdout_tail":"","stderr_tail":""});
        records::update(
            &store,
            &run,
            transport::validated_receipt(&run, receipt).unwrap(),
        )
        .await
        .unwrap();
        bases.push(id);
    }

    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
    let agent = DesktopAgent {
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &FleetMonitor::new(),
        routes: &routes,
        model_selection: None,
        max_iterations: None,
        progress: None,
        console: Scope {
            console: &LocalConsole::default(),
            project: Some(&project),
        },
    };
    for (question, base, hash) in [
        ("用同一批数据再跑一次对照", &bases[1], "c"),
        ("数据集计算：用同一批数据再跑一次对照", &bases[0], "b"),
    ] {
        let id = uuid::Uuid::new_v4().to_string();
        transport::TEST_CALL
            .scope(
                |action, packet| {
                    assert_eq!(action, "start");
                    assert_eq!(packet["spec"]["params"]["subset"], "paired");
                    let hash = if packet["spec"].get("dataset_output").is_some() {
                        "b"
                    } else {
                        "c"
                    };
                    assert_eq!(packet["spec"]["expected_input_sha256"], hash.repeat(64));
                    Ok(pending_receipt(packet))
                },
                respond(&agent, question, Some(&id)),
            )
            .await
            .unwrap();
        let run = records::get(&store, &project, 1, &id).await.unwrap();
        assert_eq!(run.baseline_id.as_ref(), Some(base));
        assert_eq!(run.expected_input_sha256, Some(hash.repeat(64)));
    }
    // The newest dataset run is still active. Never substitute its older successful baseline.
    let id = uuid::Uuid::new_v4().to_string();
    let result = transport::TEST_CALL
        .scope(
            |action, packet| {
                assert_eq!(action, "status");
                assert_eq!(packet["spec"]["dataset_output"], "paired.tsv");
                Ok(pending_receipt(packet))
            },
            respond(&agent, "数据集计算：用同一批数据再跑一次对照", Some(&id)),
        )
        .await;
    assert!(result.unwrap_err().contains("尚无成功回执"));
    assert!(records::find(&store, &project, 1, &id)
        .await
        .unwrap()
        .is_none());
}
