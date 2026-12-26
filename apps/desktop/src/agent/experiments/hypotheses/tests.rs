use super::*;
use serde_json::json;

fn recipe(name: &str, seconds: u32) -> Recipe {
    Recipe {
        name: name.into(),
        host: "node".into(),
        root: "/srv".into(),
        script: "calc.py".into(),
        script_sha256: "a".repeat(64),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: BTreeMap::from([("stations".into(), "sample.csv".into())]),
        parameters: BTreeMap::new(),
        max_seconds: seconds,
    }
}
fn fixture() -> (Material, Value) {
    let recipes = vec![recipe("large", 30), recipe("small", 8)];
    let metrics = recipes
        .iter()
        .map(|r| {
            (
                (r.name.clone(), "stations".into()),
                BTreeSet::from(["delta".into()]),
            )
        })
        .collect();
    let test = json!({"input":"stations","params":{},"metric":"delta","ranges":[{"min":null,"max":0},{"min":2,"max":null}]});
    let source = Evidence {
        kind: "experiment".into(),
        reference: "original-run".into(),
        label: "measured".into(),
        quote: "delta = 8".into(),
    };
    let response = json!({"explanations":[
        {"explanation":"Additional stations explain the rise","prediction":"Paired station means do not rise","evidence":[{"id":1,"quote":"delta = 8"}]},
        {"explanation":"Existing station means increased","prediction":"Paired station means rise by at least two units","evidence":[{"id":1,"quote":"delta = 8"}]}],
        "assessments":[{"name":"large","reason":"paired means reveal the two effects","test":test},
            {"name":"small","reason":"same contrast on the existing summary","test":test}],"missing":[]});
    (
        Material {
            sources: vec![source],
            recipes,
            metrics,
            baseline: None,
        },
        response,
    )
}

#[tokio::test]
async fn literature_is_bound_to_an_identifiable_project_excerpt_without_chat_text() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    let turn = |id, project, level, excerpt| {
        json!({
            "action":"research","user":"PRIVATE_DRAFT","answer":"PRIVATE_SAVED_ANSWER","request_id":id,
            "mode":"model","evidence":[],"research_tool":{"label":"Research","status":"succeeded",
            "source_evidence":{"project":project,"sources":[{"id":1,"title":"Study","level":level,"text":excerpt}]}}
        })
    };
    let body = json!({"turns":[turn("alpha","p","abstract","Matching observed differences."),
        turn("beta","other","abstract","PRIVATE_OTHER_PROJECT"),turn("gamma","p","bibliography","TITLE_ONLY")]});
    let (revision, _) = store.load().await.unwrap();
    store
        .save(revision, serde_json::from_value(body).unwrap())
        .await
        .unwrap();
    let m = material(&store, "p", 1, "plan", "Visible question", None)
        .await
        .unwrap();
    assert_eq!(m.sources.len(), 2);
    assert_eq!(m.sources[1].reference, "alpha/1");
    let sent = m.fields().to_string();
    assert!(sent.contains("Matching observed differences."));
    assert!(!sent.contains("PRIVATE") && !sent.contains("TITLE_ONLY"));
}
#[test]
fn literature_quotes_cannot_drop_digits_signs_or_exponents() {
    let (mut m, mut response) = fixture();
    m.sources[0].kind = "literature".into();
    let full = "The baseline was 12 °C and the change was −3.5 °C at 2e-3 s.";
    m.sources[0].quote = full.into();
    response["explanations"][1]["evidence"][0]["quote"] = json!(full);
    for (quote, valid) in [
        ("2 °C", false),
        ("3.5 °C", false),
        ("−3", false),
        ("5 °C", false),
        ("at 2", false),
        ("−3.5 °C", true),
        ("2e-3 s", true),
        (full, true),
    ] {
        response["explanations"][0]["evidence"][0]["quote"] = json!(quote);
        assert_eq!(
            validate::build("p", 1, "id", "question", &m, &response.to_string()).is_ok(),
            valid,
            "{quote}"
        );
    }
}

#[test]
fn model_excerpt_ends_before_partial_measurements_or_omission_markers() {
    let head = "文".repeat(999);
    for tail in [
        "12 °C",
        "−3.5",
        "1e-3",
        "1,234",
        crate::research::pubmed::ABSTRACT_GAP,
    ] {
        assert_eq!(literature_excerpt(&format!("{head}{tail}")), head);
    }
    let exact = format!("{}−1e-3", "热".repeat(995));
    assert_eq!(literature_excerpt(&format!("{exact} kelvin")), exact);
    assert_eq!(literature_excerpt("12 °C"), "12 °C");
}

#[test]
fn compares_all_eligible_budgets_and_binds_evidence_and_ranges() {
    let (m, response) = fixture();
    let plan = validate::build("p", 1, "id", "phenomenon", &m, &response.to_string()).unwrap();
    let selected = plan.selected.unwrap();
    assert_eq!(
        (selected.recipe.name.as_str(), selected.timeout_seconds),
        ("small", 8)
    );
    assert_eq!(selected.expectations, ["delta ≤ 0", "delta ≥ 2"]);
    assert_eq!(plan.explanations[0].evidence[0].reference, "original-run");
    let mut unavailable = response;
    unavailable["assessments"][1]["test"] = Value::Null;
    assert_eq!(
        validate::build("p", 1, "id", "phenomenon", &m, &unavailable.to_string())
            .unwrap()
            .selected
            .unwrap()
            .recipe
            .name,
        "large"
    );
}
#[test]
fn rejects_invented_anchors_choices_metrics_and_overlapping_ranges() {
    let (m, response) = fixture();
    for (pointer, value) in [
        ("/explanations/0/evidence/0/quote", json!("8")),
        ("/explanations/0/evidence/0/id", json!(3)),
        (
            "/explanations/1/prediction",
            response["explanations"][0]["prediction"].clone(),
        ),
        ("/assessments/0/name", json!("small")),
        ("/assessments/0/test/metric", json!("accuracy")),
        ("/assessments/0/test/input", json!("private.csv")),
        ("/assessments/0/test/params", json!({"unregistered":"foo"})),
        ("/assessments/0/test/ranges/1/min", json!(0)),
        (
            "/assessments/0/test/ranges/0",
            json!({"min":null,"max":null}),
        ),
    ] {
        let mut invalid = response.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            validate::build("p", 1, "id", "phenomenon", &m, &invalid.to_string()).is_err(),
            "{pointer}"
        );
    }
}
#[tokio::test]
async fn latest_baseline_keeps_the_last_measured_run_after_a_dataset_only_run() {
    let tmp = tempfile::tempdir().unwrap();
    let db = ChatStore::new(tmp.path().into());
    let ids = [
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    ];
    let runs = ids.clone();
    db.run(move |conn| {
        records::initialize(&conn)?;
        let hash = "ab".repeat(32);
        for (id, metrics) in runs.iter().zip([json!({"score":1.0}), json!({})]) {
            let spec = json!({"recipe":{"script_sha256":hash}});
            let receipt = json!({"status":"succeeded","script_sha256":hash,"input_sha256":hash,"metrics":metrics});
            conn.execute("INSERT INTO desktop_experiment_runs(run_id,project,session_id,spec,receipt) VALUES(?1,'project',1,?2,?3)",
                rusqlite::params![id, spec.to_string(), receipt.to_string()]).map_err(catalog::db)?;
        }
        Ok(())
    }).await.unwrap();
    let plan_id = uuid::Uuid::new_v4().to_string();
    assert!(matches!(
        store::reserve(&db, "project", 1, &plan_id, "question", Some("latest")).await.unwrap(),
        store::Bound::Pending(Some(id)) if id == ids[0]
    ));
}

#[tokio::test]
async fn scoped_plans_survive_reopen_and_clear_retires_late_requests() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    let id = uuid::Uuid::new_v4().to_string();
    let (mut material, _) = fixture();
    material.recipes.clear();
    let raw = r#"{"explanations":[],"assessments":[],"missing":["Need a comparable paired observation."]}"#;
    let build = || validate::build("project", 1, &id, "question", &material, raw).unwrap();
    assert!(matches!(
        store::reserve(&store, "project", 1, &id, "question", None)
            .await
            .unwrap(),
        store::Bound::Pending(None)
    ));
    assert!(store::reserve(&store, "project", 1, &id, "changed", None)
        .await
        .is_err());
    assert!(store::get(&store, "other", 1, &id).await.is_err());
    store::finish(&store, build()).await.unwrap();
    let reopened = ChatStore::new(temp.path().into());
    assert_eq!(
        store::history(&reopened, "project", 1).await.unwrap().len(),
        1
    );
    assert!(store::history(&reopened, "project", 2).await.is_err());
    assert!(matches!(
        store::reserve(&reopened, "project", 1, &id, "question", None)
            .await
            .unwrap(),
        store::Bound::Completed(_)
    ));
    reopened.clear().await.unwrap();
    assert!(store::get(&store, "project", 1, &id).await.is_err());
    assert!(store::reserve(&store, "project", 1, &id, "question", None)
        .await
        .is_err());
    assert!(store::finish(&store, build()).await.is_err());
}
