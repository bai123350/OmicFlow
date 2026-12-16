use super::*;
use crate::agent::experiments::catalog;
use serde_json::{json, Value};
use std::collections::BTreeMap;

async fn reserve(store: &ChatStore) -> Run {
    let recipe = catalog::Recipe {
        name: "count".into(),
        host: "node-a".into(),
        root: "/srv/results".into(),
        script: "count.py".into(),
        script_sha256: "a".repeat(64),
        dataset_output: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: BTreeMap::from([("input".into(), "observations.csv".into())]),
        parameters: BTreeMap::new(),
        max_seconds: 60,
    };
    catalog::save_recipe(store, "project", recipe.clone())
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    records::reserve(
        store,
        "project",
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
    let run = reserve(&store).await;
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
    let run = reserve(&store).await;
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
