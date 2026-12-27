use super::*;

fn key() -> Key {
    Key {
        project: "sample".into(),
        session: 1,
        language: Language::Python,
    }
}

fn example() -> Book {
    notebook(&["x = 3", "x + 5"])
}

pub(super) fn notebook(sources: &[&str]) -> Book {
    Book {
        host: "research".into(),
        workdir: "/tmp/work's dir".into(),
        cells: sources
            .iter()
            .map(|code| Cell {
                id: uuid::Uuid::new_v4().to_string(),
                code: code.to_string(),
                stale: false,
                output: Some(Output {
                    epoch: "old".into(),
                    count: 1,
                    ok: true,
                    text: "8".into(),
                    image: None,
                }),
            })
            .collect(),
    }
}

fn save(book: &mut Book, language: Language, edits: Vec<Input>) {
    book.edit(language, book.host.clone(), book.workdir.clone(), edits)
        .unwrap();
}

#[test]
fn edits_and_runs_propagate_transitively_without_losing_independent_results() {
    let mut db = crate::storage::test_connection();
    let mut record = load(&db, &key()).unwrap();
    record.book = notebook(&["a = 1", "b = 2", "c = a + 1", "c * 2", "b + 1"]);
    let mut edits = record.book.inputs();
    edits[0].code = "a = 5".into();
    save(&mut record.book, Language::Python, edits);
    persist(&mut db, &key(), &mut record).unwrap();
    let book = load(&db, &key()).unwrap().book;
    let expected = [true, false, true, true, false];
    assert_eq!(
        book.cells.iter().map(|c| c.stale).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        book.cells
            .iter()
            .map(|c| c.output.is_none())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(dependencies::ready(Language::Python, &book.cells, 2, Some("old")).is_err());
    assert!(dependencies::ready(Language::Python, &book.cells, 4, Some("old")).is_ok());
    assert!(dependencies::ready(Language::Python, &book.cells, 4, Some("new")).is_err());
    assert!(dependencies::ready(Language::Python, &book.cells, 4, None).is_err());

    let mut r = notebook(&["a <- 1", "b = 2", "c <- a + 1", "c * 2", "b + 1"]);
    r.running(Language::R, r.cells[0].id.clone());
    assert_eq!(
        r.cells.iter().map(|c| c.stale).collect::<Vec<_>>(),
        expected
    );
    r.cells[1].output.as_mut().unwrap().ok = false;
    assert!(dependencies::ready(Language::R, &r.cells, 4, Some("old")).is_err());
}

#[test]
fn changing_or_removing_a_definition_keeps_old_readers_stale() {
    for delete in [true, false] {
        let mut book = notebook(&["x = 2", "y = 10", "x + 1"]);
        let mut edits = book.inputs();
        if delete {
            edits.remove(0);
        } else {
            edits[0].code = "z = 2".into();
        }
        save(&mut book, Language::Python, edits);
        assert!(book
            .cells
            .iter()
            .find(|c| c.code == "y = 10")
            .unwrap()
            .output
            .is_some());
        assert!(book.cells.last().unwrap().stale);
    }
}

#[test]
fn dynamic_sources_redefinitions_and_mutations_invalidate_the_suffix() {
    for (language, code) in [
        (Language::Python, "eval(source)"),
        (Language::Python, "b = unresolved"),
        (Language::Python, "a = 20"),
        (Language::Python, "a[0] = 1"),
        (Language::Python, "a += 1"),
        (Language::R, "assign('b', 1)"),
        (Language::R, "a <<- 10"),
    ] {
        let mut book = notebook(&["a = 1", "b = 2", code, "c = 3"]);
        let deps = dependencies::graph(language, &book.cells);
        assert!(deps[2].conservative && deps[3].conservative, "{code}");
        book.running(language, book.cells[0].id.clone());
        assert_eq!(
            book.cells.iter().map(|c| c.stale).collect::<Vec<_>>(),
            [true, false, true, true]
        );
    }
}

#[test]
fn legacy_cells_can_still_be_reopened() {
    let cell: Cell = serde_json::from_str(r#"{"id":"a","code":"x = 1","output":null}"#).unwrap();
    assert!(!cell.stale);
}

#[test]
fn editing_previous_cell_or_switching_host_drops_affected_outputs() {
    let mut book = example();
    let mut edits = book.inputs();
    edits[1].code = "x + 7".into();
    save(&mut book, Language::Python, edits);
    assert!(book.cells[0].output.is_some());
    assert!(book.cells[1].output.is_none());
    book.edit(
        Language::Python,
        "new-host".into(),
        "/home/user".into(),
        book.inputs(),
    )
    .unwrap();
    assert!(book.cells.iter().all(|cell| cell.output.is_none()));
}

#[test]
fn execution_requires_a_current_enrollment_and_explicit_directory() {
    let routes = Dispatcher::default();
    let mut book = example();
    assert!(book.target(&routes).is_err());
    routes
        .subscriptions
        .lock()
        .unwrap()
        .insert(1, (book.host.clone(), "helper".into()));
    book.target(&routes).unwrap();
    book.workdir.clear();
    assert!(book.target(&routes).is_err());
    book.workdir = "/tmp".into();
    routes.subscriptions.lock().unwrap().clear();
    assert!(book.target(&routes).is_err());
}

#[test]
fn malformed_cells_and_targets_are_rejected() {
    let mut book = example();
    let mut edits = book.inputs();
    edits[0].id = edits[1].id.clone();
    assert!(book
        .edit(Language::Python, "host".into(), "/tmp".into(), edits)
        .is_err());
    for (host, path) in [
        ("-option", "/tmp"),
        ("host", "relative"),
        ("host", "/tmp\npwd"),
    ] {
        assert!(book
            .edit(Language::Python, host.into(), path.into(), book.inputs())
            .is_err());
    }
    assert!(book
        .edit(Language::Python, "host".into(), "/tmp".into(), Vec::new())
        .is_err());
    assert!(serde_json::from_str::<Input>(r#"{"id":"abc","code":"x","output":{}}"#).is_err());
}

#[test]
fn stale_writes_and_cross_scope_reads_fail_closed() {
    let mut db = crate::storage::test_connection();
    let scope = key();
    let mut first = load(&db, &scope).unwrap();
    let mut stale = load(&db, &scope).unwrap();
    first.book = example();
    persist(&mut db, &scope, &mut first).unwrap();
    assert!(persist(&mut db, &scope, &mut stale).is_err());
    assert_eq!(load(&db, &scope).unwrap().book.cells[0].code, "x = 3");
    assert_eq!(
        load(
            &db,
            &Key {
                language: Language::R,
                ..key()
            }
        )
        .unwrap()
        .revision,
        0
    );
    assert_eq!(
        load(
            &db,
            &Key {
                project: "other".into(),
                ..key()
            }
        )
        .unwrap()
        .revision,
        0
    );
    assert!(load(
        &db,
        &Key {
            session: 7,
            ..key()
        }
    )
    .is_err());
}

#[test]
fn rejects_corrupt_or_overlong_protocol_frames() {
    let frame = kernel::decode(b"NB1\tok\t34\t780a\t\n").unwrap();
    assert_eq!(frame.text, "4");
    assert_eq!(frame.variables, "x\n");
    for invalid in [
        b"NB1\tok\t0\t\t\n".as_slice(),
        b"NB1\tok\t00\t\tff\n",
        b"NB1\tok\t00\t\t",
        b"extra\tok\t\t\t\n",
    ] {
        assert!(kernel::decode(invalid).is_err());
    }
    let long = format!("NB1\tok\t{}\t\t\n", "00".repeat(65537));
    assert!(kernel::decode(long.as_bytes()).is_err());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires KAGENT_TEST_WSL_DISTRO with Python 3, Rscript and PNG"]
async fn linux_fixture_runs_persistent_kernels_and_captures_plots() {
    let distro = std::env::var("KAGENT_TEST_WSL_DISTRO").unwrap();
    ssh::TEST_WSL
        .scope(distro, async {
            let mut book = example();
            book.workdir = "/tmp".into();
            let mut py = kernel::Process::start(&book, Language::Python).unwrap();
            py.cell("x = 11").await.unwrap();
            assert!(!py.cell("1/0").await.unwrap().ok);
            assert_eq!(py.cell("x + 1").await.unwrap().text, "12\n");
            let mut isolated = kernel::Process::start(&book, Language::Python).unwrap();
            assert!(!isolated.cell("x").await.unwrap().ok);
            let mut replay_book = notebook(&["x + 1", "print(2)"]);
            replay_book.workdir = "/tmp".into();
            let report = replay::run(
                &replay_book,
                Language::Python,
                0.,
                &models::CredentialSnapshot::read(),
                None,
            )
            .await
            .unwrap();
            assert_eq!(report["rows"][0]["error"], "NameError");
            assert_eq!(report["rows"][1]["state"], "blocked");
            assert_eq!(py.cell("x").await.unwrap().text, "11\n");
            let mut r = kernel::Process::start(&book, Language::R).unwrap();
            r.cell("x <- 5").await.unwrap();
            let result = r.cell("plot(1:x)\nmean(1:x)").await.unwrap();
            assert!(result.text.contains("[1] 3"));
            assert!(result.image.unwrap().starts_with("iVBORw0KGgo"));
        })
        .await;
}
