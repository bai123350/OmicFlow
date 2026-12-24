use super::*;

fn db_for_tests() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    c
}

fn add(c: &Connection, s: i64, kind: &str, origin: &str, data: Value) -> i64 {
    append_to(
        c,
        s,
        Observation {
            project: "A",
            session: 1,
            kind,
            origin,
            title: "topic",
            legacy: false,
        },
        data,
    )
    .unwrap();
    c.last_insert_rowid()
}

fn discovery(c: &Connection, s: i64, origin: &str) -> i64 {
    add(
        c,
        s,
        "discovery",
        origin,
        json!({"question":"Study","papers":[
        {"title":"Study","identifiers":["https://doi.org/10.1234/ABC"],"sources":[
            {"database":"Crossref","lane":"main"},
            {"database":"PubMed","lane":"counter","abstract":{"text":"Study results: 12.5 mg per day."}}]},
        {"title":"Unseen","identifiers":["https://doi.org/10.1234/other"],"sources":[{"database":"Crossref"}]}
        ],"datasets":[{"title":"This is not a paper."}]}),
    )
}

fn read(c: &Connection, req: Value) -> Result<Value, String> {
    run(
        c,
        "A",
        1,
        serde_json::from_value(req).map_err(|e| e.to_string())?,
    )
}

fn cycle(s: i64, revision: i64, v: i64) -> Value {
    json!({"action":"create","study":s,"revision":revision,"versions":[v],"include":"Study\nresults","exclude":"simulation"})
}

#[test]
fn incremental_reopen_preserves_sources_decisions_and_earlier_criteria() {
    let mut c = db_for_tests();
    let (s, r) = fixture(&c);
    let page = read(&c, json!({"action":"read"})).unwrap();
    let old_id = &page["current"]["rows"][0]["id"];
    assert_eq!(page["current"]["rows"][0]["decision"], "include");
    let next = discovery(&c, s, "joint");
    let extend = json!({"action":"extend","study":s,"round":r,"revision":page["revision"],"versions":[next]});
    let page = read(&c, extend.clone()).unwrap();
    assert!(read(&c, extend).is_err());
    let rows = page["current"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], *old_id);
    assert_eq!(rows[0]["sources"].as_array().unwrap().len(), 3);
    assert_eq!(rows[0]["suggestion"], "include");
    assert_eq!(rows[1]["suggestion"], "review");
    assert_eq!(rows[1]["decision"], "pending");
    let ids = json!([old_id, rows[1]["id"]]);
    let decide = |revision: &Value| json!({"action":"decide","study":s,"round":r,"revision":revision,"ids":ids,"decision":"exclude","reason":"different condition"});
    let pause = |rev: &Value, paused: bool| json!({"action":"pause","study":s,"round":r,"revision":rev,"paused":paused});
    let paused = read(&c, pause(&page["revision"], true)).unwrap();
    assert!(read(&c, decide(&paused["revision"])).is_err());
    let resumed = read(&c, pause(&paused["revision"], false)).unwrap();
    let latest = read(&c, decide(&resumed["revision"])).unwrap();
    assert_eq!(
        latest["current"]["rows"][0]["history"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(marked(&c, "A", 1, s, r).unwrap().is_empty());
    let mut change = cycle(s, latest["revision"].as_i64().unwrap(), next);
    change["include"] = json!("new term");
    let new = read(&c, change).unwrap();
    assert_eq!(new["current"]["rows"][0]["decision"], "pending");
    assert!(read(&c, decide(&new["revision"])).is_err());
    assert_eq!(
        read(&c, json!({"action":"read","round":r})).unwrap()["current"]["rows"][0]["decision"],
        "exclude"
    );
    let other = create(&c, "A", 1, "Other").unwrap();
    assert!(marked(&c, "A", 1, s, r).is_err());
    assert!(read(&c, cycle(other, 0, next)).is_err());
    let tx = c.transaction().unwrap();
    tx.execute("DELETE FROM desktop_studies WHERE id=?1", [s])
        .unwrap();
    assert_eq!(
        tx.query_row("SELECT count(*) FROM desktop_screen_rounds", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn screening_rejects_swapped_versions_invalid_decisions_and_stale_evidence() {
    let c = db_for_tests();
    let (s, r) = fixture(&c);
    let valid = marked(&c, "A", 1, s, r).unwrap();
    let paper = &valid[0].0;
    let source = &paper.sources[0];
    assert_eq!(source.page, Some(3));
    assert!(!valid[0].1);
    assert!(marked(&c, "B", 1, s, r).is_err());
    let page = read(&c, json!({"action":"read"})).unwrap();
    let req = |decision: &str, ids: Value| json!({"action":"decide","study":s,"round":r,"revision":page["revision"],"decision":decision,"ids":ids,"reason":"checked"});
    assert!(read(&c, req("include", json!([paper.id, "wrong"]))).is_err());
    assert!(read(&c, req("invented", json!([paper.id]))).is_err());
    validation::apply(
        &c,
        "A",
        1,
        s,
        validation::Action::Notice {
            target: source.version,
            source_id: Some(1),
            state: "withdrawn".into(),
            source: "source".into(),
            reason: "withdrawn".into(),
        },
    )
    .unwrap();
    assert!(marked(&c, "A", 1, s, r).unwrap()[0].1);
    assert!(read(&c, req("include", json!([paper.id]))).is_err());
    c.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE id=?1",
        [source.version],
    )
    .unwrap();
    assert!(marked(&c, "A", 1, s, r).is_err());
}

#[test]
fn supplemental_bridge_must_not_hide_a_reviewed_paper() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let doi = "https://doi.org/10.1234/key";
    let pmid = "https://pubmed.ncbi.nlm.nih.gov/201/";
    let v = add(
        &c,
        s,
        "discovery",
        "search",
        json!({"papers":[
        {"title":"First","identifiers":[doi]}, {"title":"Second","identifiers":[pmid]}]}),
    );
    let start = read(&c, cycle(s, 0, v)).unwrap();
    let second = &start["current"]["rows"][1]["id"];
    read(&c,json!({"action":"decide","study":s,"revision":1,"round":1,"ids":[second],"decision":"include","reason":"retained"})).unwrap();
    let bridge = add(
        &c,
        s,
        "discovery",
        "linked",
        json!({"papers":[{"title":"Both","identifiers":[pmid,doi]}]}),
    );
    let append = read(
        &c,
        json!({"action":"extend","study":s,"round":1,"revision":2,"versions":[bridge]}),
    );
    assert!(append.is_err());
    let batch = marked(&c, "A", 1, s, 1).unwrap();
    assert_eq!(batch[0].0.id, second.as_str().unwrap());
    let merged=read(&c,json!({"action":"create","study":s,"revision":2,"include":"First","exclude":"","versions":[v,bridge]})).unwrap();
    assert_eq!(merged["current"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(merged["current"]["rows"][0]["decision"], "pending");
}

#[test]
fn ten_papers_reopen_with_complete_counts_and_distinct_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("screen.sqlite");
    let c = Connection::open(&path).unwrap();
    c.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    let s = create(&c, "A", 1, "Urban study").unwrap();
    let mut papers = Vec::new();
    for i in 0..10 {
        papers.push(json!({"title":"Identical title","identifiers":[format!("https://doi.org/10.1234/p{i}")],
            "sources":[{"database":"PubMed","abstract":{"text":"Study results in the city."}}]}));
    }
    let v = add(&c, s, "discovery", "x", json!({"papers":papers}));
    let start = read(&c, cycle(s, 0, v)).unwrap();
    let ids: Vec<_> = start["current"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert_eq!(ids.len(), 10);
    for (seq, (decision, range)) in [("include", 0..4), ("exclude", 4..7), ("review", 7..9)]
        .into_iter()
        .enumerate()
    {
        read(
            &c,
            json!({"action":"decide","study":s,"round":1,"revision":seq+1,
            "ids":ids[range],"decision":decision,"reason":"read original"}),
        )
        .unwrap();
    }
    read(
        &c,
        json!({"action":"pause","study":s,"round":1,"revision":4,"paused":true}),
    )
    .unwrap();
    drop(c);
    let conn = Connection::open(path).unwrap();
    let page = read(&conn, json!({"action":"read"})).unwrap();
    assert_eq!(page["current"]["paused"], true);
    let rows = page["current"]["rows"].as_array().unwrap();
    let counts = ["include", "exclude", "review", "pending"]
        .map(|state| rows.iter().filter(|r| r["decision"] == state).count());
    assert_eq!(counts, [4, 3, 2, 1]);
    assert_eq!(marked(&conn, "A", 1, s, 1).unwrap().len(), 4);
}

#[test]
fn reasons_and_csv_distinguish_absent_text_and_escape_spreadsheet_commands() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "test").unwrap();
    let id = discovery(&c, s, "x");
    let page = read(&c, cycle(s, 0, id)).unwrap();
    let first = &page["current"]["rows"][0];
    assert_eq!(first["suggestion"], "include");
    assert!(first["quote"].as_str().unwrap().contains("12.5"));
    let next=read(&c,json!({"action":"decide","study":s,"round":1,"revision":page["revision"],"ids":[first["id"]],"decision":"exclude","reason":" =cmd(\"X\")"})).unwrap();
    let page = read(
        &c,
        json!({"action":"export","study":s,"round":1,"revision":next["revision"]}),
    )
    .unwrap();
    let csv = page["csv"].as_str().unwrap();
    assert!(
        csv.contains("omicflow") && csv.contains("exclude") && csv.contains("'=cmd(\"\"X\"\")")
    );
    assert!(!csv.contains("12.5"));
}
