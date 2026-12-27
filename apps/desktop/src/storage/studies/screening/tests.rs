use super::*;
mod known;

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
fn independent_screening_blinds_ballots_and_keeps_disputes_out_until_adjudication() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let v = discovery(&c, s, "joint");
    let mut start = cycle(s, 0, v);
    start["independent"] = json!(true);
    let page = read(&c, start.clone()).unwrap();
    let ballot = |row: usize, rev: i64, seat: &str, name: &str, decision: &str| {
        let r = &page["current"]["rows"][row];
        json!({"action":"assess","study":s,"revision":rev,"round":1,"ballot":{
            "id":r["id"],"pin":r["review"]["pin"],"seat":seat,"reviewer":name,
            "reason":format!("reason for {name}"),"decision":decision}})
    };
    let mut stale = ballot(0, 1, "first", "Alice", "include");
    stale["ballot"]["pin"] = json!("gone");
    assert!(read(&c, stale).is_err());
    assert!(read(&c, ballot(0, 1, "arbiter", "Alex", "exclude")).is_err());
    let first = read(&c, ballot(0, 1, "second", "Alice", "include")).unwrap();
    assert!(!first.to_string().contains("Alice"));
    assert_eq!(first["current"]["rows"][0]["review"]["votes"], json!([]));
    assert!(read(&c, ballot(0, 2, "second", "Bob", "exclude")).is_err());
    assert!(read(&c, ballot(0, 2, "first", "a LICE", "exclude")).is_err());
    assert!(read(&c,json!({"action":"decide","study":s,"round":1,"revision":2,"ids":[page["current"]["rows"][0]["id"]],
        "reason":"bypass","decision":"include"})).is_err());
    let dispute = read(&c, ballot(0, 2, "first", "Bob", "exclude")).unwrap();
    assert_eq!(dispute["current"]["rows"][0]["review"]["state"], "dispute");
    assert!(marked(&c, "A", 1, s, 1).unwrap().is_empty());
    assert!(read(&c, ballot(0, 3, "arbiter", "Alice", "include")).is_err());
    let accepted = read(&c, ballot(0, 3, "arbiter", "Carrie", "include")).unwrap();
    let review = &accepted["current"]["rows"][0]["review"];
    assert_eq!(review["votes"].as_array().unwrap().len(), 3);
    assert_eq!(review["votes"][0]["reason"], "reason for Alice");
    assert_eq!(review["votes"][2]["reason"], "reason for Carrie");
    assert_eq!(marked(&c, "A", 1, s, 1).unwrap().len(), 1);
    read(&c, ballot(1, 4, "first", "Bob", "exclude")).unwrap();
    let agreed = read(&c, ballot(1, 5, "second", "Alice", "exclude")).unwrap();
    assert_eq!(agreed["current"]["rows"][1]["decision"], "exclude");
    assert!(read(&c, ballot(1, 6, "arbiter", "Chris", "include")).is_err());
    start["revision"] = json!(6);
    start["include"] = json!("Updated");
    let next = read(&c, start).unwrap();
    assert_eq!(next["current"]["rows"][0]["decision"], "pending");
    assert!(marked(&c, "A", 1, s, 1).unwrap()[0].1);
    assert!(read(&c, ballot(1, 7, "first", "New", "include")).is_err());
}

#[test]
fn duplicate_reports_and_shared_studies_are_explicit_versioned_rulings() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let v = add(
        &c,
        s,
        "literature",
        "papers",
        json!({"sources":[
        {"id":1,"title":"A matched study","authors":["Li"],"year":2024,"urls":["https://pubmed.ncbi.nlm.nih.gov/12345/"]},
        {"id":2,"title":"A matched study!","authors":["Li"],"year":2024},
        {"id":3,"title":"A matched study","authors":["Lee"],"year":2023},
        {"id":4,"title":"A matched study preprint"}]}),
    );
    let page = read(&c, cycle(s, 0, v)).unwrap();
    let first = &page["current"];
    assert_eq!(first["identity"]["all"]["reports"], 4);
    assert_eq!(first["identity"]["candidates"][0]["score"], 100);
    let request = |i: usize, j: usize, relation: &str, revision: i64| {
        let ids = [i, j].map(|i| first["rows"][i]["id"].as_str().unwrap());
        let pins = ids.map(|id| &first["identity"]["pins"][id]);
        json!({"action":"identity","study":s,"revision":revision,"round":1,
            "pair":{"ids":ids,"pins":pins,"relation":relation,"reason":"inspected sources"}})
    };
    read(&c, request(0, 1, "same_report", 1)).unwrap();
    read(&c, request(2, 1, "different", 2)).unwrap();
    let page = read(&c, request(0, 3, "same_study", 3)).unwrap();
    assert_eq!(
        page["current"]["identity"]["all"],
        json!({"records":4,"reports":3,"studies":2})
    );
    assert!(read(&c, request(2, 3, "same_study", 4)).is_err());
    let mut stale = request(3, 0, "defer", 4);
    stale["pair"]["pins"][0] = json!("changed");
    assert!(read(&c, stale).is_err());
    let page = read(&c, request(3, 0, "defer", 4)).unwrap();
    assert_eq!(page["current"]["identity"]["all"]["studies"], 3);
    assert_eq!(
        page["current"]["identity"]["history"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(marked(&c, "A", 1, s, 1).unwrap().is_empty());
    let next = add(
        &c,
        s,
        "literature",
        "supplement",
        json!({"sources":[
        {"id":1,"title":"Supplement","urls":["https://pubmed.ncbi.nlm.nih.gov/12345/"]}]}),
    );
    let page = read(
        &c,
        json!({"action":"extend","versions":[next],"study":s,"revision":5,"round":1}),
    )
    .unwrap();
    assert_eq!(page["current"]["identity"]["history"][3]["stale"], true);
    assert_eq!(page["current"]["identity"]["all"]["reports"], 4);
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
fn supplemental_bridge_must_not_merge_manually_grouped_reports() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let doi = "https://doi.org/10.1234/report";
    let pmid = "https://pubmed.ncbi.nlm.nih.gov/201/";
    let v = add(
        &c,
        s,
        "discovery",
        "separate",
        json!({"papers":[
        {"title":"Preprint","identifiers":[doi]},{"title":"Publication","identifiers":[pmid]}]}),
    );
    let current = &read(&c, cycle(s, 0, v)).unwrap()["current"];
    let ids = [0usize, 1].map(|i| current["rows"][i]["id"].as_str().unwrap());
    let pins = ids.map(|id| &current["identity"]["pins"][id]);
    read(
        &c,
        json!({"action":"identity","study":s,"revision":1,"round":1,"pair":{
        "ids":ids,"pins":pins,"relation":"same_study","reason":"distinct reports"}}),
    )
    .unwrap();
    let bridge = add(
        &c,
        s,
        "discovery",
        "bridge",
        json!({"papers":[{"title":"Joined","identifiers":[doi,pmid]}]}),
    );
    let err = read(
        &c,
        json!({"action":"extend","study":s,"revision":2,"round":1,"versions":[bridge]}),
    )
    .unwrap_err();
    assert!(err.contains("人工复核"));
    let unchanged = read(&c, json!({"action":"read"})).unwrap();
    assert_eq!(unchanged["revision"], 2);
    assert_eq!(unchanged["current"]["versions"], json!([v]));
    assert_eq!(
        unchanged["current"]["identity"]["all"],
        json!({"records":2,"reports":2,"studies":1})
    );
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

#[test]
fn zotero_preview_rechecks_identifiers_and_never_overwrites_another_key() {
    let c = db_for_tests();
    let s = create(&c, "A", 1, "Study").unwrap();
    let v = add(
        &c,
        s,
        "discovery",
        "search",
        json!({"question":"Example","papers":[
            {"title":"Alpha","identifiers":["https://doi.org/10.1234/a","https://pubmed.ncbi.nlm.nih.gov/101/"]},
            {"title":"Beta","identifiers":["https://pubmed.ncbi.nlm.nih.gov/102/"]},
            {"title":"Gamma","identifiers":["https://doi.org/10.1234/g"]}
        ]}),
    );
    let start = read(&c, cycle(s, 0, v)).unwrap();
    let alpha = &start["current"]["rows"][0];
    let entry = |key: &str, doi: &str, pmid: &str| json!({"key":key,"doi":doi,"pmid":pmid});
    let request = |revision, entries: Value, selected: Value| json!({"action":"zotero","study":s,"revision":revision,"round":1,"entries":entries,"selected":selected});
    let a = entry("Smith-2026", "https://doi.org/10.1234/A", "");
    let b = entry("Wang2025", "", "102");
    let pairs = json!([a, b]);
    let preview = read(&c, request(1, pairs.clone(), Value::Null)).unwrap();
    assert_eq!(preview["preview"][0]["status"], "available");
    assert_eq!(preview["preview"][0]["id"], alpha["id"]);
    assert_eq!(preview["preview"][1]["status"], "available");
    assert_eq!(read(&c, json!({"action":"read"})).unwrap(), start);
    let conflicts = json!([
        a,
        entry("SMITH-2026", "", "102"),
        entry("Gamma", "10.1234/g", ""),
        entry("GammaNew", "10.1234/g", ""),
        entry("Both", "10.1234/a", "102"),
        entry("Missing", "10.1234/unknown", ""),
        entry("@bad", "", "101"),
        entry("Wrong", "10.1234/a", "103"),
        entry("omicflow0123456789abcdef01234567", "", "101"),
        entry("BadDOI", "broken", "101")
    ]);
    let result = read(&c, request(1, conflicts.clone(), Value::Null)).unwrap();
    let status: Vec<_> = result["preview"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        status,
        [
            "duplicate_key",
            "duplicate_key",
            "duplicate_paper",
            "duplicate_paper",
            "conflict_id",
            "unmatched",
            "invalid_key",
            "conflict_id",
            "invalid_key",
            "invalid_id"
        ]
    );
    assert!(read(&c, request(1, conflicts, json!([1]))).is_err());
    for selected in [json!([]), json!([0, 0]), json!([0, 99])] {
        assert!(read(&c, request(1, pairs.clone(), selected)).is_err());
    }
    let commit = request(1, pairs.clone(), json!([0]));
    let mapped = read(&c, commit.clone()).unwrap();
    assert!(read(&c, commit).is_err());
    assert_eq!(mapped["current"]["rows"][0]["zotero_key"], "Smith-2026");
    assert_eq!(mapped["current"]["rows"][0]["decision"], "pending");
    assert!(mapped["current"]["rows"][1].get("zotero_key").is_none());
    for (item, status) in [
        (a, "same"),
        (entry("Another", "", "101"), "linked"),
        (entry("Smith-2026", "", "102"), "occupied"),
    ] {
        let mut req = request(2, json!([item]), Value::Null);
        assert_eq!(
            read(&c, req.clone()).unwrap()["preview"][0]["status"],
            status
        );
        req["selected"] = json!([0]);
        assert!(read(&c, req).is_err());
    }
    let export = |action: &str| {
        read(
            &c,
            json!({"action":action,"study":s,"revision":2,"round":1}),
        )
        .unwrap()
    };
    let csl: Value = serde_json::from_str(export("export_csl")["csl"].as_str().unwrap()).unwrap();
    assert_eq!(
        csl,
        json!([{"id":export::key(alpha["id"].as_str().unwrap()),"type":"article","citation-key":"Smith-2026","title":"Alpha","DOI":"10.1234/a","PMID":"101"}])
    );
    let csv = export("export");
    assert!(csv["csv"].as_str().unwrap().contains("zotero_key"));
    assert!(csv["csv"].as_str().unwrap().contains("Smith-2026"));
    let mut unlink = json!({"action":"unlink","study":s,"revision":2,"round":1,"id":alpha["id"],"key":"Another"});
    assert!(read(&c, unlink.clone()).is_err());
    unlink["key"] = json!("Smith-2026");
    let unlinked = read(&c, unlink).unwrap();
    assert!(unlinked["current"]["rows"][0].get("zotero_key").is_none());
    assert!(read(
        &c,
        json!({"action":"export_csl","study":s,"revision":3,"round":1})
    )
    .is_err());
}

#[test]
fn zotero_revalidates_source_state_between_preview_and_save() {
    let c = db_for_tests();
    let (s, r) = fixture(&c);
    let paper = &marked(&c, "A", 1, s, r).unwrap()[0].0;
    let mut request = json!({"action":"zotero","study":s,"revision":2,"round":r,
        "entries":[{"key":"ABC","doi":"10.1234/abc","pmid":""}]});
    assert_eq!(
        read(&c, request.clone()).unwrap()["preview"][0]["status"],
        "available"
    );
    validation::apply(
        &c,
        "A",
        1,
        s,
        validation::Action::Notice {
            target: paper.sources[0].version,
            source_id: Some(1),
            state: "withdrawn".into(),
            source: "source".into(),
            reason: "withdrawn".into(),
        },
    )
    .unwrap();
    assert_eq!(
        read(&c, request.clone()).unwrap()["preview"][0]["status"],
        "blocked"
    );
    request["selected"] = json!([0]);
    assert!(read(&c, request).is_err());
}
