use super::*;

fn seed(c: &Connection) -> Result<i64, String> {
    let study = create(c, "private-project", 1, "Urban heat")?;
    append_to(
        c,
        study,
        Observation {
            project: "private-project",
            session: 1,
            kind: "discovery",
            origin: "search",
            title: "Heat",
            legacy: false,
        },
        json!({"papers":[
            {"title":"Park","sources":[{"abstract":{"text":"A park lowers temperature."}}]},
            {"title":"Road","sources":[{"abstract":{"text":"never-send-me"}}]}
        ]}),
    )?;
    manuscripts::ensure(c)?;
    let body = json!({"title":"Draft","sections":[{"heading":"Results","text":"A park lowers temperature.","citations":[],"displays":[]}]});
    let draft: manuscripts::Draft = serde_json::from_value(body).unwrap();
    let body = draft.encode()?;
    c.execute("INSERT INTO desktop_manuscripts(project,revision,digest,body) VALUES('private-project',1,?1,?2)",params![manuscripts::hash(&body),body]).map_err(db)?;
    Ok(study)
}

fn target() -> Target {
    Target {
        claim: "A park lowers temperature.".into(),
        chapter: Some("m1.1".into()),
        evidence: vec!["v1.1.1".into()],
    }
}

#[test]
fn panel_and_graph_share_receipt_checks_and_recorded_units() -> Result<(), String> {
    let c = crate::storage::test_connection();
    let project = "private-project";
    let study = create(&c, project, 1, "Temperature")?;
    let mut data = json!({
        "recipe":{"script_sha256":"a".repeat(64)},
        "receipt":{"status":"succeeded","script_sha256":"a".repeat(64),
            "input_sha256":"b".repeat(64),"metrics":{"effect":12}}
    });
    let save = |origin: &str, body: &Value| {
        append_to(
            &c,
            study,
            Observation {
                project,
                session: 1,
                kind: "analysis",
                origin,
                title: "Temperature",
                legacy: false,
            },
            body.clone(),
        )
    };
    // Older runs need no unit, environment lock or pre-declared input hash.
    save("legacy", &data)?;
    data["expected_input_sha256"] = json!("b".repeat(64));
    data["recipe"]["environment_lock"] = json!({"sha256":"c".repeat(64)});
    data["receipt"]["environment"] = json!({"sha256":"c".repeat(64)});
    data["receipt"]["unit"] = json!("K");
    save("global", &data)?;
    data["receipt"]["comparison"] = json!({"unit":"°C"});
    save("comparison", &data)?;
    data["receipt"]["units"] = json!({"effect":"°F"});
    save("specific", &data)?;
    for (key, value) in [
        ("status", json!("failed")),
        ("input_sha256", Value::Null),
        ("script_sha256", json!("d".repeat(64))),
        ("environment", json!({"sha256":"d".repeat(64)})),
    ] {
        let mut bad = data.clone();
        bad["receipt"][key] = value;
        save(key, &bad)?;
    }
    data["expected_input_sha256"] = json!("d".repeat(64));
    save("input_changed", &data)?;

    let desk = Desk::load(&c, project, 1, None)?.unwrap();
    let graph = graph::snapshot(&c, project, 1, None)?;
    for (index, expected) in ["12", "12 K", "12 °C", "12 °F"].into_iter().enumerate() {
        let id = index + 1;
        let packet = desk.library.packet(Target {
            claim: "Temperature".into(),
            chapter: None,
            evidence: vec![format!("v{id}.0.1")],
        })?;
        assert_eq!(packet.evidence[0].text, format!("effect = {expected}"));
        assert_eq!(
            graph["nodes"][format!("v{id}:receipt.metrics.effect")]["detail"],
            expected
        );
    }
    for id in 5..=9 {
        assert!(desk
            .library
            .packet(Target {
                claim: "Temperature".into(),
                chapter: None,
                evidence: vec![format!("v{id}.0.1")],
            })
            .is_err());
        assert!(graph["nodes"][format!("v{id}:receipt.metrics.effect")].is_null());
    }
    Ok(())
}

#[test]
fn archived_truncation_and_measurement_boundaries_survive_panel_clipping() -> Result<(), String> {
    let c = crate::storage::test_connection();
    let study = seed(&c)?;
    for (kind, body) in [
        (
            "literature",
            json!({"evidence":{"sources":[{"id":1,"level":"abstract",
            "text":"12 °C.","truncated":true}]}}),
        ),
        (
            "discovery",
            json!({"papers":[{"sources":[{"abstract":{
            "text":"12 °C.","truncated":true}}]}]}),
        ),
    ] {
        append_to(
            &c,
            study,
            Observation {
                project: "private-project",
                session: 1,
                kind,
                origin: "short",
                title: "Temperature",
                legacy: false,
            },
            body,
        )?;
    }
    let desk = Desk::load(&c, "private-project", 1, None)?.unwrap();
    for key in ["v2.1.1", "v3.1.1"] {
        let mut p = desk.library.packet(Target {
            claim: "2 °C.".into(),
            evidence: vec![key.into()],
            chapter: None,
        })?;
        assert!(p.evidence[0].clipped);
        assert_eq!(
            json!(agents::local(&p))["findings"][0]["stance"],
            "uncertain"
        );
        p.claim = "12 °C.".into();
        assert_eq!(json!(agents::local(&p))["findings"][0]["stance"], "retain");
        for quote in ["2 °C.", ".", "12 °C."] {
            let finding: agents::Finding = serde_json::from_value(json!({
                "source":1,"stance":"revise","quote":quote,"comment":"Check."
            }))
            .unwrap();
            assert_eq!(finding.check(&p).is_ok(), quote == "12 °C.");
        }
    }
    assert_eq!(material::clip("Temp 12.5 °C", 7), ("Temp ".into(), true));
    Ok(())
}

#[test]
fn locators_budget_and_archived_changes_are_enforced() -> Result<(), String> {
    let c = crate::storage::test_connection();
    let s = seed(&c)?;
    let desk = Desk::load(&c, "private-project", 1, None)?.unwrap();
    assert!(Desk::load(&c, "private-project", 2, None).is_err());
    assert!(Desk::load(&c, "other", 1, None)?.is_none());
    let mut changed = target();
    changed.claim = "A forged excerpt".into();
    assert!(desk.library.packet(changed).is_err());
    let mut wrong = target();
    wrong.evidence[0] = "v2.1.1".into();
    assert!(desk.library.packet(wrong).is_err());
    let packet = desk.library.packet(target())?;
    let model = ModelSelection {
        provider: models::catalog::ModelProvider::Custom,
        model: Some("test".into()),
        base_url: None,
    };
    assert!(agents::authorize(&packet, Some(&model), false, 4, 1).is_err());
    assert!(agents::authorize(&packet, Some(&model), true, 3, 1).is_err());
    assert!(agents::authorize(&packet, Some(&model), true, 4, 0).is_err());
    assert!(agents::authorize(&packet, Some(&model), true, 4, 1).is_ok());
    let review = agents::local(&packet);
    assert!(review.divided);
    desk.append(
        &c,
        None,
        &Report {
            packet,
            model: None,
            review,
        },
    )?;
    let after = Desk::load(&c, "private-project", 1, None)?.unwrap();
    assert!(after.guard(s, &desk.revision).is_err());
    assert_eq!(after.view(&c, None)?["history"][0]["stale"], false);
    validation::apply(
        &c,
        "private-project",
        1,
        s,
        validation::Action::Notice {
            target: 1,
            source_id: Some(1),
            state: "corrected".into(),
            reason: "revised".into(),
            source: "publisher".into(),
        },
    )?;
    let changed = Desk::load(&c, "private-project", 1, None)?.unwrap();
    assert!(changed.library.packet(target()).is_err());
    assert_eq!(changed.view(&c, None)?["history"][0]["stale"], true);
    assert!(changed
        .resolve(
            &c,
            1,
            Decision {
                role: 1,
                outcome: Outcome::Accept,
                note: "stale".into()
            }
        )
        .is_err());
    c.execute("UPDATE desktop_panel_log SET body='{}'", [])
        .unwrap();
    assert!(changed.view(&c, None).is_err());
    Ok(())
}

async fn send(store: &ChatStore, data: Value) -> Result<Value, String> {
    run_panel(
        store,
        "private-project",
        1,
        serde_json::from_value(data).unwrap(),
    )
    .await
}

#[tokio::test]
async fn rules_and_resolution_history_are_preserved_on_reopen() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let study = store.run(|c| seed(&c)).await?;
    let view = send(&store, json!({"action":"read"})).await?;
    let run = json!({"action":"run","study":study,"revision":view["revision"],"mode":"rules","confirmed":false,
        "target":{"claim":"A park lowers temperature.","chapter":"m1.1","evidence":["v1.1.1"]}});
    let mut result = send(&store, run.clone()).await?;
    assert!(send(&store, run).await.is_err());
    assert_eq!(
        result["history"][0]["data"]["review"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    for outcome in ["defer", "accept"] {
        result = send(
            &store,
            json!({"action":"resolve","study":study,"revision":result["revision"],"report":1,
            "decision":{"role":1,"outcome":outcome,"note":"review uncertainty"}}),
        )
        .await?;
    }
    drop(store);
    let store = ChatStore::new(dir.path().into());
    let saved = send(&store, json!({"action":"read"})).await?;
    assert_eq!(saved["history"][0]["decisions"][0][2]["outcome"], "accept");
    assert_eq!(saved["history"][0]["decisions"][1][2]["outcome"], "defer");
    Ok(())
}

#[tokio::test]
async fn scoped_roles_never_see_unselected_context_and_reject_false_quotes() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let study = store.run(|c| seed(&c)).await?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let selection = ModelSelection {
        provider: models::catalog::ModelProvider::Custom,
        model: Some("fixture".into()),
        base_url: Some(format!("http://{}/v1/", listener.local_addr().unwrap())),
    };
    models::picker::ModelPicker::default()
        .add(&store, selection)
        .await?;
    let server = std::thread::spawn(move || {
        let mut roles = std::collections::HashSet::new();
        for index in 0..5 {
            models::mock_exchange(&listener, "200 OK", |_, wire| {
                let message: Value =
                    serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
                assert_eq!(message["context"]["reviews"].is_array(), index == 3);
                assert!(!wire.to_string().contains("private-project"));
                assert!(!wire.to_string().contains("never-send-me"));
                roles.insert(wire["messages"][0]["content"].as_str().unwrap().to_owned());
                let quote = if index == 4 {
                    "forged"
                } else {
                    "lowers temperature"
                };
                let answer = json!({"stance":"revise","source":1,"quote":quote,"comment":"Check control area."});
                json!({"choices":[{"message":{"role":"assistant","content":answer.to_string()},"finish_reason":"stop"}]}).to_string()
            });
        }
        assert_eq!(roles.len(), 4);
    });
    let view = send(&store, json!({"action":"read"})).await?;
    let mut req = json!({"action":"run","study":study,"revision":view["revision"],"mode":"model","confirmed":false,
        "target":{"claim":"A park lowers temperature.","evidence":["v1.1.1"]}});
    assert!(send(&store, req.clone()).await.is_err());
    req["confirmed"] = json!(true);
    let result = send(&store, req.clone()).await?;
    assert_eq!(result["history"][0]["data"]["review"]["divided"], false);
    req["revision"] = result["revision"].clone();
    assert!(send(&store, req).await.is_err());
    server.join().unwrap();
    assert_eq!(
        send(&store, json!({"action":"read"})).await?["history"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}
