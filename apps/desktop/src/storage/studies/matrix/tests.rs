use super::*;

fn db_fixture() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    assert_eq!(create(&c, "A", 1, "Temperature").unwrap(), 1);
    c
}

fn paper() -> Paper {
    serde_json::from_value(json!({"id":"paper-1","title":"Urban heat & light","urls":["https://doi.org/10.1234/example"],
        "sources":[{"database":"library","version":12,"digest":"a".repeat(64),"locator":"p:3","page":3,
        "text":"Night cooling was 0 °C. Daytime cooling was 1.5 °C.","level":"full_text"}]})).unwrap()
}

fn read() -> Value {
    json!({"action":"read","round":1,"study":1})
}
fn cell() -> Value {
    json!({"action":"cell","paper":"paper-1","condition":"","field":"Cooling","value":{
      "state":"reported","raw":"0","normalized":"0","unit":"°C","quote":"Night cooling was 0 °C.",
      "confirmed":true,"note":"","version":12,"locator":"p:3"}})
}
fn run(
    c: &Connection,
    batch: &[(Paper, bool)],
    previous: &Value,
    mut request: Value,
) -> Result<(Value, Option<Export>), String> {
    request["revision"] = previous["revision"].clone();
    request["study"] = json!(1);
    request["round"] = json!(1);
    let typed: Request = serde_json::from_value(request).unwrap();
    apply(c, "A", 1, 1, &[1], batch, typed)
}
fn initial(c: &Connection, batch: &[(Paper, bool)]) -> Value {
    let start = run(c, batch, &Value::Null, read()).unwrap().0;
    run(
        c,
        batch,
        &start,
        json!({"action":"fields","fields":["Cooling","Private"]}),
    )
    .unwrap()
    .0
}

#[test]
fn conversion_requires_an_exact_preview_and_undo_never_overwrites_a_later_edit() {
    let c = db_fixture();
    let mut sample = paper();
    sample.sources[0].text = "Length was 0.5 m. Measured 50 cm.".into();
    let batch = vec![(sample, false)];
    let mut page = initial(&c, &batch);
    let mut edit = cell();
    for (condition, raw, unit) in [
        ("", "0.5", "m"),
        ("same", "50", "cm"),
        ("area", "50", "cm²"),
        ("missing", "", ""),
    ] {
        if !condition.is_empty() {
            page = run(
                &c,
                &batch,
                &page,
                json!({"action":"row","paper":"paper-1","condition":condition}),
            )
            .unwrap()
            .0;
        }
        edit["condition"] = json!(condition);
        edit["value"]["raw"] = json!(raw);
        edit["value"]["normalized"] = json!("");
        edit["value"]["quote"] = json!("Length was 0.5 m. Measured 50 cm.");
        edit["value"]["unit"] = json!(unit);
        if raw.is_empty() {
            edit["value"]["state"] = json!("not_reported");
        }
        page = run(&c, &batch, &page, edit.clone()).unwrap().0;
    }
    let mut request = json!({"action":"convert","field":"Cooling","target":"cm","actor":"Alice"});
    let preview = run(&c, &batch, &page, request.clone()).unwrap().0;
    let rows = &preview["preview"]["rows"];
    assert_eq!(rows[0]["after"], "50");
    assert_eq!(rows[1]["status"], "unchanged");
    assert_eq!(rows[2]["status"], "unit");
    assert_eq!(rows[3]["status"], "unreported");
    request["token"] = preview["preview"]["token"].clone();
    let mut forged = request.clone();
    forged["target"] = json!("km");
    assert!(run(&c, &batch, &page, forged).is_err());
    let converted = run(&c, &batch, &page, request.clone()).unwrap().0;
    assert!(run(&c, &batch, &page, request.clone()).is_err());
    let value = &converted["rows"][0]["cells"]["Cooling"];
    assert_eq!(value["raw"], "0.5");
    assert_eq!(value["normalized"], "50");
    assert_eq!(value["unit"], "cm");
    let export = |page: &Value| {
        run(
            &c,
            &batch,
            page,
            json!({"action":"export","fields":["Cooling","Private"]}),
        )
        .unwrap()
        .1
        .unwrap()
        .csv
    };
    let csv = export(&converted);
    assert!(csv
        .contains("\"Cooling.raw\",\"Cooling.raw_unit\",\"Cooling.normalized\",\"Cooling.unit\""));
    assert!(csv.contains("\"0.5\",\"m\",\"50\",\"cm\""));
    let widths = csv
        .lines()
        .map(|s| s.split("\",\"").count())
        .collect::<BTreeSet<_>>();
    assert_eq!(widths.len(), 1);
    let mut undo = json!({"action":"undo_conversion","batch":value["revision"],"actor":"Bob"});
    undo["token"] =
        run(&c, &batch, &converted, undo.clone()).unwrap().0["preview"]["token"].clone();
    let reverted = run(&c, &batch, &converted, undo).unwrap().0;
    assert_eq!(reverted["rows"][0]["cells"]["Cooling"]["unit"], "m");
    assert_eq!(reverted["rows"][0]["cells"]["Cooling"]["normalized"], "");
    assert!(export(&reverted).contains("\"0.5\",\"m\",\"\",\"m\""));
    request["token"] = Value::Null;
    request["token"] =
        run(&c, &batch, &reverted, request.clone()).unwrap().0["preview"]["token"].clone();
    let converted = run(&c, &batch, &reverted, request).unwrap().0;
    let mut again = json!({"action":"convert","field":"Cooling","target":"mm","actor":"Chris"});
    again["token"] =
        run(&c, &batch, &converted, again.clone()).unwrap().0["preview"]["token"].clone();
    let chained = run(&c, &batch, &converted, again).unwrap().0;
    assert!(export(&chained).contains("\"0.5\",\"m\",\"500\",\"mm\""));
    edit["condition"] = json!("");
    let manual = run(&c, &batch, &chained, edit).unwrap().0;
    assert!(run(
        &c,
        &batch,
        &manual,
        json!({"action":"undo_conversion","actor":"Bob",
        "batch":chained["rows"][0]["cells"]["Cooling"]["revision"]})
    )
    .err()
    .unwrap()
    .contains("整批"));
}

#[test]
fn matrix_preserves_zero_conditions_and_every_human_revision() {
    let c = db_fixture();
    let batch = vec![(paper(), false)];
    let start = initial(&c, &batch);
    let saved = run(&c, &batch, &start, cell()).unwrap().0;
    assert!(run(&c, &batch, &start, cell()).is_err());
    let row = run(
        &c,
        &batch,
        &saved,
        json!({"action":"row","paper":"paper-1","condition":"Day"}),
    )
    .unwrap()
    .0;
    let mut day = cell();
    day["condition"] = json!("Day");
    day["value"]["raw"] = json!("1.5");
    day["value"]["normalized"] = json!("");
    day["value"]["quote"] = json!("Daytime cooling was 1.5 °C.");
    let rows = run(&c, &batch, &row, day).unwrap().0;
    assert_eq!(rows["rows"][0]["cells"]["Cooling"]["raw"], "0");
    assert_eq!(rows["rows"][1]["cells"]["Cooling"]["raw"], "1.5");
    let mut changed = cell();
    changed["value"]["confirmed"] = json!(false);
    changed["value"]["note"] = json!("check calibration");
    run(&c, &batch, &rows, changed).unwrap();
    let reopened = run(&c, &batch, &Value::Null, read()).unwrap().0;
    let history = run(
        &c,
        &batch,
        &reopened,
        json!({"action":"history","field":"Cooling","condition":"","paper":"paper-1"}),
    )
    .unwrap()
    .0;
    assert_eq!(history["history"].as_array().unwrap().len(), 2);
    assert_eq!(history["history"][0]["confirmed"], false);
    assert_eq!(history["history"][1]["confirmed"], true);
    assert_eq!(history["history"][1]["page"], 3);
    assert_eq!(history["history"][1]["digest"], "a".repeat(64));
    c.execute(
        "UPDATE desktop_evidence_edits SET body=replace(body,'calibration','other')",
        [],
    )
    .unwrap();
    assert!(run(&c, &batch, &Value::Null, read()).is_err());
}

#[test]
fn matrix_rejects_unread_values_wrong_sources_and_unexplained_normalization() {
    let c = db_fixture();
    let mut batch = vec![(paper(), false)];
    let start = initial(&c, &batch);
    for (key, bad) in [
        ("version", json!(5)),
        ("locator", json!("other")),
        ("quote", json!("not in passage")),
        ("normalized", json!("12")),
        ("raw", json!("99")),
        ("state", json!("not_reported")),
        ("state", json!("unread")),
    ] {
        let mut req = cell();
        req["value"][key] = bad;
        assert!(run(&c, &batch, &start, req).is_err(), "{key}");
    }
    let mut req = cell();
    req["value"] = json!({"state":"not_reported","version":12,"locator":"p:3"});
    let snapshot = run(&c, &batch, &start, req.clone()).unwrap().0;
    assert_eq!(
        snapshot["rows"][0]["cells"]["Cooling"]["state"],
        "not_reported"
    );
    req["value"]["state"] = json!("conflict");
    assert!(run(&c, &batch, &snapshot, req.clone()).is_err());
    req["value"]["note"] = json!("Conflicting results");
    run(&c, &batch, &snapshot, req).unwrap();
    batch[0].0.sources[0].level = "bibliography".into();
    let view = run(&c, &batch, &Value::Null, read()).unwrap().0;
    assert!(run(&c, &batch, &view, cell()).is_err());
    let mut req = cell();
    req["value"] = json!({"state":"unread"});
    assert!(run(&c, &batch, &view, req).is_ok());
}

#[test]
fn matrix_exports_selected_columns_only_and_pins_sources_across_incremental_screening() {
    let c = db_fixture();
    let mut batch = vec![(paper(), false)];
    batch[0].0.zotero_key = Some("Urban2026".into());
    let start = initial(&c, &batch);
    let saved = run(&c, &batch, &start, cell()).unwrap().0;
    let export = json!({"action":"export","fields":["Cooling"]});
    let result = run(&c, &batch, &saved, export.clone()).unwrap().1.unwrap();
    let key = saved["papers"][0]["key"].as_str().unwrap();
    assert!(result.csv.contains(key) && result.bib.contains(key));
    assert!(result.bib.contains("10.1234/example"));
    assert!(result.bib.contains(&format!("@misc{{{key},")));
    assert!(result.bib.contains("ids = {Urban2026}"));
    assert!(result.csv.contains("zotero_key") && result.csv.contains("Urban2026"));
    assert!(!result.csv.contains("Private") && !result.csv.contains("Night cooling"));
    assert!(result.csv.contains("\"0\"") && result.csv.contains(&"a".repeat(64)));
    assert!(run(
        &c,
        &batch,
        &saved,
        json!({"action":"export","fields":["unknown"]})
    )
    .is_err());
    let mut second = batch[0].0.sources[0].clone();
    second.version = 13;
    second.digest = "b".repeat(64);
    batch[0].0.sources.insert(0, second);
    assert!(run(&c, &batch, &saved, export.clone()).is_err());
    let refreshed = run(&c, &batch, &Value::Null, read()).unwrap().0;
    assert_eq!(refreshed["papers"][0]["key"], key);
    assert_eq!(refreshed["rows"][0]["cells"]["Cooling"]["stale"], false);
    assert_eq!(refreshed["rows"][0]["cells"]["Cooling"]["version"], 12);
    let mut with_quote = export.clone();
    with_quote["quotes"] = json!(true);
    let public = run(&c, &batch, &refreshed, with_quote).unwrap().1.unwrap();
    assert!(public.csv.contains("Night cooling") && !public.csv.contains("Daytime"));
    batch[0].0.sources.pop();
    let revised = run(&c, &batch, &Value::Null, read()).unwrap().0;
    assert_eq!(revised["rows"][0]["cells"]["Cooling"]["stale"], true);
    let flagged = run(&c, &batch, &revised, export).unwrap().1.unwrap();
    assert!(flagged.csv.contains("stale") && !flagged.csv.contains("\"0\""));
    assert!(flagged.bib.contains("pending review"));
    assert!(!flagged.bib.contains("Urban2026") && !flagged.csv.contains("Urban2026"));
}

#[test]
fn matrix_offers_distinct_verbatim_candidates_only_from_available_readings() {
    let c = db_fixture();
    let mut batch = vec![(paper(), false)];
    batch[0].0.sources[0].text =
        "Cooling: 0 °C\nCooling：2.5 °C\nAnnual cooling: 3 °C\nCooling: 1–3 °C".into();
    let start = initial(&c, &batch);
    let request = json!({"action":"history","paper":"paper-1","condition":"","field":"Cooling"});
    let page = run(&c, &batch, &start, request.clone()).unwrap().0;
    let hints = page["suggestions"].as_array().unwrap();
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0]["raw"], "0");
    assert_eq!(hints[1]["quote"], "Cooling：2.5 °C");
    assert_eq!(hints[1]["unit"], "°C");
    assert_eq!(hints[1]["version"], 12);
    assert_eq!(page["revision"], start["revision"]);
    assert_eq!(page["history"], json!([]));
    batch[0].0.sources[0].level = "bibliography".into();
    let fresh = run(&c, &batch, &Value::Null, read()).unwrap().0;
    let page = run(&c, &batch, &fresh, request).unwrap().0;
    assert_eq!(page["suggestions"], json!([]));
}

#[test]
fn matrix_follows_the_selected_study_and_screening_round() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    let (study, round) = screening::fixture(&c);
    let request = |data| serde_json::from_value(data).unwrap();
    let first = execute(&c, "A", 1, request(json!({"action":"read"})))
        .unwrap()
        .0;
    let fields = execute(
        &c,
        "A",
        1,
        request(json!({"action":"fields","study":study,"round":round,
        "revision":first["revision"],"fields":["Dose"]})),
    )
    .unwrap()
    .0;
    let paper = &fields["papers"][0];
    let source = paper["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["page"] == 3)
        .unwrap();
    let write = json!({"action":"cell","study":study,"round":round,"revision":fields["revision"],
        "paper":paper["id"],"condition":"","field":"Dose",
        "value":{"raw":"12.5","state":"reported","quote":"Study results: 12.5 mg per day.",
            "version":source["version"],"locator":source["locator"]}});
    assert!(execute(&c, "B", 1, request(write.clone())).is_err());
    let next = execute(&c, "A", 1, request(write.clone())).unwrap().0;
    assert_eq!(next["rows"][0]["cells"]["Dose"]["page"], 3);
    create(&c, "A", 1, "Other").unwrap();
    let old = json!({"action":"read","study":study,"round":round});
    assert!(execute(&c, "A", 1, request(old)).is_err());
}
