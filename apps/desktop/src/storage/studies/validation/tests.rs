use super::*;

fn write(scope: &Scope<'_>, kind: &str, id: &str, body: Value) -> Version {
    scope.save(kind, 1, id, body).unwrap()
}

fn newest(scope: &Scope<'_>, kind: &str) -> Version {
    let id = scope
        .conn
        .query_row(
            "SELECT max(id) FROM desktop_study_versions WHERE study=?1 AND kind=?2",
            params![scope.study, kind],
            |r| r.get(0),
        )
        .unwrap();
    scope.load(id).unwrap()
}

fn run(value: f64) -> Value {
    json!({"input":"observations","params":{"scale":1},"recipe":{"name":"Station comparison",
       "script_sha256":"b".repeat(64),"environment_lock":{"sha256":"e".repeat(64)}},
       "receipt":{"status":"succeeded","input_sha256":"a".repeat(64),"script_sha256":"b".repeat(64),
        "environment":{"sha256":"e".repeat(64)},"companions":{"samples":{"path":"samples.csv","sha256":"c".repeat(64)}},
        "metrics":{"effect":value,"se":0.2},"comparison":{"unit":"C"}}})
}

#[test]
fn later_run_is_compared_once_and_withdrawal_invalidates_descendants_only() {
    let conn = super::super::super::test_connection();
    let study = create(&conn, "P", 1, "stations").unwrap();
    let scope = Scope::new(&conn, "P", study).unwrap();
    let first = write(&scope, "analysis", "base", run(1.5));
    reconcile(&conn, "P", study).unwrap();
    let plan = newest(&scope, "validation");
    assert_eq!(plan.data["rule"], "exact");
    assert_eq!(plan.data["unit"], "C");
    let mut later = run(1.6);
    later["baseline_id"] = json!("base");
    write(&scope, "analysis", "later", later);
    reconcile(&conn, "P", study).unwrap();
    let observation = newest(&scope, "observation");
    assert_eq!(observation.data["plan"], plan.id);
    assert_eq!(observation.data["status"], "diverged");
    assert!(observation.data["qc"].is_null());
    let latest = newest(&scope, "briefing");
    reconcile(&conn, "P", study).unwrap();
    assert_eq!(latest.id, newest(&scope, "briefing").id);
    apply(
        &conn,
        "P",
        1,
        study,
        Action::Notice {
            target: first.id,
            source_id: None,
            state: "withdrawn".into(),
            reason: "被替换".into(),
            source: "archive v2".into(),
        },
    )
    .unwrap();
    let mut records = [latest, observation, plan, newest(&scope, "validation")];
    annotate(&conn, "P", study, &mut records).unwrap();
    for v in &records[..3] {
        assert!(v.data["validation_warning"]
            .as_str()
            .unwrap()
            .contains("撤回"));
    }
    assert!(records[3].data["validation_warning"].is_null());
    assert_eq!(
        scope.load(records[1].id).unwrap().data["status"],
        "diverged"
    );
    reconcile(&conn, "P", study).unwrap();
    assert!(newest(&scope, "briefing").data["summary"]
        .as_str()
        .unwrap()
        .contains("撤回"));
}

#[test]
fn imported_files_keep_provenance_and_block_clock_unit_and_scope_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let conn = super::super::super::test_connection();
    let id = create(&conn, root, 1, "Study").unwrap();
    let scope = Scope::new(&conn, root, id).unwrap();
    write(&scope, "analysis", "base", run(1.5));
    reconcile(&conn, root, id).unwrap();
    let mut plan = newest(&scope, "validation");
    // A backdated archive timestamp may not make a retrospective observation prospective.
    conn.execute(
        "UPDATE desktop_study_versions SET created='2020-01-01T00:00:00.000Z' WHERE id=?1",
        [plan.id],
    )
    .unwrap();
    annotate(&conn, root, id, std::slice::from_mut(&mut plan)).unwrap();
    assert!(plan.data["template"]["value"].is_null());
    assert!(scope.load(plan.id).unwrap().data["template"].is_null());
    let mut content = plan.data["template"].clone();
    assert_eq!(content["input"], "observations");
    assert_eq!(content["params"], json!({"scale":1}));
    content["value"] = json!(1.5);
    std::thread::sleep(std::time::Duration::from_millis(25));
    content["observed_at"] = json!(chrono::Utc::now());
    content["source"] = json!("record 1");
    content["qc"] = json!("pass");
    let file = "reading.json";
    let import = |name: &str| {
        apply(
            &conn,
            root,
            1,
            id,
            Action::Import {
                plan: plan.id,
                file: name.into(),
            },
        )
    };
    let save = |v: &Value| std::fs::write(dir.path().join(file), v.to_string()).unwrap();
    save(&content);
    assert!(import("../reading.json").is_err());
    assert!(import("reading.json:alternate.json").is_err());
    import(file).unwrap();
    let obs = newest(&scope, "observation");
    assert_eq!(obs.data["status"], "matched");
    assert_eq!(
        obs.data["sha256"],
        format!("{:x}", Sha256::digest(content.to_string()))
    );
    import(file).unwrap();
    assert_eq!(newest(&scope, "observation").id, obs.id);
    let mut changed = content.clone();
    changed["value"] = json!(2.1);
    save(&changed);
    assert!(import(file).is_err());
    for (key, value) in [
        ("unit", json!("F")),
        ("metric", json!("mean")),
        ("input", json!("other")),
        ("params", json!({"scale":2})),
        ("input_sha256", json!("x".repeat(64))),
        ("script_sha256", Value::Null),
        ("environment_sha256", json!("d".repeat(64))),
        ("companions", json!({})),
        ("qc", json!("fail")),
        ("observed_at", json!("2020-05-01T00:00:00Z")),
    ] {
        let mut changed = content.clone();
        changed["source"] = json!(format!("record {key}"));
        changed[key] = value;
        save(&changed);
        import(file).unwrap();
        assert_eq!(
            newest(&scope, "observation").data["status"],
            "inconclusive",
            "{key}"
        );
    }
    for key in ["input", "params"] {
        let mut changed = content.clone();
        changed["source"] = json!(format!("missing {key}"));
        changed.as_object_mut().unwrap().remove(key);
        save(&changed);
        import(file).unwrap();
        assert_eq!(
            newest(&scope, "observation").data["status"],
            "inconclusive",
            "{key}"
        );
    }
    for (key, value) in [
        ("plan_sha256", json!("f".repeat(64))),
        ("plan", json!(plan.id + 1)),
        ("observed_at", json!("9999-05-01T00:00:00Z")),
        ("qc", json!("")),
        ("unknown", json!(0)),
    ] {
        let mut changed = content.clone();
        changed[key] = value;
        save(&changed);
        assert!(import(file).is_err(), "{key}");
    }
    save(&content);
    create(&conn, root, 1, "New question").unwrap();
    assert!(import(file).is_err());
    assert_eq!(scope.load(obs.id).unwrap().data["value"], 1.5);
}

#[test]
fn replacement_requires_the_latest_external_version_and_a_direct_correction() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let conn = super::super::super::test_connection();
    let id = create(&conn, root, 1, "study").unwrap();
    let scope = Scope::new(&conn, root, id).unwrap();
    write(&scope, "analysis", "run", run(1.5));
    reconcile(&conn, root, id).unwrap();
    let plan = newest(&scope, "validation");
    let mut reading = observations::template(&plan);
    assert!(reading["supersedes"].is_null());
    reading["value"] = json!(2);
    reading["qc"] = json!("pass");
    reading["source"] = json!("station");
    std::thread::sleep(std::time::Duration::from_millis(25));
    reading["observed_at"] = json!(chrono::Utc::now());
    let file = "measurement.json";
    let import = |v: &Value| {
        std::fs::write(dir.path().join(file), v.to_string()).unwrap();
        apply(
            &conn,
            root,
            1,
            id,
            Action::Import {
                plan: plan.id,
                file: file.into(),
            },
        )
    };
    let report = |target: i64, state: &str| {
        apply(
            &conn,
            root,
            1,
            id,
            Action::Notice {
                target,
                source_id: None,
                state: state.into(),
                reason: "station offset".into(),
                source: "meter log".into(),
            },
        )
        .unwrap()
    };
    import(&reading).unwrap();
    reconcile(&conn, root, id).unwrap();
    let old = newest(&scope, "observation");
    let old_brief = newest(&scope, "briefing");
    assert_eq!(old.data["status"], "diverged");
    reading["value"] = json!(1.5);
    reading["supersedes"] = json!({"version":old.id,"digest":old.digest});
    assert!(import(&reading).is_err());
    report(old.id, "corrected");
    let notice = newest(&scope, "notice");
    for (field, value) in [
        ("source", json!("other station")),
        ("observed_at", json!("2022-01-01T00:00:00Z")),
        ("supersedes", Value::Null),
        ("supersedes", json!({"version":old.id,"digest":plan.digest})),
        ("supersedes", json!({"version":plan.id,"digest":old.digest})),
    ] {
        let mut invalid = reading.clone();
        invalid[field] = value;
        assert!(import(&invalid).is_err(), "{field}");
    }
    import(&reading).unwrap();
    let fresh = newest(&scope, "observation");
    assert_eq!(fresh.data["supersedes"], reading["supersedes"]);
    assert_eq!(fresh.data["evidence"][1], link(&notice, "target"));
    assert_eq!(fresh.data["status"], "matched");
    assert_eq!(scope.load(old.id).unwrap().data, old.data);
    import(&reading).unwrap();
    assert_eq!(newest(&scope, "observation").id, fresh.id);
    let current = Scope::new(&conn, root, id).unwrap();
    assert!(current.warning(&old, None, 0).unwrap().is_some());
    assert!(current.warning(&old_brief, None, 0).unwrap().is_some());
    assert!(current.warning(&fresh, None, 0).unwrap().is_none());
    reading["value"] = json!(1.6);
    report(fresh.id, "corrected");
    assert!(import(&reading).is_err(), "cannot skip a version");
    reading["supersedes"] = json!({"version":fresh.id,"digest":fresh.digest});
    report(fresh.id, "withdrawn");
    assert!(
        import(&reading).is_err(),
        "withdrawal precludes replacement"
    );
}

#[test]
fn plan_only_attaches_complete_measurements_from_the_original_literature() {
    let original = "The baseline was 12 °C and the change was −3.5 °C.";
    for (quote, valid) in [
        ("2 °C", false),
        ("3.5 °C", false),
        ("−3", false),
        (original, true),
    ] {
        let conn = super::super::super::test_connection();
        let id = create(&conn, "P", 1, "study").unwrap();
        let scope = Scope::new(&conn, "P", id).unwrap();
        let source = write(
            &scope,
            "literature",
            "paper",
            json!({
                "evidence":{"sources":[{"id":7,"text":original}]}
            }),
        );
        let base = write(&scope, "analysis", "base", run(1.5));
        write(
            &scope,
            "hypothesis",
            "hyp",
            json!({
                "phenomenon":"Station variance",
                "explanations":[
                    {"explanation":"first","prediction":"low","evidence":[{"kind":"literature","reference":"paper/7","quote":quote}]},
                    {"explanation":"second","prediction":"high","evidence":[{"kind":"experiment","reference":"base","quote":"effect = 1.5"}]}],
                "selected":{"metric":"effect","ranges":[{"max":1.5},{"min":2.5}],
                    "baseline_id":"base","recipe":base.data["recipe"],"input":"observations","params":{"scale":2}}
            }),
        );
        reconcile(&conn, "P", id).unwrap();
        let plan = newest(&scope, "validation");
        assert_eq!(
            plan.data["rule"],
            if valid { "intervals" } else { "descriptive" },
            "{quote}"
        );
        assert_eq!(
            plan.data["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|link| link["version"] == source.id
                    && link["source_id"] == 7
                    && link["quote"] == quote),
            valid,
            "{quote}"
        );
    }
}

#[test]
fn predeclared_intervals_use_exact_quotes_and_propagate_only_matching_notices() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    let source = write(
        &scope,
        "literature",
        "paper",
        json!({
            "evidence":{"sources":[{"id":7,"text":"Example passage."},{"id":12,"text":"A different article."}]}
        }),
    );
    let base = write(&scope, "analysis", "base", run(1.5));
    let mut h = json!({"phenomenon":"Station variance",
        "explanations":[
            {"explanation":"first","prediction":"low","evidence":[{"kind":"literature","reference":"paper/7","quote":"Example passage."}]},
            {"explanation":"second","prediction":"high","evidence":[{"kind":"experiment","reference":"base","quote":"effect = 1.5"}]}],
        "selected":{"metric":"effect","ranges":[{"max":1.5},{"min":2.5}],
            "baseline_id":"base","recipe":base.data["recipe"],"input":"observations","params":{"scale":2}}});
    write(&scope, "hypothesis", "hyp", h.clone());
    reconcile(&conn, "P", id).unwrap();
    let plan = newest(&scope, "validation");
    assert_eq!(plan.data["rule"], "intervals");
    assert_eq!(observations::template(&plan)["params"], json!({"scale":2}));
    let mut measured = run(2.5);
    measured["params"] = h["selected"]["params"].clone();
    write(&scope, "analysis", "hyp", measured);
    reconcile(&conn, "P", id).unwrap();
    let observation = newest(&scope, "observation");
    assert_eq!(observation.data["status"], "second");
    assert_eq!(observation.data["params"], h["selected"]["params"]);
    for (source_id, warn) in [(12, false), (7, true)] {
        let op = Action::Notice {
            target: source.id,
            source_id: Some(source_id),
            state: "corrected".into(),
            source: "publisher correction 1".into(),
            reason: "Correction".into(),
        };
        apply(&conn, "P", 1, id, op).unwrap();
        let current = Scope::new(&conn, "P", id).unwrap();
        assert_eq!(
            current.warning(&observation, None, 0).unwrap().is_some(),
            warn
        );
    }
    h["explanations"][0]["evidence"][0]["quote"] = json!("Invented passage");
    write(&scope, "hypothesis", "other", h.clone());
    reconcile(&conn, "P", id).unwrap();
    assert_eq!(newest(&scope, "validation").data["rule"], "descriptive");
    assert!(!observations::disjoint(&json!([{"max":1.5},{"min":1.5}])));
    assert!(!observations::disjoint(
        &json!([{"max":1.5},{"min":2.5,"max":1.0}])
    ));
}

#[test]
fn changed_environment_and_companions_and_retrospective_runs_are_not_confirmed() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    write(&scope, "analysis", "base", run(1.5));
    write(&scope, "analysis", "retrospective", json!({"receipt":null}));
    reconcile(&conn, "P", id).unwrap();
    for name in ["retrospective", "environment", "companions", "params"] {
        let mut measured = run(1.5);
        measured["baseline_id"] = json!("base");
        match name {
            "environment" => measured["receipt"]["environment"]["sha256"] = json!("f".repeat(64)),
            "companions" => {
                measured["receipt"]["companions"]["samples"]["sha256"] = json!("a".repeat(64))
            }
            "params" => measured["params"]["scale"] = json!(2),
            _ => {}
        }
        write(&scope, "analysis", name, measured);
        reconcile(&conn, "P", id).unwrap();
        let obs = newest(&scope, "observation");
        assert_eq!(obs.data["source"], name);
        assert_eq!(obs.data["status"], "inconclusive", "{name}");
    }
}

#[test]
fn damaged_and_out_of_scope_records_fail_closed_without_rewriting_snapshots() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    let discovery = write(
        &scope,
        "discovery",
        "question",
        json!({"datasets":[{"eligibility":"exploratory","independence":"overlap"}],"searches":[{"status":"failed"}]}),
    );
    reconcile(&conn, "P", id).unwrap();
    let plan = newest(&scope, "validation");
    assert_eq!(plan.data["gaps"].as_array().unwrap().len(), 2);
    let other = create(&conn, "Q", 2, "study").unwrap();
    let op = Action::Notice {
        target: discovery.id,
        source_id: None,
        state: "withdrawn".into(),
        source: "ref".into(),
        reason: "erratum".into(),
    };
    assert!(apply(&conn, "Q", 2, other, op).is_err());
    conn.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE id=?1",
        [discovery.id],
    )
    .unwrap();
    assert!(scope.warning(&plan, None, 0).unwrap().is_some());
    assert_eq!(plan.digest, scope.load(plan.id).unwrap().digest);
}

#[test]
fn same_article_reopened_in_another_chat_checks_stable_ids_not_titles() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    let first = write(
        &scope,
        "literature",
        "one",
        json!({"sources":[
        {"id":1,"title":"Title","urls":["https://doi.org/10.1234/A","https://pubmed.ncbi.nlm.nih.gov/21/"]},
        {"id":2,"title":"Title","urls":["https://doi.org/10.1234/B"]}]}),
    );
    let second = scope
        .save(
            "literature",
            2,
            "two",
            json!({"sources":[{"id":8,"urls":["https://doi.org/10.1234/a"]}]}),
        )
        .unwrap();
    let unrelated = write(
        &scope,
        "literature",
        "three",
        json!({"sources":[{"id":1,"title":"Title","urls":["https://doi.org/10.1234/B"]}]}),
    );
    let supplement = write(
        &scope,
        "literature",
        "four",
        json!({"pubmed_read":{"pmid":"21","source_id":8}}),
    );
    let observed = write(
        &scope,
        "discovery",
        "five",
        json!({"papers":[{"identifiers":["https://pubmed.ncbi.nlm.nih.gov/21"]}]}),
    );
    apply(
        &conn,
        "P",
        1,
        id,
        Action::Notice {
            target: first.id,
            source_id: Some(1),
            state: "withdrawn".into(),
            reason: "reported".into(),
            source: "supplier".into(),
        },
    )
    .unwrap();
    let current = Scope::new(&conn, "P", id).unwrap();
    for record in [second, supplement, observed] {
        assert!(current
            .warning(&record, None, 0)
            .unwrap()
            .unwrap()
            .contains("同一来源"));
    }
    assert!(current.warning(&unrelated, None, 0).unwrap().is_none());
    assert!(current.warning(&first, Some(2), 0).unwrap().is_none());
}

#[test]
fn a_data_correction_only_reaches_runs_with_both_input_hashes() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    let source = write(
        &scope,
        "discovery",
        "one",
        json!({"datasets":[{"matrix_sha256":"a".repeat(64),"samples_sha256":"c".repeat(64)}]}),
    );
    let measured = write(&scope, "analysis", "two", run(1.5));
    let mut changed = run(1.5);
    changed["receipt"]["companions"]["samples"]["sha256"] = json!("f".repeat(64));
    let unrelated = write(&scope, "analysis", "three", changed);
    apply(
        &conn,
        "P",
        1,
        id,
        Action::Notice {
            target: source.id,
            source_id: None,
            state: "corrected".into(),
            reason: "column".into(),
            source: "upstream metadata".into(),
        },
    )
    .unwrap();
    let current = Scope::new(&conn, "P", id).unwrap();
    assert!(current.warning(&measured, None, 0).unwrap().is_some());
    assert!(current.warning(&unrelated, None, 0).unwrap().is_none());
}

#[test]
fn implicit_repeats_choose_latest_locked_prior_contract_not_a_matching_value() {
    let conn = super::super::super::test_connection();
    let id = create(&conn, "P", 1, "study").unwrap();
    let scope = Scope::new(&conn, "P", id).unwrap();
    write(&scope, "analysis", "a", run(1.5));
    reconcile(&conn, "P", id).unwrap();
    let second = write(&scope, "analysis", "b", run(1.6));
    reconcile(&conn, "P", id).unwrap();
    let plan = newest(&scope, "validation");
    assert_eq!(plan.data["tolerance"], 0);
    let third = scope.save("analysis", 2, "c", run(1.5)).unwrap();
    reconcile(&conn, "P", id).unwrap();
    let observation = newest(&scope, "observation");
    let data = &observation.data;
    assert_eq!(data["plan"], plan.id);
    assert_eq!(data["baseline_version"], second.id);
    assert_eq!(data["registration_version"], third.id);
    assert_eq!(data["pairing"], "locked_repeat");
    assert_eq!(data["status"], "diverged");
    assert_eq!(data["value"], 1.5);
    assert_eq!(
        scope.load(second.id).unwrap().data["receipt"]["metrics"]["effect"],
        1.6
    );
    for scenario in [
        "params",
        "environment",
        "input",
        "script",
        "sample",
        "unlocked",
        "baseline",
    ] {
        let mut changed = run(1.5);
        match scenario {
            "params" => changed["params"]["scale"] = json!(2),
            "environment" => {
                changed["recipe"]["environment_lock"]["sha256"] = json!("f".repeat(64));
                changed["receipt"]["environment"]["sha256"] = json!("f".repeat(64));
            }
            "input" => changed["receipt"]["input_sha256"] = json!("f".repeat(64)),
            "script" => {
                changed["recipe"]["script_sha256"] = json!("f".repeat(64));
                changed["receipt"]["script_sha256"] = json!("f".repeat(64));
            }
            "sample" => {
                changed["receipt"]["companions"]["samples"]["sha256"] = json!("f".repeat(64))
            }
            "unlocked" => changed["recipe"]["environment_lock"] = Value::Null,
            "baseline" => changed["baseline_id"] = json!("missing"),
            _ => unreachable!(),
        }
        write(&scope, "analysis", scenario, changed);
        reconcile(&conn, "P", id).unwrap();
        assert_eq!(
            newest(&scope, "observation").id,
            observation.id,
            "{scenario}"
        );
    }
}
