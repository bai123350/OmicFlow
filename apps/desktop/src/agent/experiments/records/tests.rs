use super::*;
use serde_json::json;

const PROJECT: &str = "C:\\fixture\\project-a";
const HELPER: &str = "remote/kagent_tmux.py";
const ID: &str = "414ffcb6-e51b-450f-b098-9ca0b1086bd2";
const NEXT: &str = "2d6cbc6d-71fa-4ba0-b0c8-916c4f4f8e98";

fn recipe() -> Recipe {
    Recipe {
        name: "评分实验".into(),
        host: "node-a".into(),
        root: "/lab/project A".into(),
        script: "code/evaluate.R".into(),
        script_sha256: "ab".repeat(32),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: [("pilot".into(), "data/pilot.csv".into())].into(),
        parameters: [("seed".into(), vec!["7".into(), "42".into()])].into(),
        max_seconds: 180,
    }
}

fn params() -> BTreeMap<String, String> {
    [("seed".into(), "42".into())].into()
}

#[test]
fn only_registered_linux_paths_and_complete_enumerated_selections_are_accepted() {
    let mut form = recipe();
    form.validate().unwrap();
    for (root, script) in [
        ("/", "score.py"),
        ("relative", "score.py"),
        ("/lab/../tmp", "score.py"),
        ("/lab//nested", "score.py"),
        ("/lab", "/outside.py"),
        ("/lab", "../other.py"),
        ("/lab", "x/./file.py"),
        ("/lab", "a\\file.py"),
        ("/lab", "nested//file.py"),
        ("/lab", ".omicflow-runs/old/script.py"),
        ("/lab", "score.sh"),
    ] {
        assert!(
            catalog::validate_script(root, script).is_err(),
            "{root} {script}"
        );
    }
    for path in [
        "../../input.csv",
        "/etc/input.csv",
        ".omicflow-runs/x/in.csv",
        "a\nb.csv",
    ] {
        form.inputs.insert("pilot".into(), path.into());
        assert!(form.validate().is_err(), "{path}");
    }
    let mut form = recipe();
    form.host = "-F".into();
    assert!(form.validate().is_err());
    form = recipe();
    form.script_sha256 = "af".repeat(4);
    assert!(form.validate().is_err());
    form = recipe();
    form.parameters.get_mut("seed").unwrap().push("7".into());
    assert!(form.validate().is_err());
    let form = recipe();
    for (input, values, seconds) in [
        ("data/pilot.csv", params(), 15),
        ("pilot", BTreeMap::new(), 15),
        ("pilot", [("seed".into(), "99".into())].into(), 15),
        ("pilot", [("x".into(), "7".into())].into(), 15),
        ("pilot", params(), 0),
        ("pilot", params(), 181),
    ] {
        assert!(form.check_selection(input, &values, seconds).is_err());
    }
}

async fn initial(store: &ChatStore, recipe: &Recipe, id: &str) -> Run {
    reserve(
        store,
        PROJECT,
        1,
        id,
        &recipe.name,
        "pilot",
        &params(),
        60,
        HELPER,
        Some("按登记实验运行"),
        None,
        recipe,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn registered_script_reader_requires_the_displayed_recipe_in_the_current_scope() {
    use super::super::registered_target;

    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let form = recipe();
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let target = registered_target(&store, PROJECT, 1, &form).await.unwrap();
    assert_eq!(target.host, "node-a");
    assert_eq!(target.path, "/lab/project A/code/evaluate.R");
    assert_eq!(target.sha256, form.script_sha256);
    assert!(registered_target(&store, "other", 1, &form).await.is_err());
    assert!(registered_target(&store, PROJECT, 2, &form).await.is_err());
    let mut edited = form.clone();
    edited.root = "/other".into();
    assert!(registered_target(&store, PROJECT, 1, &edited)
        .await
        .is_err());
    catalog::save_recipe(&store, PROJECT, edited).await.unwrap();
    assert!(registered_target(&store, PROJECT, 1, &form).await.is_err());
}

#[tokio::test]
async fn script_snapshot_uses_only_the_scoped_run_copy_even_after_registration_changes() {
    use super::super::snapshot_target;

    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let form = recipe();
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let pinned = initial(&store, &form, ID).await;
    assert!(snapshot_target(&store, PROJECT, 1, ID).await.is_err());
    let mut receipt = json!({
        "run_id":ID,"run_dir":format!("/lab/project A/.omicflow-runs/{ID}"),
        "status":"running","script_sha256":"aa".repeat(32),
        "metrics":{},"artifacts":[],"stdout_tail":"","stderr_tail":""
    });
    let wrong = update(&store, &pinned, receipt.clone()).await.unwrap();
    assert!(snapshot_target(&store, PROJECT, 1, ID).await.is_err());
    receipt["script_sha256"] = json!(form.script_sha256);
    receipt["status"] = json!("failed");
    update(&store, &wrong, receipt).await.unwrap();

    let mut replacement = form.clone();
    replacement.host = "node-b".into();
    replacement.root = "/new".into();
    replacement.script = "new.PY".into();
    replacement.script_sha256 = "cd".repeat(32);
    catalog::save_recipe(&store, PROJECT, replacement.clone())
        .await
        .unwrap();
    let target = snapshot_target(&store, PROJECT, 1, ID).await.unwrap();
    assert_eq!(target.host, "node-a");
    assert_eq!(
        target.path,
        format!("/lab/project A/.omicflow-runs/{ID}/.inputs/program.R")
    );
    assert_eq!(target.sha256, form.script_sha256);
    assert!(snapshot_target(&store, "other", 1, ID).await.is_err());
    assert!(snapshot_target(&store, PROJECT, 2, ID).await.is_err());
    assert!(snapshot_target(&store, PROJECT, 1, "../other")
        .await
        .is_err());

    let python = initial(&store, &replacement, NEXT).await;
    let mut receipt = json!({
        "run_id":NEXT,"run_dir":"/unrelated",
        "status":"running","script_sha256":replacement.script_sha256,
        "metrics":{},"artifacts":[],"stdout_tail":"","stderr_tail":""
    });
    let wrong = update(&store, &python, receipt.clone()).await.unwrap();
    assert!(snapshot_target(&store, PROJECT, 1, NEXT).await.is_err());
    receipt["run_dir"] = json!(format!("/new/.omicflow-runs/{NEXT}"));
    update(&store, &wrong, receipt).await.unwrap();
    let target = snapshot_target(&store, PROJECT, 1, NEXT).await.unwrap();
    assert_eq!(
        target.path,
        format!("/new/.omicflow-runs/{NEXT}/.inputs/program.py")
    );
    store.clear().await.unwrap();
    assert!(snapshot_target(&store, PROJECT, 1, ID).await.is_err());
}

#[tokio::test]
async fn recipe_edits_are_atomic_with_reservation_and_retries_pin_the_original_run() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let old = recipe();
    catalog::save_recipe(&store, PROJECT, old.clone())
        .await
        .unwrap();
    let remote = initial(&store, &old, ID).await;
    let mut changed = old.clone();
    changed.host = "node-b".into();
    changed.root = "/other".into();
    changed.script_sha256 = "12".repeat(32);
    changed.dataset_output = Some("tables/out.tsv".into());
    changed.max_seconds = 15;
    catalog::save_recipe(&store, PROJECT, changed.clone())
        .await
        .unwrap();
    assert_eq!(
        catalog::recipes(&store, PROJECT).await.unwrap(),
        [changed.clone()]
    );
    assert!(catalog::recipes(&store, "other").await.unwrap().is_empty());
    assert!(reserve(
        &store,
        PROJECT,
        1,
        NEXT,
        &old.name,
        "pilot",
        &params(),
        10,
        HELPER,
        None,
        None,
        &old
    )
    .await
    .is_err());
    let retry = reserve(
        &store,
        PROJECT,
        1,
        ID,
        &old.name,
        "pilot",
        &params(),
        60,
        "changed-helper",
        Some("按登记实验运行"),
        None,
        &changed,
    )
    .await
    .unwrap();
    assert_eq!(retry, remote);
    assert!(reserve(
        &store,
        PROJECT,
        1,
        ID,
        &old.name,
        "pilot",
        &params(),
        60,
        HELPER,
        None,
        None,
        &changed
    )
    .await
    .is_err());
    assert!(reserve(
        &store,
        PROJECT,
        1,
        ID,
        &old.name,
        "pilot",
        &params(),
        61,
        HELPER,
        Some("按登记实验运行"),
        None,
        &changed
    )
    .await
    .is_err());
    assert!(find(&store, "other", 1, ID).await.is_err());
    assert!(find(&store, PROJECT, 2, ID).await.is_err());
    assert!(find(&store, PROJECT, 1, NEXT).await.unwrap().is_none());
    let second = reserve(
        &store,
        PROJECT,
        1,
        NEXT,
        &changed.name,
        "pilot",
        &params(),
        15,
        HELPER,
        None,
        None,
        &changed,
    )
    .await
    .unwrap();
    assert_eq!(second.recipe, changed);
    let reopened = ChatStore::new(dir.path().into());
    assert_eq!(list(&reopened, PROJECT, 1).await.unwrap(), [second, remote]);
}

#[tokio::test]
async fn concurrent_reservations_share_one_run_and_late_receipts_keep_the_terminal_result() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let form = recipe();
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let (left, right) = tokio::join!(initial(&store, &form, ID), initial(&store, &form, ID));
    assert_eq!(left, right);
    assert_eq!(list(&store, PROJECT, 1).await.unwrap().len(), 1);
    let running = update(
        &store,
        &left,
        json!({"run_id":ID,"status":"running","stdout_tail":"first"}),
    )
    .await
    .unwrap();
    let stale = update(
        &store,
        &right,
        json!({"run_id":ID,"status":"running","stdout_tail":"stale"}),
    )
    .await
    .unwrap();
    assert_eq!(running, stale);
    store
        .run(|mut conn| {
            let tx = conn.transaction().map_err(db)?;
            tx.execute(
                "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=1",
                [],
            )
            .map_err(db)?;
            tx.execute(
                "INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'',NULL)",
                [],
            )
            .map_err(db)?;
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
    assert!(reserve(
        &store,
        PROJECT,
        1,
        NEXT,
        &form.name,
        "pilot",
        &params(),
        5,
        HELPER,
        None,
        None,
        &form
    )
    .await
    .is_err());
    assert!(update(
        &store,
        &running,
        json!({"run_id":NEXT,"status":"succeeded"})
    )
    .await
    .is_err());
    let done = update(
        &store,
        &left,
        json!({"run_id":ID,"status":"succeeded","metrics":{"score":0.8}}),
    )
    .await
    .unwrap();
    let late = update(
        &store,
        &running,
        json!({"run_id":ID,"status":"failed","error":"late reply"}),
    )
    .await
    .unwrap();
    assert_eq!(late, done);
    assert_eq!(get(&store, PROJECT, 1, ID).await.unwrap(), done);
    assert!(list(&store, PROJECT, 2).await.unwrap().is_empty());
}

#[tokio::test]
async fn clearing_the_chat_forgets_terminal_payloads_and_retires_ids_but_keeps_inflight_runs() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let form = recipe();
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let mut retired = Vec::new();
    for status in ["succeeded", "failed", "timed_out"] {
        let id = uuid::Uuid::new_v4().to_string();
        let run = initial(&store, &form, &id).await;
        update(
            &store,
            &run,
            json!({"run_id":id,"status":status,"stdout_tail":"private logs"}),
        )
        .await
        .unwrap();
        retired.push(run);
    }
    let waiting = initial(&store, &form, ID).await;
    let running = initial(&store, &form, NEXT).await;
    let running = update(&store, &running, json!({"run_id":NEXT,"status":"running"}))
        .await
        .unwrap();
    store
        .run(|mut conn| {
            let tx = conn.transaction().map_err(db)?;
            tx.execute(
                "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=1",
                [],
            )
            .map_err(db)?;
            tx.execute(
                "INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'',NULL)",
                [],
            )
            .map_err(db)?;
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
    let other_id = uuid::Uuid::new_v4().to_string();
    let archived = reserve(
        &store,
        PROJECT,
        2,
        &other_id,
        &form.name,
        "pilot",
        &params(),
        30,
        HELPER,
        None,
        None,
        &form,
    )
    .await
    .unwrap();
    let archived = update(
        &store,
        &archived,
        json!({"run_id":other_id,"status":"succeeded"}),
    )
    .await
    .unwrap();
    store
        .run(|mut conn| {
            let tx = conn.transaction().map_err(db)?;
            tx.execute(
                "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=2",
                [],
            )
            .map_err(db)?;
            tx.execute(
                "UPDATE desktop_chat_sessions SET snapshot=NULL WHERE id=1",
                [],
            )
            .map_err(db)?;
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
    store.clear().await.unwrap();
    let reopened = ChatStore::new(dir.path().into());
    assert_eq!(
        list(&reopened, PROJECT, 1).await.unwrap(),
        [running, waiting]
    );
    assert_eq!(
        get(&reopened, PROJECT, 2, &other_id).await.unwrap(),
        archived
    );
    assert_eq!(
        catalog::recipes(&reopened, PROJECT).await.unwrap(),
        [form.clone()]
    );
    for old in retired {
        assert!(find(&reopened, PROJECT, 1, &old.run_id).await.is_err());
        assert!(reserve(
            &reopened,
            PROJECT,
            1,
            &old.run_id,
            &form.name,
            "pilot",
            &params(),
            60,
            HELPER,
            old.question.as_deref(),
            None,
            &form
        )
        .await
        .is_err());
        assert!(update(
            &reopened,
            &old,
            json!({"run_id":old.run_id,"status":"running"})
        )
        .await
        .is_err());
    }
    let (live, tombstones, columns) = reopened
        .run(|conn| {
            let count = |sql| {
                conn.query_row(sql, [], |r| r.get::<_, usize>(0))
                    .map_err(db)
            };
            Ok((
                count("SELECT count(*) FROM desktop_experiment_runs")?,
                count("SELECT count(*) FROM desktop_experiment_retired_ids")?,
                count("SELECT count(*) FROM pragma_table_info('desktop_experiment_retired_ids')")?,
            ))
        })
        .await
        .unwrap();
    assert_eq!((live, tombstones, columns), (3, 3, 1));
}

#[tokio::test]
async fn a_paired_run_binds_the_successful_baseline_input_and_requires_a_changed_parameter() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let form = recipe();
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let base = initial(&store, &form, ID).await;
    let changed = [("seed".into(), "7".into())].into();
    let digest = "cd".repeat(32);
    let baseline = Some(ID);
    assert!(reserve(
        &store, PROJECT, 1, NEXT, &form.name, "pilot", &changed, 60, HELPER, None, baseline, &form
    )
    .await
    .is_err());
    let done = update(
        &store,
        &base,
        json!({"run_id":ID,"status":"succeeded","input_sha256":digest}),
    )
    .await
    .unwrap();
    assert!(reserve(
        &store,
        PROJECT,
        1,
        NEXT,
        &form.name,
        "pilot",
        &params(),
        59,
        HELPER,
        None,
        baseline,
        &form
    )
    .await
    .is_err());
    let mut other = form.clone();
    other.inputs.insert("pilot".into(), "data/other.csv".into());
    catalog::save_recipe(&store, PROJECT, other.clone())
        .await
        .unwrap();
    assert!(reserve(
        &store,
        PROJECT,
        1,
        NEXT,
        &other.name,
        "pilot",
        &changed,
        60,
        HELPER,
        None,
        baseline,
        &other
    )
    .await
    .is_err());
    catalog::save_recipe(&store, PROJECT, form.clone())
        .await
        .unwrap();
    let paired = reserve(
        &store, PROJECT, 1, NEXT, &form.name, "pilot", &changed, 60, HELPER, None, baseline, &form,
    )
    .await
    .unwrap();
    assert_eq!(paired.baseline_id.as_deref(), baseline);
    assert_eq!(
        paired.expected_input_sha256.as_deref(),
        Some(digest.as_str())
    );
    assert!(reserve(
        &store, PROJECT, 1, NEXT, &form.name, "pilot", &changed, 60, HELPER, None, None, &form
    )
    .await
    .is_err());
    // The in-flight pair still refers to its pinned digest, even after its completed baseline is cleared.
    store.clear().await.unwrap();
    assert_eq!(
        reserve(
            &store, PROJECT, 1, NEXT, &form.name, "pilot", &changed, 60, HELPER, None, baseline,
            &form
        )
        .await
        .unwrap(),
        paired
    );
    let invalid = Run {
        receipt: Some(json!({"status":"succeeded","input_sha256":"bad"})),
        ..done
    };
    assert!(baseline_input(&invalid, &form, "pilot", &changed).is_err());
}
