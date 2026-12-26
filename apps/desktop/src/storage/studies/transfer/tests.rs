use super::*;

fn setup() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../sql/studies.sql"))
        .unwrap();
    ensure(&db).unwrap();
    let draft:manuscripts::Draft=serde_json::from_value(json!({"title":"Survey","sections":[{"heading":"Intro","text":"First","citations":[],"displays":[]}]})).unwrap();
    let body = draft.encode().unwrap();
    db.execute(
        "INSERT INTO desktop_manuscripts(project,revision,body,digest) VALUES('P',1,?1,?2)",
        params![body, manuscripts::hash(&body)],
    )
    .unwrap();
    db.execute_batch("CREATE TABLE research_journal_entries(project TEXT,created_at TEXT,body TEXT);
        INSERT INTO research_journal_entries VALUES('Other','1','{}'),('P','2','{\"kind\":\"question\",\"text\":\"How?\"}');
        CREATE TABLE desktop_notebooks(project TEXT,session INTEGER,language TEXT,body TEXT);
        INSERT INTO desktop_notebooks VALUES('P',1,'python','{\"host\":\"private-machine\",\"cells\":[{\"code\":\"print(42)\",\"output\":{\"text\":\"stdout\"}}]}');").unwrap();
    db
}

#[test]
fn transfers_restore_without_overwriting_and_exclude_connection_details() {
    let conn = setup();
    let bundle = pack(&conn, "P", 1, false, Mode::Project, vec![]).unwrap();
    let file = serde_json::to_string(&bundle).unwrap();
    assert!(!file.contains("print(42)") && file.contains("How?"));
    assert!(inspect(&file.replace("Survey", "Changed")).is_err());
    let bundle = pack(&conn, "P", 1, true, Mode::Project, vec![]).unwrap();
    let file = serde_json::to_string(&bundle).unwrap();
    assert!(!file.contains("private-machine") && file.contains("print(42)"));
    let verified = inspect(&file).unwrap();
    restore(&conn, "New", &verified.payload).unwrap();
    restore(&conn, "New", &verified.payload).unwrap();
    assert_eq!(manuscripts::latest(&conn, "New").unwrap(), 1);
    assert_eq!(records(&conn, "New").unwrap().len(), 2);
    let body = manuscripts::load(&conn, "New", 1)
        .unwrap()
        .0
        .encode()
        .unwrap()
        .replace("First", "Different");
    conn.execute(
        "UPDATE desktop_manuscripts SET body=?1,digest=?2 WHERE project='New'",
        params![body, manuscripts::hash(&body)],
    )
    .unwrap();
    assert!(restore(&conn, "New", &verified.payload).is_err());
}

#[test]
fn multiline_study_names_can_travel_and_changed_imports_never_write() {
    let mut c = setup();
    let study = create(&c, "P", 1, "Line one\nLine two").unwrap();
    append_to(
        &c,
        study,
        Observation {
            project: "P",
            session: 1,
            kind: "literature",
            origin: "topic",
            title: "Topic",
            legacy: false,
        },
        json!({"question":"Line one\nLine two","sources":[]}),
    )
    .unwrap();
    let bundle = pack(&c, "P", 1, false, Mode::Project, vec![]).unwrap();
    assert!(bundle
        .payload
        .records
        .iter()
        .any(|v| v.title.contains("Line one Line two")));
    let file = encode(&bundle).unwrap();
    let tx = c.transaction().unwrap();
    assert!(execute(
        &tx,
        "New",
        2,
        Request::Import {
            file,
            digest: "different".into()
        }
    )
    .is_err());
    assert_eq!(manuscripts::latest(&tx, "New").unwrap(), 0);
    let mut bad = bundle.payload;
    bad.reviews.push(Review {
        digest: "a".repeat(64),
        revision: 1,
        reviewer: "user".into(),
        decision: "accept".into(),
        reason: "read".into(),
    });
    assert!(restore(&tx, "New", &bad).is_err());
    drop(tx);
    assert_eq!(manuscripts::latest(&c, "New").unwrap(), 0);
}

#[test]
fn textual_attachments_are_explicit_and_cannot_change_the_package_scope() {
    let c = setup();
    let attachment = || Record {
        kind: "attachment".into(),
        title: "metrics.tsv".into(),
        content: "site\tcount\nA\t3".into(),
    };
    let bundle = pack(&c, "P", 1, false, Mode::Project, vec![attachment()]).unwrap();
    let file = encode(&bundle).unwrap();
    assert!(file.contains("metrics.tsv"));
    assert!(inspect(&file.replace("metrics.tsv", "edited.txt")).is_err());
    let manuscript = pack(&c, "P", 1, true, Mode::Manuscript, vec![attachment()]).unwrap();
    assert!(manuscript.payload.records.is_empty());
    let mut forged = attachment();
    forged.kind = "study".into();
    assert!(pack(&c, "P", 1, false, Mode::Project, vec![forged]).is_err());
}

#[test]
fn binaries_require_a_manifest_and_explicit_selection_on_each_export() {
    let c = setup();
    let original = || Record {
        kind: "artifact".into(),
        title: hash("abcd"),
        content: "YWJjZA==".into(),
    };
    let receipt = Record {
        kind: "study".into(),
        title: "analysis".into(),
        content: json!({
            "version":3,"sha256":hash("receipt"),
            "artifacts":[{"name":"winter.png","sha256":hash("abcd")}]
        })
        .to_string(),
    };
    put(&c, "P", "record", &receipt).unwrap();
    let text = Record {
        kind: "attachment".into(),
        title: "note.txt".into(),
        content: "Share with project".into(),
    };
    let mut package = pack(&c, "P", 1, false, Mode::Project, vec![text, original()]).unwrap();
    let approved = inspect(&encode(&package).unwrap()).unwrap();
    restore(&c, "Copy", &approved.payload).unwrap();
    restore(&c, "Copy", &approved.payload).unwrap();
    let copy = pack(&c, "Copy", 1, false, Mode::Project, vec![]).unwrap();
    assert!(copy.payload.records.iter().any(|r| r.kind == "attachment"));
    assert!(!copy.payload.records.iter().any(|r| r.kind == "artifact"));
    assert_eq!(json!(copy.payload.artifacts)[0]["bytes"], Value::Null);
    let explicit = pack(&c, "Copy", 1, false, Mode::Project, vec![original()]).unwrap();
    assert_eq!(json!(explicit.payload.artifacts)[0]["bytes"], 4);

    // Even a consistent outer checksum may not hide an attached original.
    package.payload.artifacts.clear();
    package.digest = hash(&encode(&package.payload).unwrap());
    assert!(inspect(&encode(&package).unwrap()).is_err());

    // A legacy package can still show references, without claiming to include bytes.
    package.payload.records.retain(|r| r.kind != "artifact");
    package.digest = hash(&encode(&package.payload).unwrap());
    let file = encode(&package).unwrap();
    let ResultData::View(info) = execute(&c, "Copy", 1, Request::Inspect { file }).unwrap() else {
        panic!("missing preview");
    };
    assert_eq!(info["digest"], package.digest);
    assert_eq!(info["artifacts"][0]["name"], "winter.png");
    assert!(info["artifacts"][0]["bytes"].is_null());
}

#[test]
fn handoff_keeps_the_entire_search_checklist_even_when_one_facet_has_no_hits() {
    let c = setup();
    let study = create(&c, "P", 1, "Survey").unwrap();
    let facets = json!([
        {"question":"A","source_ids":[1],"pending_indexes":0,"failed_indexes":0,"more_pages":false},
        {"question":"B","source_ids":[],"pending_indexes":0,"failed_indexes":1,"more_pages":true},
        {"question":"C","source_ids":[],"pending_indexes":0,"failed_indexes":0,"more_pages":false}
    ]);
    append_to(&c,study,Observation{project:"P",session:1,kind:"literature",origin:"review",title:"Example",legacy:false},
        json!({"sources":[{"id":1,"title":"A","urls":["https://doi.org/10.1234/paper"]}],"evidence":{"facets":facets}})).unwrap();
    let read =
        |revision| serde_json::from_value(json!({"action":"read","revision":revision})).unwrap();
    let source = manuscripts::execute(&c, "P", 1, read(1)).unwrap()["sources"][0].clone();
    let save = serde_json::from_value(
        json!({"action":"save","revision":1,"draft":{"title":"Survey","sections":[
        {"heading":"Results","text":"Pilot","citations":[source],"displays":[]}]}}),
    )
    .unwrap();
    manuscripts::execute(&c, "P", 1, save).unwrap();
    for mode in [Mode::Manuscript, Mode::Project] {
        let full = mode == Mode::Project;
        let file = encode(&pack(&c, "P", 1, false, mode, vec![]).unwrap()).unwrap();
        let payload = inspect(&file).unwrap().payload;
        if full {
            let record = payload.records.iter().find(|r| r.kind == "study").unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&record.content).unwrap()["facets"],
                facets
            );
        }
        restore(&c, "Copy", &payload).unwrap();
        let restored = manuscripts::execute(&c, "Copy", 2, read(2)).unwrap();
        assert_eq!(
            restored["current"]["draft"]["checklists"][0]["facets"],
            facets
        );
    }
}

#[test]
fn review_return_requires_an_exact_revision_and_never_contains_the_paper() {
    let conn = setup();
    let payload = pack(&conn, "P", 1, false, Mode::Project, vec![])
        .unwrap()
        .payload;
    restore(&conn, "Copy", &payload).unwrap();
    let review = Review {
        digest: payload.papers[0].digest.clone(),
        revision: 1,
        reviewer: "Ada".into(),
        decision: "revise".into(),
        reason: "Check table".into(),
    };
    add_review(&conn, "Copy", &review).unwrap();
    let back = pack(&conn, "Copy", 1, false, Mode::Reviews, vec![]).unwrap();
    let file = serde_json::to_string(&back).unwrap();
    assert!(!file.contains("Survey") && !file.contains("How?"));
    assert!(restore(&conn, "Missing", &back.payload).is_err());
    restore(&conn, "P", &back.payload).unwrap();
    restore(&conn, "P", &back.payload).unwrap();
    assert_eq!(reviews(&conn, "P").unwrap().len(), 1);
    let mut wrong = review;
    wrong.digest = "9".repeat(64);
    assert!(add_review(&conn, "P", &wrong).is_err());
}
