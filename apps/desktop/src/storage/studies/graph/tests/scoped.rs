use super::*;

fn graph(c: &Connection, request: Value) -> Result<Value, String> {
    run(c, "P", 1, serde_json::from_value(request).unwrap())
}

fn screen(c: &Connection, request: Value) -> Result<Value, String> {
    screening::run(c, "P", 1, serde_json::from_value(request).unwrap())
}

fn fixture(c: &Connection) -> Result<Value, String> {
    let study = create(c, "P", 1, "Cooling")?;
    add(
        c,
        study,
        "literature",
        "batch",
        json!({
            "sources":[
                {"id":1,"title":"Same entity","urls":["https://doi.org/10.1234/a"]},
                {"id":2,"title":"Same entity","urls":["https://doi.org/10.1234/b"]},
                {"id":3,"title":"Shade metadata only"}
            ],
            "evidence":{"sources":[
                {"id":1,"level":"fulltext_excerpt","page":4,
                 "text":"Wheat production rose. Shade reduced heat by 1.25 degrees. 树荫降低了地表温度。"},
                {"id":2,"level":"abstract","text":"Shade reduced heat by 99 degrees. Unselected detail."},
                {"id":3,"level":"bibliography","text":"Shade reduced heat by 123 degrees."}
            ], "claims":[{"text":"Unselected detail","evidence":[{"source_id":2,"relation":"supports","quote":"99 degrees"}]}]}
        }),
    )?;
    add(
        c,
        study,
        "discovery",
        "another",
        json!({"papers":[{"title":"Shared identifier",
        "identifiers":["https://doi.org/10.1234/a"],
        "sources":[{"abstract":{"text":"Shade reduced heat by 888 degrees."}}]}]}),
    )?;
    let start = screen(
        c,
        json!({"action":"create","study":study,"revision":0,"versions":[1],"include":"Shade","exclude":""}),
    )?;
    let items = &start["current"]["rows"];
    screen(
        c,
        json!({"action":"decide","study":study,"revision":start["revision"],"round":1,
        "ids":[items[0]["id"], items[2]["id"]],"decision":"include","reason":"human"}),
    )
}

#[test]
fn same_entity_and_shared_identifiers_never_expand_the_selected_round() -> Result<(), String> {
    let c = test_connection();
    let cycle = fixture(&c)?;
    let study = &cycle["study"];
    let complete = snapshot(&c, "P", 1, None)?;
    assert_eq!(complete["rounds"], json!([1]));
    assert!(complete["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "identifier"));
    let view = graph(&c, json!({"action":"scope","study":study,"round":1}))?;
    assert_eq!(view["included"], 2);
    assert_eq!(view["readable"], 1);
    for text in [
        "99 degrees",
        "123 degrees",
        "888 degrees",
        "Unselected",
        "Shared identifier",
        "10.1234/b",
    ] {
        assert!(!view.to_string().contains(text));
    }
    let ask = |question: &str| {
        graph(
            &c,
            json!({"action":"ask","study":study,"round":1,"revision":view["revision"],"question":question}),
        )
    };
    let result = ask("How did shade change heat?")?;
    assert_eq!(result["total"], 1);
    let answer = &result["answers"][0];
    assert_eq!(answer["page"], 4);
    assert_eq!(answer["quote"], "Shade reduced heat by 1.25 degrees");
    let node = &view["nodes"][answer["source"].as_str().unwrap()];
    assert_eq!(node["digest"], answer["digest"]);
    assert!(has(
        &view,
        answer["paper"].as_str().unwrap(),
        "contains",
        answer["source"].as_str().unwrap()
    ));
    assert_eq!(
        ask("树荫如何影响地表温度？")?["answers"][0]["quote"],
        "树荫降低了地表温度。"
    );
    assert_eq!(ask("Unselected")?["total"], 0);
    assert!(ask("    ").is_err());
    assert!(ask(&"x".repeat(241)).is_err());
    assert!(graph(&c, json!({"action":"scope","study":study,"round":22})).is_err());
    let stale = screen(
        &c,
        json!({"action":"decide","study":study,"revision":cycle["revision"],"round":1,
        "ids":[cycle["current"]["rows"][0]["id"]],"decision":"exclude","reason":"outside scope"}),
    )?;
    assert_ne!(cycle["revision"], stale["revision"]);
    assert!(ask("Shade").is_err());
    Ok(())
}

#[test]
fn withdrawals_and_corrupt_or_foreign_sources_invalidate_question_scope() -> Result<(), String> {
    let c = test_connection();
    let cycle = fixture(&c)?;
    let study = cycle["study"].as_i64().unwrap();
    let scope = json!({"action":"scope","study":study,"round":1});
    let view = graph(&c, scope.clone())?;
    let request = json!({"action":"ask","study":study,"round":1,"revision":view["revision"],"question":"Shade"});
    let hit = graph(&c, request.clone())?["answers"][0]["paper"].clone();
    let mut judged = request.clone();
    judged["action"] = json!("evaluate");
    judged["expected"] = json!([{"paper":hit,"role":"condition"}]);
    let evaluation = graph(&c, judged.clone())?;
    assert_eq!(evaluation["recall"]["condition"]["found"], json!([1, 1, 1]));
    assert_eq!(
        graph(&c, scope.clone())?["labels"]["current"][0]["question"],
        "Shade"
    );
    let mut invalid = judged.clone();
    invalid["expected"] = json!([{"paper":"other","role":"support"}]);
    assert!(graph(&c, invalid.clone()).is_err());
    invalid["expected"] = json!([{"paper":hit,"role":"support"},{"paper":hit,"role":"counter"}]);
    assert!(graph(&c, invalid).is_err());
    assert!(run(
        &c,
        "Other",
        1,
        serde_json::from_value(request.clone()).unwrap()
    )
    .is_err());
    validation::apply(
        &c,
        "P",
        1,
        study,
        validation::Action::Notice {
            target: 1,
            source_id: Some(1),
            state: "withdrawn".into(),
            source: "journal".into(),
            reason: "withdrawn".into(),
        },
    )?;
    assert!(graph(&c, request).is_err());
    let after = graph(&c, scope.clone())?;
    assert!(graph(&c, judged).is_err());
    assert_eq!(after["labels"], json!({"current":[],"stale":1}));
    assert_eq!(after["blocked"], 1);
    assert_eq!(after["readable"], 0);
    assert!(!after.to_string().contains("1.25"));
    c.execute("UPDATE desktop_study_versions SET body='{}' WHERE id=1", [])
        .map_err(db)?;
    assert!(graph(&c, scope).is_err());
    Ok(())
}
