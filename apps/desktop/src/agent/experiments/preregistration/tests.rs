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
        "script_sha256":run.recipe.script_sha256,"input_sha256":if data.len()==64 {data.to_owned()}else{data.repeat(64)},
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
async fn only_disclosure_or_selection_before_lock_marks_later_trials_exploratory() {
    let (dir, store) = setup().await;
    let initial = lock(&store, "A".into(), 1, plan()).await.unwrap();
    let metrics = json!({"difference":0.1,"n":20.0});
    result(&store, &initial, "a", metrics.clone()).await;
    let held = || Protocol {
        kind: Kind::Independent,
        input: "heldout".into(),
        baseline_id: Some(initial.run_id.clone()),
        ..plan()
    };
    let first = lock(&store, "A".into(), 1, held()).await.unwrap();
    result(&store, &first, "b", metrics.clone()).await;
    let blind = lock(&store, "A".into(), 1, held()).await.unwrap();
    // Loading a picker is not disclosure. The paged desk shows only the first held-out run.
    let _ = records::list(&store, "A", 1).await.unwrap();
    exposure::disclose_ids(&store, "A".into(), 1, vec![first.run_id.clone()])
        .await
        .unwrap();
    store
        .run(|c| {
            let n: i64 = c
                .query_row(
                    "SELECT count(*) FROM desktop_score_events WHERE kind='shown'",
                    [],
                    |r| r.get(0),
                )
                .map_err(db)?;
            assert_eq!(n, 1);
            Ok(())
        })
        .await
        .unwrap();
    result(&store, &blind, "b", metrics.clone()).await;
    let reopened = ChatStore::new(dir.path().into());
    let after = lock(&reopened, "A".into(), 1, held()).await.unwrap();
    result(&store, &after, "b", metrics.clone()).await;
    let rows = list(&store, "A".into(), 1, None).await.unwrap();
    for (i, e) in rows.iter().enumerate() {
        assert_eq!(
            e.exposure.as_ref().unwrap()["classification"],
            if i == 0 { "exploratory" } else { "prospective" }
        );
    }
    store
        .run(move |c| {
            let counts = audit(&c, "A", 1)?;
            assert_eq!(counts["counts"]["exploratory"]["within"], 1);
            assert_eq!(counts["counts"]["independent"]["within"], 2);
            c.execute("DELETE FROM desktop_score_events WHERE kind='shown'", [])
                .map_err(db)?;
            exposure::event(&c, "A", 1, &first.run_id, "selected")
        })
        .await
        .unwrap();
    let tuned = lock(&store, "A".into(), 1, held()).await.unwrap();
    result(&store, &tuned, "b", metrics).await;
    assert_eq!(
        list(&store, "A".into(), 1, None).await.unwrap()[0]
            .exposure
            .as_ref()
            .unwrap()["classification"],
        "exploratory"
    );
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

#[tokio::test]
async fn sample_overlap_rechecks_receipts_without_revealing_subjects() {
    use samples::Request;
    let (_dir, store) = setup().await;
    let hash = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));
    let roster = |text: &str, ns: &str, purpose: &str| {
        serde_json::from_value::<samples::Declaration>(json!({"content":text,"labels":{
            "source":"primary","column":"subject_id","version":"v1","namespace":ns,"purpose":purpose
        }}))
        .unwrap()
    };
    let baseline = "\u{feff}subject_id,y\r\npersonA,1\r\npersonB,2\r\npersonC,3\r\n";
    let first = lock(&store, "A".into(), 1, plan()).await.unwrap();
    result(
        &store,
        &first,
        &hash(baseline),
        json!({"difference":0.0,"n":20}),
    )
    .await;
    let initial = samples::run(
        &store,
        "A".into(),
        1,
        Request::Record {
            run_id: first.run_id.clone(),
            declaration: roster(baseline, "study", "train"),
        },
    )
    .await
    .unwrap();
    assert!(!serde_json::to_string(&initial).unwrap().contains("person"));
    let preview = |text: &str, ns: &str| Request::Preview {
        baseline_id: first.run_id.clone(),
        input: "heldout".into(),
        declaration: roster(text, ns, "validation"),
    };
    let fresh = "subject_id,y\npersonD,4\npersonE,5\npersonF,6\n";
    for (text, ns, count) in [
        (
            "subject_id,y\npersonC,3\npersonA,1\npersonB,2\n",
            "study",
            Some(3),
        ),
        (
            "subject_id,y\npersonA,1\npersonA,1\npersonD,4\npersonE,5\n",
            "study",
            Some(1),
        ),
        (fresh, "study", Some(0)),
        (fresh, "other", None),
        (fresh, "", None),
        ("subject_id,y\n,1\npersonD,4\n", "study", None),
        ("id,y\npersonA,1\n", "study", None),
    ] {
        let report = json!(samples::run(&store, "A".into(), 1, preview(text, ns))
            .await
            .unwrap());
        assert_eq!(report["comparisons"][0]["overlap"], json!(count));
        assert_eq!(
            report["comparisons"][0]["dataset"]["manifest"]["labels"]["purpose"],
            "train"
        );
        assert_eq!(report["disjoint"], usize::from(count == Some(0)));
        assert_eq!(report["unknown"], usize::from(count.is_none()));
        assert!(!report.to_string().contains("person"));
    }
    assert!(samples::run(&store, "B".into(), 1, preview(fresh, "study"))
        .await
        .is_err());
    assert!(samples::run(&store, "A".into(), 2, preview(fresh, "study"))
        .await
        .is_err());
    assert!(samples::run(
        &store,
        "A".into(),
        1,
        Request::Record {
            run_id: first.run_id.clone(),
            declaration: roster(fresh, "study", "train")
        }
    )
    .await
    .is_err());

    let validation = Protocol {
        kind: Kind::Independent,
        baseline_id: Some(first.run_id.clone()),
        input: "heldout".into(),
        ..plan()
    };
    let candidate = lock_with_samples(
        &store,
        "A".into(),
        1,
        validation,
        Some(roster(fresh, "study", "validation")),
    )
    .await
    .unwrap();
    let run_id = candidate.run_id.clone();
    let lookup = || Request::Read {
        run_id: run_id.clone(),
    };
    assert!(samples::run(&store, "A".into(), 1, lookup()).await.is_err());
    result(
        &store,
        &candidate,
        &hash(fresh),
        json!({"difference":0.0,"n":20}),
    )
    .await;
    let checked = json!(samples::run(&store, "A".into(), 1, lookup()).await.unwrap());
    assert_eq!(checked["disjoint"], 1);
    assert_eq!(checked["comparisons"][0]["baseline"], true);
    store.run(move|c|{
        let stored:i64=c.query_row("SELECT count(*) FROM desktop_experiment_samples
            WHERE manifest LIKE '%person%' OR instr(keys,'person')>0",[],|r|r.get(0)).map_err(db)?;
        assert_eq!(stored,0);
        c.execute("UPDATE desktop_experiment_runs SET receipt=json_set(receipt,'$.input_sha256',?1) WHERE run_id=?2",
            params!["d".repeat(64),first.run_id]).map_err(db)?;
        Ok(())
    }).await.unwrap();
    let changed = json!(samples::run(&store, "A".into(), 1, lookup()).await.unwrap());
    assert_eq!(changed["unknown"], 1);
    assert_eq!(changed["disjoint"], 0);
    store
        .run(move |mut c| {
            let tx = c.transaction().map_err(db)?;
            records::clear_finished(&tx)?;
            let remaining: i64 = tx
                .query_row("SELECT count(*) FROM desktop_experiment_samples", [], |r| {
                    r.get(0)
                })
                .map_err(db)?;
            assert_eq!(remaining, 0);
            Ok(())
        })
        .await
        .unwrap();
}
