use super::*;

fn key() -> Key {
    Key {
        project: "sample".into(),
        session: 1,
        language: Language::Python,
    }
}

fn example() -> Book {
    Book {
        host: "research".into(),
        workdir: "/tmp/work's dir".into(),
        cells: ["x = 3", "x + 5"]
            .into_iter()
            .map(|code| Cell {
                id: uuid::Uuid::new_v4().to_string(),
                code: code.to_string(),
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

#[test]
fn editing_previous_cell_or_switching_host_drops_affected_outputs() {
    let mut book = example();
    let mut edits = book.inputs();
    edits[1].code = "x + 7".into();
    book.edit(book.host.clone(), book.workdir.clone(), edits)
        .unwrap();
    assert!(book.cells[0].output.is_some());
    assert!(book.cells[1].output.is_none());
    book.edit("new-host".into(), "/home/user".into(), book.inputs())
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
    assert!(book.edit("host".into(), "/tmp".into(), edits).is_err());
    for (host, path) in [
        ("-option", "/tmp"),
        ("host", "relative"),
        ("host", "/tmp\npwd"),
    ] {
        assert!(book.edit(host.into(), path.into(), book.inputs()).is_err());
    }
    assert!(book.edit("host".into(), "/tmp".into(), Vec::new()).is_err());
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
            let mut r = kernel::Process::start(&book, Language::R).unwrap();
            r.cell("x <- 5").await.unwrap();
            let result = r.cell("plot(1:x)\nmean(1:x)").await.unwrap();
            assert!(result.text.contains("[1] 3"));
            assert!(result.image.unwrap().starts_with("iVBORw0KGgo"));
        })
        .await;
}
