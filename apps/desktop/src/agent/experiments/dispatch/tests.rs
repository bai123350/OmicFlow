use super::*;
use crate::agent::experiments::catalog;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn recipe() -> catalog::Recipe {
    catalog::Recipe {
        name: "count".into(),
        host: "node-a".into(),
        root: "/srv/results".into(),
        script: "count.py".into(),
        script_sha256: "a".repeat(64),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: BTreeMap::from([("input".into(), "observations.csv".into())]),
        parameters: BTreeMap::new(),
        max_seconds: 60,
    }
}

async fn reserve(store: &ChatStore, project: &str) -> Run {
    let recipe = recipe();
    catalog::save_recipe(store, project, recipe.clone())
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    records::reserve(
        store,
        project,
        1,
        &id,
        "count",
        "input",
        &BTreeMap::new(),
        10,
        "remote/kagent_experiment.py",
        None,
        None,
        &recipe,
    )
    .await
    .unwrap()
}

fn missing(action: &str, packet: &Value) -> Result<Value, String> {
    assert_eq!(
        action, "lookup",
        "reading an unconfirmed run must never launch it"
    );
    Ok(json!({"run_id": packet["run_id"], "missing":true}))
}

async fn due(store: &ChatStore) {
    store
        .run(|conn| {
            conn.execute("UPDATE desktop_experiment_dispatch SET due=0", [])
                .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn legacy_missing_receipts_never_queue_on_refresh_or_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let run = reserve(&store, "project").await;
    store
        .run(|conn| {
            conn.execute("DROP TABLE desktop_experiment_dispatch", [])
                .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    let reopened = ChatStore::new(dir.path().into());
    let read = records::get(&reopened, "project", 1, &run.run_id)
        .await
        .unwrap();
    let result = transport::TEST_CALL
        .scope(missing, observe(&reopened, read))
        .await
        .unwrap();
    assert_eq!(result, run);
    due(&reopened).await;
    assert!(claim(&reopened, None).await.unwrap().is_none());
}

#[tokio::test]
async fn recovery_leases_prevent_parallel_start_and_never_resubmit_ambiguous_handoffs() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let run = reserve(&store, "project").await;
    let other = ChatStore::new(dir.path().into());
    due(&store).await;
    let lease = claim(&other, None).await.unwrap().unwrap();
    assert!(!lease.attempted);
    assert!(claim(&store, None).await.unwrap().is_none());
    assert!(claim(&store, Some(run.clone())).await.unwrap().is_none());
    let result = transport::TEST_CALL
        .scope(
            |action, packet| {
                if action == "lookup" {
                    return missing(action, packet);
                }
                assert_eq!(action, "start");
                Err("acknowledgement lost".into())
            },
            execute(&other, lease),
        )
        .await
        .unwrap_err();
    assert!(result.contains("acknowledgement lost"));
    due(&store).await;
    let lease = claim(&store, None).await.unwrap().unwrap();
    assert!(lease.attempted);
    let pending = transport::TEST_CALL
        .scope(missing, execute(&store, lease))
        .await
        .unwrap();
    assert_eq!(pending, run);
    due(&store).await;
    let lease = claim(&other, None).await.unwrap().unwrap();
    let recovered = transport::TEST_CALL.scope(|action,p| {
        assert_eq!(action,"lookup");
        Ok(json!({"run_id":p["run_id"],"status":"failed","run_dir":format!("/srv/results/.omicflow-runs/{}",p["run_id"].as_str().unwrap()),
            "stdout_tail":"","stderr_tail":"","metrics":{},"artifacts":[]}))
    }, execute(&other,lease)).await.unwrap();
    assert_eq!(recovered.receipt.unwrap()["status"], "failed");
    due(&store).await;
    assert!(claim(&store, None).await.unwrap().is_none());
}

#[tokio::test]
async fn late_experiment_replies_keep_the_original_run_without_appending_to_the_new_session() {
    use crate::agent::{dispatcher::Dispatcher, service::DesktopAgent};
    use kagent_core::{agent::respond, monitor::FleetMonitor};
    use std::cell::Cell;

    tokio::task_local! { static OTHER: Cell<Option<ChatStore>>; }
    fn switch_during_ssh(action: &str, packet: &Value) -> Result<Value, String> {
        if action == "inspect" {
            return Ok(json!({"script_sha256":"a".repeat(64),"input_sha256":"b".repeat(64)}));
        }
        if action == "lookup" && packet["spec"]["params"].get("seed").is_some() {
            return missing(action, packet);
        }
        if let Some(other) = OTHER.with(Cell::take) {
            let sid = std::thread::spawn(move || {
                tauri::async_runtime::block_on(crate::storage::sessions::open_second_test_session(
                    &other,
                ))
            })
            .join()
            .unwrap();
            assert_eq!(sid, 2);
        }
        let id = packet["run_id"].as_str().unwrap();
        Ok(json!({
            "run_id":id, "status":"failed",
            "run_dir":format!("/srv/results/.omicflow-runs/{id}"),
            "stdout_tail":"", "stderr_tail":"", "metrics":{}, "artifacts":[]
        }))
    }

    for mode in ["lookup", "start", "repetitions"] {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().into());
        let projects = crate::projects::ProjectStore::new(tmp.path().into());
        let path = projects.test_project(tmp.path(), "project");
        let mut recipe = recipe();
        let (id, question, count) = if mode == "lookup" {
            let run = reserve(&store, &path).await;
            (run.run_id.clone(), format!("实验结果 {}", run.run_id), 1)
        } else {
            let mut spec = json!({"name":"count","input":"input","params":{},"timeout_seconds":10});
            let mut count = 1;
            if mode == "repetitions" {
                recipe
                    .parameters
                    .insert("seed".into(), vec!["1".into(), "2".into()]);
                spec["seeds"] = json!(["1", "2"]);
                spec["budget_seconds"] = json!(20);
                count = 2;
            }
            catalog::save_recipe(&store, &path, recipe).await.unwrap();
            (
                uuid::Uuid::new_v4().to_string(),
                format!("运行实验：{spec}"),
                count,
            )
        };
        let other = ChatStore::new(tmp.path().into());
        let routes = Dispatcher::default();
        routes
            .subscriptions
            .lock()
            .unwrap()
            .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
        let agent = DesktopAgent {
            max_iterations: None,
            progress: None,
            store: &store,
            session_id: Some(1),
            projects: &projects,
            fleet: &FleetMonitor::new(),
            routes: &routes,
            model_selection: None,
            console: crate::servers::local_console::Scope {
                console: &Default::default(),
                project: Some(&path),
            },
        };
        let _guard = store.session_gate.read().await;
        let work = respond(&agent, &question, Some(&id));
        let reply = OTHER
            .scope(
                Cell::new(Some(other.clone())),
                transport::TEST_CALL.scope(switch_during_ssh, work),
            )
            .await;
        let history = other.active_transcript(Some(2)).await.unwrap();
        assert!(history.history().is_empty(), "{mode}");
        assert!(reply.is_err(), "{mode}");
        let runs = records::list(&other, &path, 1).await.unwrap();
        assert_eq!(runs.len(), count, "{mode}");
        assert!(
            runs.iter()
                .all(|run| run.receipt.as_ref().unwrap()["status"] == "failed"),
            "{mode}"
        );
    }
}
