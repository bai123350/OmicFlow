use super::*;
use serde_json::{json, Value};

#[tokio::test]
async fn locked_receipts_count_only_when_their_input_matches_the_registered_digest() {
    let (_tmp, store) = setup().await;
    let mut p = plan();
    let manifest:BTreeMap<String,String>=serde_json::from_value(json!({
        "profile":"python-stdlib-v1","system":"Linux","threads":"1","timezone":"UTC",
        "python":"3.11","executable":"/usr/bin/python3","kernel":"6","machine":"x86_64","libc":"test",
        "executable_sha256":"f".repeat(64),"stdlib_sha256":"f".repeat(64),
        "runner_sha256":"f".repeat(64),"probe_sha256":"f".repeat(64),"comparison_sha256":"unavailable"
    })).unwrap();
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&manifest).unwrap())
    );
    p.recipe.environment_lock = Some(super::super::environment::Lock {
        manifest: manifest.clone(),
        sha256: hash.clone(),
        companions: Default::default(),
        inputs: [
            ("original".into(), "b".repeat(64)),
            ("heldout".into(), "c".repeat(64)),
        ]
        .into(),
    });
    catalog::save_recipe(&store, "A", p.recipe.clone())
        .await
        .unwrap();
    let entry = lock(&store, "A".into(), 1, p.clone()).await.unwrap();
    let r = records::reserve(
        &store,
        "A",
        1,
        &entry.run_id,
        &p.recipe.name,
        &p.input,
        &p.params,
        p.timeout_seconds,
        "helper",
        None,
        None,
        &p.recipe,
    )
    .await
    .unwrap();
    let timeline = [
        "claimed",
        "script_verified",
        "input_verified",
        "process_started",
        "process_exited",
        "collecting_outputs",
        "succeeded",
    ]
    .map(|stage| json!({"stage":stage,"at_ms":100}));
    let receipt = json!({"run_id":r.run_id,"run_dir":format!("/lab/.omicflow-runs/{}",r.run_id),
        "status":"succeeded","exit_code":0,"script_sha256":r.recipe.script_sha256,
        "input_sha256":"b".repeat(64),"timeline":timeline,"environment":{"manifest":manifest,"sha256":hash},
        "companions":{},"metrics":{"difference":0.,"n":20.},
        "artifacts":[{"name":"metrics.csv","sha256":"c".repeat(64)}],"stdout_tail":"","stderr_tail":""});
    records::update(
        &store,
        &r,
        transport::validated_receipt(&r, receipt).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        list(&store, "A".into(), 1, None).await.unwrap()[0].state,
        "within"
    );
    store.run(move|c|{
        c.execute("UPDATE desktop_experiment_runs SET spec=json_remove(spec,'$.expected_input_sha256')",[]).map_err(db)?;
        Ok(())
    }).await.unwrap();
    assert_eq!(
        list(&store, "A".into(), 1, None).await.unwrap()[0].state,
        "invalid"
    );
}

fn plan() -> Protocol {
    serde_json::from_value(json!({
        "title":"Temperature change", "controls":"same calendar year", "missing":"require_all",
        "kind":"initial", "baseline_id": null, "input":"original", "params":{}, "timeout_seconds":60,
        "metrics":[
            {"name":"difference","unit":"°C","target":0.0,"tolerance":0.2},
            {"name":"n","unit":"sites","target":20.0,"tolerance":0.0}
        ],
        "recipe":{
            "name":"temperature","script":"compare.py","script_sha256":"a".repeat(64),
            "root":"/lab","host":"node-a","parameters":{},"max_seconds":60,
            "inputs":{"original":"series.csv","heldout":"independent.csv"}
        }
    })).unwrap()
}

async fn setup() -> (tempfile::TempDir, ChatStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    catalog::save_recipe(&store, "A", plan().recipe)
        .await
        .unwrap();
    (dir, store)
}

async fn result(store: &ChatStore, item: &Entry, data: &str, metrics: Value) {
    let body = &item.body;
    let run = records::reserve(
        store,
        "A",
        1,
        &item.run_id,
        &body.recipe.name,
        &body.input,
        &body.params,
        body.timeout_seconds,
        "helper",
        None,
        None,
        &body.recipe,
    )
    .await
    .unwrap();
    let receipt = json!({"run_id":run.run_id,"status":"succeeded",
        "script_sha256":run.recipe.script_sha256,"input_sha256":data.repeat(64),
        "run_dir":format!("/lab/.omicflow-runs/{}",run.run_id),"metrics":metrics,
        "artifacts":[{"name":"metrics.csv","sha256":"c".repeat(64)}],
        "stdout_tail":"","stderr_tail":""});
    records::update(store, &run, receipt).await.unwrap();
}

#[tokio::test]
async fn preregistration_is_bound_before_dispatch_and_missing_is_not_zero() {
    let (dir, store) = setup().await;
    let item = lock(&store, "A".into(), 1, plan()).await.unwrap();
    assert_eq!(item.state, "reserved");
    assert!(records::list(&store, "A", 1).await.unwrap().is_empty());
    assert!(list(&store, "B".into(), 1, None).await.unwrap().is_empty());
    assert!(lock(&store, "A".into(), 2, plan()).await.is_err());
    result(&store, &item, "b", json!({"n":20})).await;
    let reopened = ChatStore::new(dir.path().into());
    let entries = list(&reopened, "A".into(), 1, None).await.unwrap();
    assert_eq!(entries[0].state, "incomplete");
    assert_eq!(entries[0].digest, item.digest);
    assert_eq!(entries[0].values[0], None);
    let mut invalid = plan();
    invalid.metrics[0].tolerance = -1.0;
    assert!(lock(&store, "A".into(), 1, invalid).await.is_err());
    let mut stale = plan();
    stale.recipe.script_sha256 = "f".repeat(64);
    assert!(lock(&store, "A".into(), 1, stale).await.is_err());
}

#[tokio::test]
async fn controls_metrics_and_input_identity_cannot_drift_between_trials() {
    let (_dir, store) = setup().await;
    let original = lock(&store, "A".into(), 1, plan()).await.unwrap();
    let repeat = || Protocol {
        kind: Kind::Repeat,
        baseline_id: Some(original.run_id.clone()),
        ..plan()
    };
    assert!(lock(&store, "A".into(), 1, repeat()).await.is_err());
    result(&store, &original, "b", json!({"difference":0.2,"n":20})).await;
    let initial = list(&store, "A".into(), 1, None).await.unwrap();
    assert_eq!(initial[0].state, "within");
    let mut changed = repeat();
    changed.metrics[0].target = 99.0;
    assert!(lock(&store, "A".into(), 1, changed).await.is_err());
    let rerun = lock(&store, "A".into(), 1, repeat()).await.unwrap();
    result(&store, &rerun, "f", json!({"difference":0.1,"n":20})).await;
    let independent = Protocol {
        kind: Kind::Independent,
        input: "heldout".into(),
        ..repeat()
    };
    let duplicate = lock(&store, "A".into(), 1, independent.clone())
        .await
        .unwrap();
    result(&store, &duplicate, "b", json!({"difference":0.1,"n":20})).await;
    let different = lock(&store, "A".into(), 1, independent).await.unwrap();
    result(&store, &different, "d", json!({"difference":0.3,"n":20})).await;
    let records = list(&store, "A".into(), 1, None).await.unwrap();
    assert_eq!(
        records.iter().map(|p| p.state).collect::<Vec<_>>(),
        ["outside", "input_mismatch", "input_mismatch", "within"]
    );
    store
        .run(|conn| {
            conn.execute(
                "UPDATE desktop_research_protocols SET body='{}' WHERE rowid=1",
                [],
            )
            .map_err(catalog::db)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(list(&store, "A".into(), 1, None).await.is_err());
}

#[test]
fn secondary_omissions_and_roundoff_are_explicit() {
    let mut p = plan();
    p.metrics[0].target = 0.1;
    p.metrics[0].tolerance = 0.2;
    assert_eq!(p.evaluate(&[Some(0.3), None]), "incomplete");
    p.missing = Missing::ReportSecondary;
    assert_eq!(p.evaluate(&[Some(0.3), None]), "partial");
    assert_eq!(p.evaluate(&[None, Some(20.0)]), "incomplete");
    assert_eq!(p.evaluate(&[Some(0.31), Some(20.0)]), "outside");
    p.metrics[0].target = 0.8;
    p.metrics[0].tolerance = 0.1;
    assert_eq!(p.evaluate(&[Some(0.7), Some(20.0)]), "within");
    assert_eq!(p.evaluate(&[Some(0.69999), Some(20.0)]), "outside");
}
