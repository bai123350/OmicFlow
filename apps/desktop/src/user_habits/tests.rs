use super::*;

#[test]
fn edits_are_explicit_versioned_and_bounded_and_mask_new_credentials() {
    let mut conn = Connection::open_in_memory().unwrap();
    let add = |text: &str| Change::Add { text: text.into() };
    let first = update(&mut conn, 0, add("Use SI units"), |_| false).unwrap();
    assert_eq!(first.entries[0].text, "Use SI units");
    let id = first.entries[0].id.clone();
    assert!(update(&mut conn, 0, Change::Delete { id: id.clone() }, |_| false).is_err());
    assert!(update(&mut conn, 1, add("saved-key"), |s| s.contains("saved-key")).is_err());
    assert!(update(&mut conn, 1, add(&"字".repeat(171)), |_| false).is_err());
    let changed = update(
        &mut conn,
        1,
        Change::Replace {
            id: id.clone(),
            text: "List methods".into(),
        },
        |_| false,
    )
    .unwrap();
    assert_eq!(changed.entries[0].id, id);
    let current: Habits = research_settings::read(&conn, SECTION).unwrap();
    let masked = current.view(|s| s.contains("methods"));
    assert!(masked.entries[0].masked && masked.entries[0].text.is_empty());
    let removed = update(&mut conn, 2, Change::Delete { id }, |_| false).unwrap();
    assert!(removed.entries.is_empty());
    let mut revision = removed.revision;
    for _ in 0..6 {
        revision = update(&mut conn, revision, add(&"a".repeat(512)), |_| false)
            .unwrap()
            .revision;
    }
    assert!(update(&mut conn, revision, add("x"), |_| false).is_err());
    let current: Habits = research_settings::read(&conn, SECTION).unwrap();
    assert_eq!((current.revision, current.entries.len()), (revision, 6));
}

#[tokio::test]
async fn one_snapshot_per_turn_rechecks_credentials_and_leaves_unscoped_tasks_empty() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let store_change =
        |revision, change| store.run(move |mut c| update(&mut c, revision, change, |_| false));
    let saved = store_change(
        0,
        Change::Add {
            text: "SI units".into(),
        },
    )
    .await
    .unwrap();
    let id = saved.entries[0].id.clone();
    assert!(for_request(|_| false).is_empty());
    scope(&store, async {
        assert_eq!(for_request(|_| false), ["SI units"]);
        store_change(
            1,
            Change::Replace {
                id,
                text: "Use kelvin".into(),
            },
        )
        .await?;
        assert_eq!(for_request(|_| false), ["SI units"]);
        assert!(for_request(|s| s.contains("units")).is_empty());
        assert!(tokio::spawn(async { for_request(|_| false) })
            .await
            .unwrap()
            .is_empty());
        Ok(())
    })
    .await
    .unwrap();
    let reopened = ChatStore::new(dir.path().into());
    assert_eq!(
        scope(&reopened, async { Ok(for_request(|_| false)) })
            .await
            .unwrap(),
        ["Use kelvin"]
    );
    let off = store_change(2, Change::Enable { enabled: false })
        .await
        .unwrap();
    assert_eq!(off.entries.len(), 1);
    assert!(scope(&reopened, async { Ok(for_request(|_| false)) })
        .await
        .unwrap()
        .is_empty());
    store_change(3, Change::Enable { enabled: true })
        .await
        .unwrap();
    assert_eq!(
        scope(&reopened, async { Ok(for_request(|_| false)) })
            .await
            .unwrap(),
        ["Use kelvin"]
    );
}
