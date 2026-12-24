use super::*;

fn example() -> Input {
    serde_json::from_value(json!({
        "paper":"Park temperature. Table 2", "repository":"https://github.com/example/park",
        "commit":"f".repeat(40),"dependencies":"Python 3.11",
        "recipe":{"name":"Temperature","script":"urban.py","script_sha256":"a".repeat(64),
            "host":"node-a","root":"/lab","parameters":{"reference":["rural","suburb"]},
            "inputs":{"small":"demo.csv","full":"measurements.csv"},"max_seconds":120},
        "params":{"reference":"rural"},"timeout_seconds":60,
        "sample":{"input":"small","expected":"change = 0 ± 0 °C\nsites = 3 count","sha256":""},
        "trial":{"input":"full","expected":"change = -1.3 ± 0.1 °C","sha256":"c".repeat(64)}
    }))
    .unwrap()
}

#[test]
fn template_requires_pinned_code_and_unambiguous_references() {
    let mut p = example();
    let draft = p.draft().unwrap();
    assert_eq!(draft["sample"][0]["target"], 0.0);
    assert_eq!(draft["sample"][0]["unit"], "°C");
    assert_eq!(draft["trial"][0]["tolerance"], 0.1);
    p.commit = "main".into();
    assert!(p.draft().is_err());
    for bad in [
        "https://github.com/a/b?token=bad",
        "https://github.com/a/..",
        "https://github.com/a/b/c",
        "https://github.com@malicious.test/a/b",
    ] {
        let mut p = example();
        p.repository = bad.into();
        assert!(p.draft().is_err());
    }
    for bad in ["v = 0", "v = NaN mm", "v = 1 ± -1 mm", "v = 1 mm\nv = 2 mm"] {
        let mut p = example();
        p.sample.expected = bad.into();
        assert!(p.draft().is_err(), "{bad}");
    }
    let mut p = example();
    p.trial.as_mut().unwrap().input = "small".into();
    assert!(p.draft().is_err());
    p.trial = None;
    assert!(p.draft().unwrap()["trial"].is_null());
}

fn reply(action: &str, packet: &Value) -> Result<Value, String> {
    assert_eq!(action, "start");
    let sample = packet["spec"]["input"] == "demo.csv";
    if sample {
        assert!(packet["spec"]["expected_input_sha256"].is_null());
    } else {
        assert_eq!(packet["spec"]["expected_input_sha256"], "c".repeat(64));
    }
    let id = packet["run_id"].as_str().unwrap();
    Ok(
        json!({"run_id":id,"status":"succeeded","run_dir":format!("/lab/.omicflow-runs/{id}"),
        "script_sha256":"a".repeat(64),"input_sha256":if sample{"b".repeat(64)}else{"c".repeat(64)},
        "metrics":{"change":if sample {0.0}else{-1.3},"sites":3},
        "stdout_tail":"","stderr_tail":"","artifacts":[{"name":"metrics.csv","sha256":"d".repeat(64)}]}),
    )
}

#[test]
fn decimal_tolerance_includes_both_edges_and_preserves_exact_checks() {
    let result = |target: &str, n: f64| {
        let r = json!({"metrics":{"change":n}});
        assess(&r, &parse(target).unwrap(), "", None)
    };
    let target = "change = -1.3 ± 0.1 °C";
    assert_eq!(result(target, -1.2), "passed");
    assert_eq!(result(target, -1.4), "passed");
    assert_eq!(result(target, -1.19999), "outside");
    assert_eq!(result(target, -1.40001), "outside");
    assert_eq!(result("change = 0.4 ± 0.1 °C", 0.3), "passed");
    assert_eq!(result("change = 1 °C", 1.0 + f64::EPSILON), "outside");
}

#[tokio::test]
async fn changed_file_fails_before_the_script_and_retry_keeps_its_pin() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
    let mut input = example();
    input.sample.sha256 = "b".repeat(64);
    catalog::save_recipe(&store, "A", input.recipe.clone())
        .await
        .unwrap();
    let send = |r: Value| {
        handle(
            &store,
            &routes,
            "A".into(),
            1,
            serde_json::from_value(r).unwrap(),
        )
    };
    let draft = send(json!({"action":"draft","input":input})).await.unwrap();
    let item = send(
        json!({"action":"lock","input":input,"nonce":draft["nonce"],"digest":draft["digest"]}),
    )
    .await
    .unwrap();
    let run = || send(json!({"action":"run","digest":draft["digest"],"stage":"sample"}));
    fn disconnected(action: &str, packet: &Value) -> Result<Value, String> {
        assert_eq!(action, "start");
        assert_eq!(packet["spec"]["expected_input_sha256"], "b".repeat(64));
        Err("lost acknowledgement".into())
    }
    assert!(transport::TEST_CALL
        .scope(disconnected, run())
        .await
        .is_err());
    let reserved = records::list(&store, "A", 1).await.unwrap();
    assert_eq!(reserved.len(), 1);
    assert_eq!(reserved[0].run_id, item["sample"]["run_id"]);
    assert_eq!(reserved[0].expected_input_sha256, Some("b".repeat(64)));
    fn swapped(action: &str, packet: &Value) -> Result<Value, String> {
        assert_eq!(packet["spec"]["expected_input_sha256"], "b".repeat(64));
        let id = packet["run_id"].as_str().unwrap();
        if action == "lookup" {
            return Ok(json!({"run_id":id,"missing":true}));
        }
        assert_eq!(action, "start");
        Ok(
            json!({"run_id":id,"status":"failed","run_dir":format!("/lab/.omicflow-runs/{id}"),
            "script_sha256":"a".repeat(64),"input_sha256":"e".repeat(64),
            "timeline":[{"stage":"claimed","at_ms":1},{"stage":"script_verified","at_ms":2},{"stage":"failed","at_ms":3}],
            "metrics":{},"stdout_tail":"","stderr_tail":"","artifacts":[]}),
        )
    }
    transport::TEST_CALL.scope(swapped, run()).await.unwrap();
    let result = send(json!({"action":"list"})).await.unwrap();
    assert_eq!(result[0]["sample"]["status"], "wrong_input");
    assert_eq!(result[0]["sample"]["input_sha256"], "e".repeat(64));
    assert!(
        send(json!({"action":"run","digest":draft["digest"],"stage":"trial"}))
            .await
            .is_err()
    );
    assert_eq!(records::list(&store, "A", 1).await.unwrap().len(), 1);
}

#[tokio::test]
async fn separate_authorizations_bound_to_project_checks_and_verified_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let routes = Dispatcher::default();
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, ("node-a".into(), "remote/kagent_tmux.py".into()));
    catalog::save_recipe(&store, "A", example().recipe)
        .await
        .unwrap();
    let send = |r: Value| {
        handle(
            &store,
            &routes,
            "A".into(),
            1,
            serde_json::from_value(r).unwrap(),
        )
    };
    let draft = send(json!({"action":"draft","input":example()}))
        .await
        .unwrap();
    assert_eq!(draft["draft"]["trial"][0]["name"], "change");
    let mut lock =
        json!({"action":"lock","input":example(),"nonce":draft["nonce"],"digest":draft["digest"]});
    lock["input"]["commit"] = json!("e".repeat(40));
    assert!(send(lock.clone()).await.is_err());
    lock["input"]["commit"] = json!("f".repeat(40));
    let item = send(lock.clone()).await.unwrap();
    assert_eq!(item["sample"]["status"], "unrun");
    assert_eq!(item, send(lock).await.unwrap());
    let ask = |stage| json!({"action":"run","digest":draft["digest"],"stage":stage});
    assert!(send(ask("trial")).await.is_err());
    assert!(records::list(&store, "A", 1).await.unwrap().is_empty());
    let read = || send(json!({"action":"list"}));
    let run = |stage| transport::TEST_CALL.scope(reply, send(ask(stage)));
    run("sample").await.unwrap();
    let partial = read().await.unwrap();
    assert_eq!(partial[0]["sample"]["status"], "passed");
    assert_eq!(partial[0]["trial"]["status"], "unrun");
    run("trial").await.unwrap();
    assert_eq!(read().await.unwrap()[0]["trial"]["status"], "passed");
    assert!(send(ask("sample")).await.is_err());
    assert_eq!(records::list(&store, "A", 1).await.unwrap().len(), 2);
    let list = || serde_json::from_value(json!({"action":"list"})).unwrap();
    assert_eq!(
        handle(&store, &routes, "B".into(), 1, list())
            .await
            .unwrap(),
        json!([])
    );
    assert!(handle(&store, &routes, "A".into(), 2, list())
        .await
        .is_err());
    let reopened = ChatStore::new(dir.path().into());
    assert_eq!(
        handle(&reopened, &routes, "A".into(), 1, list())
            .await
            .unwrap()[0]["trial"]["status"],
        "passed"
    );
    store
        .run(|c| {
            c.execute("UPDATE desktop_method_templates SET body='{}'", [])
                .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(read().await.is_err());
}

#[test]
fn no_fabricated_pass_for_wrong_inputs_or_missing_metrics() {
    let expected = parse("effect = 0 ± 1 °C").unwrap();
    let hash = "a".repeat(64);
    let r = json!({"input_sha256":hash,"metrics":{"effect":0.0}});
    assert_eq!(assess(&r, &expected, &hash, None), "passed");
    assert_eq!(assess(&r, &expected, &hash, Some(&hash)), "same_input");
    assert_eq!(assess(&r, &expected, &"b".repeat(64), None), "wrong_input");
    let r = json!({"input_sha256":hash,"metrics":{"other":0.0}});
    assert_eq!(assess(&r, &expected, &hash, None), "incomplete");
    let r = json!({"input_sha256":hash,"metrics":{"effect":1.01}});
    assert_eq!(assess(&r, &expected, &hash, None), "outside");
}
