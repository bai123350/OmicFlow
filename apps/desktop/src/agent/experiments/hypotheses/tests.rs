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
        role: None,
    };
    let response = json!({"explanations":[
        {"explanation":"Additional stations explain the rise","prediction":"Paired station means do not rise","evidence":[{"id":1,"quote":"delta = 8"}]},
        {"explanation":"Existing station means increased","prediction":"Paired station means rise by at least two units","evidence":[{"id":1,"quote":"delta = 8"}]}],
        "assessments":[{"name":"large","reason":"paired means reveal the two effects","test":test},
            {"name":"small","reason":"same contrast on the existing summary","test":test}],"missing":[]});
    (
        Material {
            limits: Limits::default(),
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

#[tokio::test]
async fn prior_counterexample_survives_recency_without_transferring_to_another_claim() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    let mut rows = Vec::new();
    for (i, relation) in [
        "contradicts",
        "contradicts",
        "supports",
        "supports",
        "supports",
        "supports",
    ]
    .into_iter()
    .enumerate()
    {
        let condition = if i == 1 { "乙地" } else { "甲地" };
        let passage = format!(
            "{condition}记录 {i} 显示用电{}。",
            if i < 2 { "回升" } else { "下降" }
        );
        rows.push(json!({
            "action":"research","user":"检索","answer":"甲地用电下降 [1]。","request_id":format!("turn{i}"),
            "mode":"model","evidence":[],"research_tool":{"label":"Research","status":"succeeded",
                "source_evidence":{"project":"p",
                    "claims":[{"text":"甲地用电下降 [1]。","conditions":"甲地","evidence":[
                        {"source_id":1,"relation":relation,"quote":passage,"condition":condition}
                    ],"missing_source_ids":[]}],
                    "sources":[{"id":1,"title":format!("Study {i}"),"level":"abstract","text":passage}]}}
        }));
    }
    let (revision, _) = store.load().await.unwrap();
    store
        .save(
            revision,
            serde_json::from_value(json!({"turns":rows})).unwrap(),
        )
        .await
        .unwrap();
    let m = material(&store, "p", 1, "plan", "甲地用电下降", None)
        .await
        .unwrap();
    let fields = m.fields();
    let shown = fields["sources"].as_array().unwrap();
    assert_eq!(shown.len(), 5);
    assert_eq!(shown[1]["role"], "counterexample");
    assert_eq!(shown[1]["label"], "Study 0");
    assert_eq!(shown[2]["role"], "original");
    assert_eq!(shown[3]["role"], "incomparable");
    assert!(!fields.to_string().contains("turn0"));
    let other = material(&store, "p", 1, "second", "甲地用电未下降", None)
        .await
        .unwrap();
    assert!(other.sources[1..]
        .iter()
        .all(|s| s.role == Some(literature::Role::Background)));
    let raw = r#"{"explanations":[],"assessments":[],"missing":["待核原始读数"]}"#;
    let plan = validate::build("p", 1, "plan", "甲地用电下降", &m, raw).unwrap();
    assert_eq!(plan.literature.unwrap()[0].reference, "turn0/1");
}

#[tokio::test]
async fn plan_uses_a_rechecked_excerpt_but_not_the_check_query_or_unverified_text() {
    use crate::storage::claim_checks::{BeginCheck, ClaimKey};
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    let original = uuid::Uuid::new_v4().to_string();
    let check = uuid::Uuid::new_v4().to_string();
    let claim = "At site A use fell [1].";
    let source = json!({"action":"research","user":"Retrieve data","answer":claim,"request_id":original,
        "mode":"model","evidence":[],"research_tool":{"label":"Research","status":"succeeded",
          "source_evidence":{"project":"p","sources":[{"id":1,"title":"Report","level":"bibliography"}],
             "claims":[{"text":claim,"conditions":"site A","evidence":[],"missing_source_ids":[1]}]}}});
    let (revision, _) = store.load().await.unwrap();
    store
        .save(
            revision,
            serde_json::from_value(json!({"turns":[source]})).unwrap(),
        )
        .await
        .unwrap();
    let key = ClaimKey {
        project: "p".into(),
        session_id: 1,
        source_request_id: Some(original),
        question: None,
        answer: None,
        claim_index: 0,
        claim_text: claim.into(),
    };
    let BeginCheck::Start { lease, .. } = store
        .begin_claim_check(key.clone(), check.clone())
        .await
        .unwrap()
    else {
        panic!()
    };
    let mut source = json!({"title":"Independent validation","url":"https://pubmed.ncbi.nlm.nih.gov/1234/",
        "level":"abstract","excerpt":"At site A use increased.","quote":"use increased.","condition":"site A",
        "relation":"contradicts","previously_seen":false,"new_evidence":true,"query_indices":[1]});
    let valid = source.clone();
    source["excerpt"] = json!("PRIVATE_UNVERIFIED");
    let report = serde_json::from_value(
        json!({"verdict":"contradicts","summary":"PRIVATE_NOTE","queries":[],
        "sources":[source,valid]}),
    )
    .unwrap();
    store
        .finish_claim_check(key, check.clone(), lease, Ok(report))
        .await
        .unwrap();
    let found = material(&store, "p", 1, "plan", "At site A use fell", None)
        .await
        .unwrap();
    assert_eq!(found.sources.len(), 2);
    assert_eq!(found.sources[1].reference, format!("check:{check}/2"));
    assert_eq!(
        found.sources[1].role,
        Some(literature::Role::Counterexample)
    );
    let sent = found.fields().to_string();
    assert!(!sent.contains("PRIVATE") && !sent.contains(&check));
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
fn compare_rounded_predictions_before_timeouts_with_a_hard_budget() {
    use measurement::Resolution;
    let (mut m, mut response) = fixture();
    m.recipes[0].max_seconds = 60;
    m.recipes[1].max_seconds = 30;
    for (i, min) in [1.40, 1.02].into_iter().enumerate() {
        response["assessments"][i]["test"]["ranges"] =
            json!([{"min":0,"max":1.00},{"min":min,"max":2}]);
    }
    let body = response.to_string();
    let build = |m: &Material| validate::build("p", 1, "id", "phenomenon", m, &body).unwrap();
    let legacy = build(&m);
    assert_eq!(legacy.selected.unwrap().recipe.name, "small");
    assert_eq!(
        legacy.alternatives[0].reading.as_ref().unwrap().resolution,
        Resolution::Unknown
    );
    m.limits = serde_json::from_value(
        json!({"instrument":{"metric":"delta","step":0.1},"max_seconds":60}),
    )
    .unwrap();
    let plan = build(&m);
    assert_eq!(plan.selected.as_ref().unwrap().recipe.name, "large");
    assert_eq!(
        plan.alternatives[0].reading.as_ref().unwrap().resolution,
        Resolution::Distinct
    );
    assert_eq!(
        plan.alternatives[1].reading.as_ref().unwrap().resolution,
        Resolution::Overlap
    );
    assert!(!plan.alternatives[1].eligible);
    assert_eq!(
        plan.alternatives[1].reading.as_ref().unwrap().predictions[1],
        "1.02 ≤ delta ≤ 2"
    );
    assert_eq!(plan.limits, m.limits);
    assert!(!m.fields().to_string().contains("instrument"));
    m.limits.max_seconds = Some(30);
    let blocked = build(&m);
    assert!(blocked.selected.is_none() && !blocked.missing.is_empty());
    assert!(blocked.alternatives.iter().all(|a| !a.eligible));
    assert!(blocked
        .alternatives
        .iter()
        .any(|a| a.reading.as_ref().unwrap().over_budget));
    let mut old = serde_json::to_value(legacy.alternatives).unwrap();
    old[0].as_object_mut().unwrap().remove("reading");
    assert!(serde_json::from_value::<Vec<Alternative>>(old).unwrap()[0]
        .reading
        .is_none());
}

#[tokio::test]
async fn limits_belong_to_the_request_and_must_reference_an_observed_metric() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    let id = uuid::Uuid::new_v4().to_string();
    let (m, _) = fixture();
    let input = |metric: &str, step: f64| {
        serde_json::from_value::<Limits>(json!({"instrument":{"metric":metric,"step":step}}))
            .unwrap()
    };
    for step in [0.0, -0.01] {
        assert!(input("delta", step).binding().is_err());
    }
    assert!(input("unobserved", 0.1).validate(&m).is_err());
    for step in [0.1, 0.1, 0.5] {
        assert_eq!(
            store::reserve(&store, "p", 1, &id, "question", None, &input("delta", step))
                .await
                .is_ok(),
            step == 0.1
        );
    }
    assert!(
        store::reserve(&store, "p", 1, &id, "question", None, &Limits::default())
            .await
            .is_err()
    );
    store.clear().await.unwrap();
    store
        .run(|conn| {
            assert_eq!(
                conn.query_row("SELECT count(*) FROM desktop_hypothesis_limits", [], |r| {
                    r.get::<_, usize>(0)
                })
                .unwrap(),
                0
            );
            Ok(())
        })
        .await
        .unwrap();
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
        store::reserve(&db, "project", 1, &plan_id, "question", Some("latest"), &Limits::default()).await.unwrap(),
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
        store::reserve(
            &store,
            "project",
            1,
            &id,
            "question",
            None,
            &Limits::default()
        )
        .await
        .unwrap(),
        store::Bound::Pending(None)
    ));
    assert!(store::reserve(
        &store,
        "project",
        1,
        &id,
        "changed",
        None,
        &Limits::default()
    )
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
        store::reserve(
            &reopened,
            "project",
            1,
            &id,
            "question",
            None,
            &Limits::default()
        )
        .await
        .unwrap(),
        store::Bound::Completed(_)
    ));
    reopened.clear().await.unwrap();
    assert!(store::get(&store, "project", 1, &id).await.is_err());
    assert!(store::reserve(
        &store,
        "project",
        1,
        &id,
        "question",
        None,
        &Limits::default()
    )
    .await
    .is_err());
    assert!(store::finish(&store, build()).await.is_err());
}
