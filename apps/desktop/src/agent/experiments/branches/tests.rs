use super::*;

pub(super) fn example() -> (Connection, Run) {
    let c = crate::storage::test_connection();
    records::initialize(&c).unwrap();
    let recipe = Recipe {
        name: "Urban".into(),
        host: "node".into(),
        root: "/study".into(),
        script: "site.py".into(),
        script_sha256: "a".repeat(64),
        dataset_output: None,
        input_check: None,
        companions: Default::default(),
        environment_lock: None,
        inputs: [("data".into(), "city.csv".into())].into(),
        parameters: [(
            "window".into(),
            ["1", "2", "3", "4", "5"].map(String::from).to_vec(),
        )]
        .into(),
        max_seconds: 30,
    };
    catalog::all(&c, "A").unwrap();
    c.execute(
        "INSERT INTO desktop_experiment_recipes VALUES('A','Urban',?1)",
        [json!(recipe).to_string()],
    )
    .unwrap();
    let mut run = Run {
        run_id: uuid::Uuid::new_v4().to_string(),
        project: "A".into(),
        session_id: 1,
        recipe,
        input: "data".into(),
        params: [("window".into(), "1".into())].into(),
        timeout_seconds: 10,
        helper: "remote/kagent_experiment.py".into(),
        question: None,
        baseline_id: None,
        replication_id: None,
        expected_input_sha256: None,
        receipt: None,
    };
    records::insert(&c, &run).unwrap();
    finish(&c, &run.run_id, "succeeded", 5.);
    run.receipt = records::lookup(&c, "A", 1, &run.run_id)
        .unwrap()
        .unwrap()
        .receipt;
    (c, run)
}

pub(super) fn finish(c: &Connection, id: &str, status: &str, value: f64) {
    let receipt = json!({"run_id":id,"status":status,"run_dir":format!("/study/.omicflow-runs/{id}"),
        "input_sha256":"b".repeat(64),"script_sha256":"a".repeat(64),"metrics":{"score":value},
        "artifacts":[{"name":"metrics.csv","sha256":"c".repeat(64)}],"stdout_tail":"","stderr_tail":""});
    c.execute(
        "UPDATE desktop_experiment_runs SET receipt=?1 WHERE run_id=?2",
        params![receipt.to_string(), id],
    )
    .unwrap();
    c.execute(
        "DELETE FROM desktop_experiment_dispatch WHERE run_id=?1",
        [id],
    )
    .unwrap();
}

pub(super) fn draft(c: &Connection, run: &Run) -> Plan {
    let study = studies::selected(c, "A", 1, false).unwrap().unwrap();
    Plan {
        id: uuid::Uuid::new_v4().to_string(),
        study,
        baseline: run.run_id.clone(),
        metric: "score".into(),
        minimize: false,
        threshold: 0.25,
        seconds: 10,
        variants: suggest(run).try_into().unwrap(),
        limits: vec![],
        rate: None,
    }
}

#[test]
fn grouped_rates_use_the_frozen_count_columns_and_never_impute_missing_values() {
    let (c, mut base) = example();
    let mut plan = draft(&c, &base);
    let old = json!(plan);
    assert!(old.get("rate").is_none() && old.get("limits").is_none());
    assert_eq!(
        digest(&plan),
        digest(serde_json::from_value::<Plan>(old).unwrap())
    );
    base.receipt.as_mut().unwrap()["metrics"] = json!({"na":1,"da":1,"nb":1,"db":9});
    plan.metric = "completion".into();
    let spec = json!({"aggregation":"macro","missing":"reject","groups":[
        {"name":"A","numerator":"na","denominator":"da"},
        {"name":"B","numerator":"nb","denominator":"db"}]});
    plan.rate = Some(serde_json::from_value(spec.clone()).unwrap());
    assert!((plan.validate_selection(&base).unwrap() - 5. / 9.).abs() < 1e-14);
    let original = digest(&plan);
    let mut pooled = spec;
    pooled["aggregation"] = json!("pooled");
    plan.rate = Some(serde_json::from_value(pooled.clone()).unwrap());
    assert_ne!(original, digest(&plan));
    assert_eq!(plan.validate_selection(&base).unwrap(), 0.2);
    for invalid in [
        Value::Null,
        json!(0),
        json!(-1),
        json!(0.3),
        json!(9007199254740992_u64),
    ] {
        base.receipt.as_mut().unwrap()["metrics"]["db"] = invalid;
        assert!(plan.score(&base).is_none());
    }
    base.receipt.as_mut().unwrap()["metrics"]["db"] = json!(9);
    base.receipt.as_mut().unwrap()["metrics"]["nb"] = json!(0);
    assert_eq!(plan.score(&base), Some(0.1));
    pooled["groups"][1]["denominator"] = json!("da");
    plan.rate = Some(serde_json::from_value(pooled).unwrap());
    assert!(plan.validate_selection(&base).is_err());
}

#[test]
fn locked_bounds_must_be_measured_ordered_and_unique() {
    let (c, base) = example();
    for invalid in [
        json!([{"metric":"latency","max":10}]),
        json!([{"metric":"score"}]),
        json!([{"metric":"score","min":2,"max":1}]),
        json!([{"metric":"score","min":0},{"metric":"score","max":2}]),
    ] {
        let mut p = draft(&c, &base);
        p.limits = serde_json::from_value(invalid).unwrap();
        assert!(p.validate_selection(&base).is_err());
    }
}

#[test]
fn preview_never_dispatches_and_replays_preserve_every_outcome() {
    let (c, run) = example();
    let p = draft(&c, &run);
    let request = |token: Option<String>| {
        execute(
            &c,
            "A",
            1,
            Request::Compare {
                plan: Box::new(p.clone()),
                approval: token,
            },
            Some(&run.helper),
        )
    };
    let count = || {
        c.query_row(
            "SELECT count(*) FROM desktop_experiment_dispatch",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let token = request(None).unwrap()["preview"]["approval"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(count(), 0);
    assert!(request(Some("x".into())).is_err());
    let launched = request(Some(token.clone())).unwrap();
    let first = &launched["groups"][0]["results"];
    assert_eq!(count(), 2);
    assert_ne!(first[0]["id"], first[1]["id"]);
    finish(&c, first[0]["id"].as_str().unwrap(), "failed", 100.);
    finish(&c, first[1]["id"].as_str().unwrap(), "succeeded", 4.);
    let again = request(Some(token)).unwrap();
    let comparison = &again["groups"][0]["comparison"];
    assert_eq!(comparison["baseline"]["score"], 5.);
    assert_eq!(comparison["allowed"].as_array().unwrap().len(), 3);
    let res = &again["groups"][0]["results"];
    assert_eq!(res[0]["state"], "failed");
    assert!(res[0]["delta"].is_null());
    assert_eq!(res[1]["delta"], -1.);
    assert_eq!(count(), 0);
    assert!(execute(
        &c,
        "other",
        1,
        Request::Compare {
            plan: Box::new(p),
            approval: None
        },
        Some(&run.helper)
    )
    .is_err());
}

#[test]
fn baseline_and_parameter_checks_precede_authorization() {
    let (c, run) = example();
    let mut p = draft(&c, &run);
    let preview = |p: &Plan| {
        execute(
            &c,
            "A",
            1,
            Request::Compare {
                plan: Box::new(p.clone()),
                approval: None,
            },
            Some(&run.helper),
        )
    };
    p.variants[1] = p.variants[0].clone();
    assert!(preview(&p).is_err());
    let mut p = draft(&c, &run);
    p.variants[0].insert("window".into(), "6".into());
    assert!(preview(&p).is_err());
    let p = draft(&c, &run);
    let token = preview(&p).unwrap()["preview"]["approval"]
        .as_str()
        .unwrap()
        .to_string();
    finish(&c, &run.run_id, "succeeded", 9.);
    assert!(execute(
        &c,
        "A",
        1,
        Request::Compare {
            plan: Box::new(p),
            approval: Some(token)
        },
        Some(&run.helper)
    )
    .is_err());
}
