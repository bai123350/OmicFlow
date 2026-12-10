use super::*;
use tempfile::tempdir;

#[test]
fn create_and_open_survive_a_restart_without_adding_files_to_projects() {
    let temp = tempdir().unwrap();
    let app = temp.path().join("app");
    let parent = temp.path().to_str().unwrap();
    let store = ProjectStore::new(app.clone());
    let created = store.register(parent, Some("论文 项目")).unwrap();
    let second = store.register(parent, Some("研究笔记")).unwrap();
    assert_eq!(created.name, "论文 项目");
    assert!(Path::new(&created.path).is_dir());
    assert!(fs::read_dir(&created.path).unwrap().next().is_none());
    #[cfg(windows)]
    assert!(kagent_core::agent::research::valid_local_research_path(
        &created.path
    ));
    assert_eq!(store.register(&created.path, None).unwrap(), created);
    assert_eq!(
        ProjectStore::new(app).list().unwrap(),
        vec![created, second]
    );
}

#[test]
fn opening_checks_the_existing_folder_without_changing_its_contents() {
    let temp = tempdir().unwrap();
    let store = ProjectStore::new(temp.path().join("app"));
    let existing = temp.path().join("现有课题");
    fs::create_dir(&existing).unwrap();
    let notes = existing.join("notes.md");
    fs::write(&notes, "研究笔记").unwrap();
    let project = store.register(existing.to_str().unwrap(), None).unwrap();
    assert!(store
        .register(temp.path().to_str().unwrap(), Some("现有课题"))
        .is_err());
    assert!(store.register(notes.to_str().unwrap(), None).is_err());
    assert!(store
        .register(temp.path().join("missing").to_str().unwrap(), None)
        .is_err());
    assert_eq!(fs::read_to_string(notes).unwrap(), "研究笔记");
    assert_eq!(fs::read_dir(existing).unwrap().count(), 1);
    assert_eq!(store.list().unwrap(), vec![project]);
}

#[test]
fn rejects_traversal_device_names_and_ambiguous_paths() {
    let temp = tempdir().unwrap();
    let store = ProjectStore::new(temp.path().join("app"));
    for name in [
        "",
        ".",
        "..",
        "../outside",
        r"nested\dir",
        "Lpt¹.txt",
        "CON .pdf",
        "a:b",
        "a.",
        "a ",
    ] {
        assert!(
            store
                .register(temp.path().to_str().unwrap(), Some(name))
                .is_err(),
            "{name}"
        );
    }
    assert!(store.register("relative", None).is_err());
    #[cfg(windows)]
    for path in [r"\\host\share", r"\\?\C:\", r"\\.\C:\", r"C:\foo\.."] {
        assert!(store.register(path, None).is_err(), "{path}");
    }
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn evicts_the_least_recent_entry_and_keeps_its_folder() {
    let temp = tempdir().unwrap();
    let store = ProjectStore::new(temp.path().join("app"));
    for n in 0..=RECENT_LIMIT {
        store
            .register(temp.path().to_str().unwrap(), Some(&format!("project-{n}")))
            .unwrap();
    }
    let recent = store.list().unwrap();
    assert_eq!(recent.len(), RECENT_LIMIT);
    assert_eq!(recent[0].name, format!("project-{RECENT_LIMIT}"));
    assert_eq!(recent.last().unwrap().name, "project-1");
    assert!(temp.path().join("project-0").is_dir());
}

#[test]
fn unavailable_index_leaves_no_new_folder() {
    let temp = tempdir().unwrap();
    let bad_data_dir = temp.path().join("file");
    fs::write(&bad_data_dir, "existing").unwrap();
    assert!(ProjectStore::open(bad_data_dir).is_err());
    let store = ProjectStore::new(temp.path().join("registry"));
    store
        .connect()
        .unwrap()
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
    assert!(store
        .register(temp.path().to_str().unwrap(), Some("论文"))
        .is_err());
    assert!(!temp.path().join("论文").exists());
}

#[test]
fn simultaneous_creation_registers_the_same_folder_once() {
    let temp = tempdir().unwrap();
    let store = ProjectStore::new(temp.path().join("app"));
    let parent = temp.path().to_str().unwrap();
    let ready = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let create = || {
            ready.wait();
            store.register(parent, Some("共享课题"))
        };
        let other = scope.spawn(create);
        assert_ne!(create().is_ok(), other.join().unwrap().is_ok());
    });
    let recent = store.list().unwrap();
    assert_eq!(recent.len(), 1);
    assert!(Path::new(&recent[0].path).is_dir());
}
