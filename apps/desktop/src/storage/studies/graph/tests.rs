use super::*;
use crate::storage::test_connection;
mod scoped;

fn add(c: &Connection, study: i64, kind: &str, origin: &str, data: Value) -> Result<Value, String> {
    append_to(
        c,
        study,
        Observation {
            project: "P",
            session: 1,
            kind,
            origin,
            title: "Test",
            legacy: false,
        },
        data,
    )?;
    c.query_row(
        "SELECT id,digest FROM desktop_study_versions WHERE id=last_insert_rowid()",
        [],
        |r| Ok(json!({"version":r.get::<_,i64>(0)?,"digest":r.get::<_,String>(1)?,"locator":"$"})),
    )
    .map_err(db)
}

fn has(graph: &Value, from: &str, kind: &str, to: &str) -> bool {
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["from"] == from && e["to"] == to && e["kind"] == kind)
}

fn joint() -> Value {
    json!({"question":"Urban sites","papers":[{"title":"Cooling","identifiers":["https://doi.org/10.1234/ABC"]},
         {"title":"Cooling","identifiers":["https://doi.org/10.1234/XYZ"]}],
         "datasets":[{"title":"Sites","eligibility":"metadata_only","related_papers":[2]},
           {"title":"Field log","eligibility":"exploratory","declared_repository_matches":[1]}]})
}

#[test]
fn checked_edges_trace_metrics_hypotheses_and_disagreements() -> Result<(), String> {
    let c = test_connection();
    let study = create(&c, "P", 1, "Temperature")?;
    let mut input = add(&c, study, "discovery", "search", joint())?;
    input["locator"] = json!("datasets[1]");
    let mut metric = add(
        &c,
        study,
        "analysis",
        "analysis",
        json!({
            "recipe":{"name":"Cooling","script":"compute.py","script_sha256":"a".repeat(64)},
            "receipt":{"status":"succeeded","metrics":{"delta":0},"unit":"°C",
                "input_sha256":"b".repeat(64),"script_sha256":"a".repeat(64)},
            "evidence":[input]
        }),
    )?;
    metric["locator"] = json!("receipt.metrics.delta");
    let h = add(
        &c,
        study,
        "hypothesis",
        "proposal",
        json!({
            "phenomenon":"Heat", "explanations":[{"explanation":"Shade","prediction":"Cooler"}]
        }),
    )?;
    let mut plan = add(
        &c,
        study,
        "validation",
        "plan",
        json!({"evidence":[metric,h]}),
    )?;
    plan["locator"] = json!("rule");
    add(
        &c,
        study,
        "observation",
        "result",
        json!({
            "summary":"First interval","evidence":[plan,metric]
        }),
    )?;
    add(
        &c,
        study,
        "literature",
        "read",
        json!({
            "sources":[{"id":7,"title":"Cooling","urls":["https://doi.org/10.1234/abc"]},{"id":8,"title":"Cooling"}],
            "evidence":{"claims":[{"text":"Shade reduces temperature", "evidence":[
                {"source_id":7,"relation":"supports","quote":"Cooler"},
                {"source_id":8,"relation":"contradicts","quote":"No change"},
                {"source_id":7,"relation":"supports","quote":"unmatched quote"}]}]},
            "assessment":{"claims":[{"matched_entries":[0,1],"supporting_source_ids":[7],"contrary_source_ids":[8],
              "truncated_source_ids":[],"missing_source_ids":[]}]}
        }),
    )?;
    let g = snapshot(&c, "P", 1, None)?;
    for (from, kind, to) in [
        ("v2:$", "uses", "v2:recipe"),
        ("v2:$", "measured", "v2:receipt.metrics.delta"),
        ("v2:$", "basis", "v1:datasets[1]"),
        ("v1:datasets[0]", "repository", "v1:papers[1]"),
        ("v1:datasets[1]", "declared", "v1:datasets[0]"),
        ("v3:$", "proposes", "v3:explanations[0]"),
        ("v4:$", "basis", "v3:$"),
        ("v4:$", "basis", "v2:receipt.metrics.delta"),
        ("v5:$", "basis", "v4:$"),
        ("v5:$", "basis", "v2:receipt.metrics.delta"),
        ("v6:sources[7]", "supports", "v6:evidence.claims[0]"),
        ("v6:sources[8]", "contradicts", "v6:evidence.claims[0]"),
        ("v1:papers[0]", "identifier", "v6:sources[7]"),
    ] {
        assert!(has(&g, from, kind, to), "{from} → {to}");
    }
    assert_eq!(g["nodes"]["v2:receipt.metrics.delta"]["detail"], "0 °C");
    assert!(!has(&g, "v1:papers[1]", "identifier", "v6:sources[7]"));
    assert_ne!(g["nodes"]["v6:evidence.claims[0]"]["warning"], "");
    assert!(!g.to_string().contains("unmatched quote"));
    Ok(())
}

#[test]
fn corrections_recheck_only_their_paper_and_wrong_digests_cannot_link() -> Result<(), String> {
    let c = test_connection();
    let study = create(&c, "P", 1, "Temperature")?;
    let mut link = add(&c, study, "discovery", "search", joint())?;
    link["digest"] = json!("f".repeat(64));
    add(
        &c,
        study,
        "analysis",
        "bad",
        json!({"evidence":[link],"recipe":{"script_sha256":"b".repeat(64)},
        "receipt":{"status":"succeeded","metrics":{"bad_metric":45},"script_sha256":"c".repeat(64)}}),
    )?;
    validation::apply(
        &c,
        "P",
        1,
        study,
        validation::Action::Notice {
            target: 1,
            source_id: Some(1),
            state: "corrected".into(),
            source: "journal".into(),
            reason: "change".into(),
        },
    )?;
    let g = snapshot(&c, "P", 1, None)?;
    assert!(!has(&g, "v2:$", "basis", "v1:$"));
    assert_eq!(g["unresolved"], 1);
    assert!(!g.to_string().contains("bad_metric"));
    assert!(has(&g, "v3:$", "flags", "v1:papers[0]"));
    assert_ne!(g["nodes"]["v1:papers[0]"]["warning"], "");
    assert_eq!(g["nodes"]["v1:papers[1]"]["warning"], "");
    assert_eq!(g["nodes"]["v1:datasets[0]"]["warning"], "");
    c.execute("UPDATE desktop_study_versions SET body='{}' WHERE id=1", [])
        .map_err(db)?;
    let damaged = snapshot(&c, "P", 1, None)?;
    assert!(damaged["nodes"]["v1:$"].is_null());
    assert_eq!(damaged["hidden"], 1);
    assert!(!has(&damaged, "v3:$", "flags", "v1:papers[0]"));
    Ok(())
}

#[test]
fn manual_links_are_version_bound_and_never_evidence() -> Result<(), String> {
    let c = test_connection();
    let study = create(&c, "P", 1, "Temperature")?;
    add(&c, study, "discovery", "search", joint())?;
    let g = snapshot(&c, "P", 1, None)?;
    let request = |data: &Value, action: &str| {
        let mut r = json!({"action":action,"study":study,"revision":data["revision"],
            "from":"v1:papers[0]","to":"v1:datasets[0]"});
        if action == "link" {
            r["note"] = json!("check sites")
        }
        run(&c, "P", 1, serde_json::from_value(r).unwrap())
    };
    let linked = request(&g, "link")?;
    assert!(has(&linked, "v1:papers[0]", "manual", "v1:datasets[0]"));
    assert_eq!(snapshot(&c, "P", 1, None)?, linked);
    assert!(request(&g, "unlink").is_err());
    assert!(!snapshot(&c, "B", 1, None)?
        .to_string()
        .contains("check sites"));
    assert!(!has(
        &request(&linked, "unlink")?,
        "v1:papers[0]",
        "manual",
        "v1:datasets[0]"
    ));
    let linked = request(&g, "link")?;
    assert_eq!(read(&c, "P", 1, None, true)?.versions.len(), 1);
    create(&c, "P", 1, "Other")?;
    assert!(request(&linked, "unlink").is_err());
    assert!(snapshot(&c, "P", 1, None)?["nodes"]
        .as_object()
        .unwrap()
        .is_empty());
    select(&c, "P", 1, study)?;
    c.execute("UPDATE desktop_graph_links SET note='forged'", [])
        .map_err(db)?;
    assert!(!snapshot(&c, "P", 1, None)?.to_string().contains("forged"));
    Ok(())
}

#[test]
fn a_new_page_boundary_does_not_orphan_a_manual_relation() -> Result<(), String> {
    let c = test_connection();
    let study = create(&c, "P", 1, "Temperature")?;
    for i in 1..=120 {
        add(
            &c,
            study,
            "hypothesis",
            &format!("site-{i}"),
            json!({"phenomenon":format!("Park {i}")}),
        )?;
    }
    let g = snapshot(&c, "P", 1, None)?;
    let request = |data: &Value, action: &str| {
        let mut r = json!({"action":action,"study":study,"revision":data["revision"],
            "from":"v1:$","to":"v120:$","before":data["before"]});
        if action == "link" {
            r["note"] = json!("Compare sites");
        }
        run(&c, "P", 1, serde_json::from_value(r).unwrap())
    };
    request(&g, "link")?;
    add(
        &c,
        study,
        "hypothesis",
        "new",
        json!({"phenomenon":"More data"}),
    )?;
    let latest = snapshot(&c, "P", 1, None)?;
    assert!(latest["nodes"]["v1:$"].is_null());
    assert_eq!(latest["outside"], json!([[1, 120]]));
    assert!(!latest.to_string().contains("Compare sites"));
    let both = snapshot(&c, "P", 1, Some(121))?;
    assert!(has(&both, "v1:$", "manual", "v120:$"));
    request(&both, "unlink")?;
    assert_eq!(snapshot(&c, "P", 1, None)?["outside"], json!([]));
    Ok(())
}
