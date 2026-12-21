use super::super::super::test_connection;
use super::*;

fn setup(conn: &Connection) -> Scope<'_> {
    let study = create(conn, "P", 1, "Station records").unwrap();
    Scope::new(conn, "P", study).unwrap()
}

fn archive(scope: &Scope<'_>, history: bool) -> Value {
    serde_json::to_value(read(scope.conn, scope.project, 1, None, history).unwrap()).unwrap()
}

fn review(v: &Version, claim: Option<usize>, decision: &str) -> Value {
    json!({"kind":"review","target":v.id,"digest":v.digest,"claim":claim,
        "reviewer":"Lin","decision":decision,"reason":"Checked station log"})
}

fn submit(scope: &Scope<'_>, revision: i64, op: Value) -> Result<(), String> {
    let action = serde_json::from_value::<Change>(json!({
        "action":"validate","id":scope.study,"revision":revision,"op":op
    }))
    .unwrap();
    change(scope.conn, scope.project, 1, action)
}

fn literature() -> Value {
    let status = json!({"supporting_source_ids":[1],"matched_entries":[0],
        "missing_source_ids":[],"contrary_source_ids":[],"truncated_source_ids":[]});
    json!({
        "status":"succeeded","sources":[{"id":1,"title":"Station log"}],
        "evidence":{"sources":[{"id":1,"title":"Station log","level":"abstract",
            "text":"Rain increased. Wind decreased.","truncated":false}],
            "claims":[
                {"text":"Rain increased [1].","missing_source_ids":[],"evidence":[
                    {"source_id":1,"relation":"supports","quote":"Rain increased."}]},
                {"text":"Wind decreased [1].","missing_source_ids":[],"evidence":[
                    {"source_id":1,"relation":"supports","quote":"Wind decreased."}]}
            ]},
        "assessment":{"claims":[status,status],"uncovered":false,"unreviewed_ids":[]}
    })
}

#[test]
fn history_stays_with_the_reviewed_version_and_does_not_fill_archive_pages() {
    let conn = test_connection();
    let scope = setup(&conn);
    let v = scope.save("literature", 1, "log", literature()).unwrap();
    submit(&scope, v.id, review(&v, Some(0), "needs_evidence")).unwrap();
    let revision = archive(&scope, false)["revision"].as_i64().unwrap();
    assert!(revision > v.id);
    let accept = review(&v, Some(0), "accept");
    assert!(submit(&scope, v.id, accept.clone()).is_err());
    submit(&scope, revision, accept).unwrap();

    let current = archive(&scope, false);
    let versions = current["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0]["digest"], v.digest);
    assert_eq!(scope.load(v.id).unwrap().data, v.data);
    let entries = &versions[0]["peer"]["entries"];
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["claim"], 0);
    assert_eq!(entries[0]["reviewer"], "Lin");
    assert_eq!(entries[0]["decision"], "accept");
    assert_eq!(entries[0]["reason"], "Checked station log");
    assert_eq!(entries[0]["session"], 1);
    assert!(entries[0]["created"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    assert_eq!(entries[1]["decision"], "needs_evidence");
    submit(
        &scope,
        current["revision"].as_i64().unwrap(),
        review(&v, Some(0), "accept"),
    )
    .unwrap();
    assert_eq!(archive(&scope, false)["revision"], current["revision"]);

    let mut updated = literature();
    updated["question"] = json!("Revised question");
    let next = scope.save("literature", 1, "log", updated).unwrap();
    assert!(submit(&scope, next.id, review(&v, Some(1), "reject")).is_err());
    let history = archive(&scope, true);
    assert_eq!(history["versions"].as_array().unwrap().len(), 2);
    assert_eq!(history["versions"][0]["id"], next.id);
    assert_eq!(history["versions"][0]["peer"]["entries"], json!([]));
    assert_eq!(&history["versions"][1]["peer"]["entries"], entries);
}

#[test]
fn gaps_block_acceptance_only_for_the_affected_claim() {
    let conn = test_connection();
    let scope = setup(&conn);
    for (key, ids) in [
        ("supporting_source_ids", json!([])),
        ("missing_source_ids", json!([2])),
        ("contrary_source_ids", json!([2])),
        ("truncated_source_ids", json!([1])),
    ] {
        let mut body = literature();
        body["assessment"]["claims"][1][key] = ids;
        let v = scope.save("literature", 1, key, body).unwrap();
        assert!(
            submit(&scope, v.id, review(&v, Some(1), "accept")).is_err(),
            "{key}"
        );
        submit(&scope, v.id, review(&v, Some(0), "accept")).unwrap();
        let revision = archive(&scope, false)["revision"].as_i64().unwrap();
        submit(&scope, revision, review(&v, Some(1), "needs_evidence")).unwrap();
        let view = archive(&scope, false);
        let entries = &view["versions"][0]["peer"]["entries"];
        assert_eq!(entries[0]["claim"], 1);
        assert_eq!(entries[1]["claim"], 0);
    }
}

#[test]
fn invalid_scope_fingerprint_or_reason_and_withdrawal_prevent_new_reviews() {
    let conn = test_connection();
    let scope = setup(&conn);
    let v = scope.save("literature", 1, "log", literature()).unwrap();
    for (key, value) in [
        ("decision", json!("verified")),
        ("claim", Value::Null),
        ("claim", json!(2)),
        ("digest", json!("f".repeat(64))),
        ("reason", json!("   ")),
        ("reviewer", json!(" ")),
    ] {
        let mut op = review(&v, Some(0), "reject");
        op[key] = value;
        assert!(submit(&scope, v.id, op).is_err(), "{key}");
    }
    submit(&scope, v.id, review(&v, Some(0), "reject")).unwrap();
    let revision = archive(&scope, false)["revision"].as_i64().unwrap();
    submit(
        &scope,
        revision,
        json!({"kind":"notice","target":v.id,"state":"withdrawn",
        "source_id":1,"reason":"Instrument failure","source":"Correction"}),
    )
    .unwrap();
    let withdrawn = archive(&scope, true);
    let revision = withdrawn["revision"].as_i64().unwrap();
    assert!(submit(&scope, revision, review(&v, Some(0), "accept")).is_err());
    assert_eq!(
        withdrawn["versions"][1]["peer"]["entries"][0]["decision"],
        "reject"
    );
}

#[test]
fn damaged_opinions_are_withheld_and_damaged_targets_are_read_only() {
    let conn = test_connection();
    let scope = setup(&conn);
    let v = scope.save("literature", 1, "log", literature()).unwrap();
    submit(&scope, v.id, review(&v, Some(0), "accept")).unwrap();
    let revision = archive(&scope, false)["revision"].as_i64().unwrap();
    let damage = |id| {
        conn.execute(
            "UPDATE desktop_study_versions SET body='{}' WHERE id=?1",
            [id],
        )
        .unwrap();
    };
    damage(revision);
    let current = archive(&scope, false);
    assert_eq!(current["versions"][0]["peer"]["incomplete"], true);
    assert_eq!(current["versions"][0]["peer"]["entries"], json!([]));
    damage(v.id);
    assert!(submit(&scope, revision, review(&v, Some(1), "reject")).is_err());
    assert!(archive(&scope, false)["versions"][0].get("peer").is_none());
}

#[test]
fn a_correct_digest_does_not_authorize_review_from_another_study() {
    let conn = test_connection();
    let first = setup(&conn);
    let v = first.save("literature", 1, "log", literature()).unwrap();
    let second = setup(&conn);
    let other = second.save("literature", 1, "other", literature()).unwrap();
    assert!(submit(&second, other.id, review(&v, Some(0), "accept")).is_err());
    submit(&second, other.id, review(&other, Some(0), "accept")).unwrap();
}

#[test]
fn acceptance_requires_a_verified_analysis_receipt_and_no_claim_index() {
    let conn = test_connection();
    let scope = setup(&conn);
    let run = json!({
        "recipe":{"script_sha256":"b".repeat(64),"environment_lock":{"sha256":"e".repeat(64)}},
        "receipt":{"status":"succeeded","input_sha256":"a".repeat(64),
            "script_sha256":"b".repeat(64),"environment":{"sha256":"e".repeat(64)}}
    });
    for (key, value) in [
        ("status", json!("failed")),
        ("input_sha256", Value::Null),
        ("script_sha256", json!("d".repeat(64))),
        ("environment", json!({"sha256":"d".repeat(64)})),
    ] {
        let mut broken = run.clone();
        broken["receipt"][key] = value;
        let v = scope.save("analysis", 1, key, broken).unwrap();
        assert!(
            submit(&scope, v.id, review(&v, None, "accept")).is_err(),
            "{key}"
        );
    }
    let v = scope.save("analysis", 1, "run", run).unwrap();
    assert!(submit(&scope, v.id, review(&v, Some(0), "accept")).is_err());
    submit(&scope, v.id, review(&v, None, "accept")).unwrap();
    let view = archive(&scope, false);
    let entry = &view["versions"][0]["peer"]["entries"][0];
    assert_eq!(entry["decision"], "accept");
    assert_eq!(entry.get("claim"), Some(&Value::Null));
}
