use super::*;

fn lock(s: i64, entries: &str) -> Value {
    json!({"action":"lock_known","study":s,"revision":0,"after":0,"entries":entries})
}

fn check(s: i64, version: i64, revision: i64) -> Value {
    json!({"action":"check_known","study":s,"revision":revision,"id":1,"version":version,"round":(revision>0).then_some(1)})
}

#[test]
fn known_papers_stay_out_of_routine_reads_and_follow_verified_citations() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let set="DOI: 10.1234/Alpha\nPMID: 456\nhttps://doi.org/10.1234/c\nhttps://pubmed.ncbi.nlm.nih.gov/78/\n10.1234/absent";
    let locked = read(&c, lock(s, set)).unwrap();
    assert_eq!(locked["known"][0]["count"], 5);
    assert!(read(&c, lock(s, set)).is_err());
    assert!(!read(&c, json!({"action":"read"}))
        .unwrap()
        .to_string()
        .contains("10.1234/absent"));
    assert_eq!(
        c.query_row("SELECT count(*) FROM desktop_study_versions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );

    let v = add(
        &c,
        s,
        "literature",
        "after",
        json!({"sources":[
        {"id":1,"title":"Study A","urls":["https://doi.org/10.1234/ALPHA"]},
        {"id":2,"title":"Study B","urls":["https://pubmed.ncbi.nlm.nih.gov/456/"]},
        {"id":3,"title":"Study C","urls":["https://doi.org/10.1234/c"]},
        {"id":4,"title":"Study D","urls":["https://pubmed.ncbi.nlm.nih.gov/78/"]}]}),
    );
    let result = read(&c, check(s, v, 0)).unwrap();
    assert_eq!(result["found"], 4);
    assert!(result["included"].is_null() && result["cited"].is_null());
    assert_eq!(result["rows"][0]["first"], "unscreened");
    assert_eq!(result["rows"][4]["first"], "not_found");
    let result = read(&c, cycle(s, 0, v)).unwrap();
    let papers = result["current"]["rows"].as_array().unwrap();
    read(
        &c,
        json!({"action":"decide","decision":"include","study":s,"revision":1,"round":1,
        "reason":"meets criteria","ids":[papers[0]["id"],papers[1]["id"],papers[2]["id"]]}),
    )
    .unwrap();
    read(
        &c,
        json!({"action":"decide","decision":"exclude","study":s,"revision":2,"round":1,
        "reason":"wrong study period","ids":[papers[3]["id"]]}),
    )
    .unwrap();
    let missing = read(&c, check(s, v, 3)).unwrap();
    assert_eq!(missing["included"], 3);
    assert!(missing["cited"].is_null());

    let source = |i: usize| {
        let item = &papers[i];
        let source = &item["sources"][0];
        json!({"label":item["title"],"url":item["urls"][0],"version":v,
            "digest":source["digest"],"kind":"literature","locator":source["locator"]})
    };
    // The manuscript picker binds the original URL, before the screening
    // resolver normalizes the DOI for matching.
    let mut first = source(0);
    first["url"] = json!("https://doi.org/10.1234/ALPHA");
    let mut forged = source(2);
    forged["digest"] = json!("f".repeat(64));
    let draft:manuscripts::Draft=serde_json::from_value(json!({"title":"Study","sections":[
        {"heading":"Results","text":"Measurement.","citations":[first,source(1),forged],"displays":[]}
    ]})).unwrap();
    let body = draft.encode().unwrap();
    c.execute(
        "INSERT INTO desktop_manuscripts(project,revision,digest,body) VALUES('A',1,?1,?2)",
        params![manuscripts::hash(&body), body],
    )
    .unwrap();
    let result = read(&c, check(s, v, 3)).unwrap();
    assert_eq!(result["total"], 5);
    assert_eq!(result["found"], 4);
    assert_eq!(result["included"], 3);
    assert_eq!(result["cited"], 2);
    assert_eq!(result["rows"][2]["first"], "uncited");
    assert_eq!(result["rows"][3]["first"], "excluded");
    assert_eq!(result["rows"][3]["reason"], "wrong study period");
    assert_eq!(result["rows"][4]["first"], "not_found");
    assert!(read(&c, check(s, v, 2)).is_err());
    assert!(read(&c, check(s + 1, v, 3)).is_err());
}

#[test]
fn known_paper_audit_rejects_revisions_and_tampering() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let prior = discovery(&c, s, "prior");
    for invalid in [
        "",
        "0",
        "PMID: 012",
        "doi:wrong",
        "https://example.com/10.1234/x",
        "10.1234/ABC\nDOI:10.1234/abc",
    ] {
        assert!(read(&c, lock(s, invalid)).is_err());
    }
    read(&c, lock(s, "10.1234/abc\n456")).unwrap();
    assert!(read(&c, check(s, prior, 0)).is_err());
    let revision = add(
        &c,
        s,
        "discovery",
        "prior",
        json!({"papers":[{"title":"Edited","identifiers":["https://doi.org/10.1234/abc"]}]}),
    );
    assert!(read(&c, check(s, revision, 0)).is_err());
    let v = add(
        &c,
        s,
        "literature",
        "new",
        json!({"sources":[{"id":1,"title":"Alias","urls":["https://doi.org/10.1234/abc","https://pubmed.ncbi.nlm.nih.gov/456/"]}]}),
    );
    let ambiguous = read(&c, check(s, v, 0)).unwrap();
    assert_eq!(ambiguous["rows"][0]["first"], "alias");
    assert_eq!(ambiguous["rows"][1]["first"], "alias");
    c.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE id=?1",
        [v],
    )
    .unwrap();
    assert!(read(&c, check(s, v, 0)).is_err());
    c.execute("UPDATE desktop_known_papers SET body='{}'", [])
        .unwrap();
    assert!(read(&c, check(s, v, 0)).is_err());
}
