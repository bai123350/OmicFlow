use super::*;

const ID: &str = "eacefc06-caa1-43b6-a66d-61a29fbcfef3";

#[test]
fn only_an_explicit_row_can_select_between_eligible_pairs() {
    let db = crate::storage::test_connection();
    let (matrix, samples) = ("a".repeat(64), "b".repeat(64));
    let study = fixture_comparison(&db, &matrix, &samples).unwrap();
    let check = |spoken| verify_comparison_in(&db, "A", 1, study, &matrix, &samples, spoken);
    check(true).unwrap();
    let pair = |hash: &str| json!({"eligibility":"exploratory","databases":["local"],"matrix_sha256":hash,"samples_sha256":samples});
    append_to(
        &db,
        study,
        Observation {
            project: "A",
            session: 1,
            kind: "discovery",
            origin: ID,
            title: "more files",
            legacy: false,
        },
        json!({"datasets":[pair(&matrix),pair(&"c".repeat(64))]}),
    )
    .unwrap();
    assert!(check(true).is_err());
    check(false).unwrap();
}

#[test]
fn duplicate_submission_stale_finish_and_switch_cannot_reassign_results() {
    let mut db = crate::storage::test_connection();
    let first = enqueue(&db, "A", 1, None, ID, "rainfall").unwrap();
    assert_eq!(enqueue(&db, "A", 1, None, ID, "rainfall").unwrap(), first);
    assert!(enqueue(&db, "A", 1, None, ID, "snow").is_err());
    assert!(enqueue(&db, "B", 1, None, ID, "rainfall").is_err());
    let task = claim(&db).unwrap().unwrap();
    assert!(claim(&db).unwrap().is_none());
    assert_eq!(task.query.as_deref(), Some("rainfall"));
    let other = create(&db, "A", 1, "Other question").unwrap();
    assert!(finish(
        &db,
        &task,
        Ok(json!({"question":"rainfall","summary":"test","datasets":[]}))
    )
    .unwrap());
    assert!(!finish(&db, &task, Ok(json!({}))).unwrap());
    assert!(revise(&mut db).unwrap());
    assert!(!revise(&mut db).unwrap());
    let selected_page = read(&db, "A", 1, None, true).unwrap();
    assert_eq!(selected_page.active, Some(other));
    assert!(selected_page.versions.is_empty());
    select(&db, "A", 1, first).unwrap();
    let page = read(&db, "A", 1, None, false).unwrap();
    assert!(page.versions.iter().any(|v| v.kind == "briefing"));
    assert!(page.versions.iter().any(|v| v.kind == "validation"));
    assert_eq!(
        page.versions
            .iter()
            .filter(|v| v.kind == "discovery")
            .count(),
        1
    );
}

#[test]
fn pause_and_expired_claim_never_redispatch_or_accept_a_stale_response() {
    let mut db = crate::storage::test_connection();
    let id = enqueue(&db, "A", 1, None, ID, "rainfall").unwrap();
    let rev = read(&db, "A", 1, None, false).unwrap().revision;
    for paused in [true, false] {
        change(
            &db,
            "A",
            1,
            Change::Monitor {
                id,
                revision: rev,
                paused,
            },
        )
        .unwrap();
        if paused {
            assert!(claim(&db).unwrap().is_none());
            assert!(!revise(&mut db).unwrap());
        }
    }
    let held = claim(&db).unwrap().unwrap();
    db.execute("UPDATE desktop_study_tasks SET expires=0", [])
        .unwrap();
    let expired = claim(&db).unwrap().unwrap();
    assert!(expired.query.is_none());
    assert!(!finish(&db, &held, Ok(json!({"summary":"late"}))).unwrap());
    assert!(finish(&db, &expired, Err("interrupted".into())).unwrap());
    assert!(claim(&db).unwrap().is_none());
    let page = read(&db, "A", 1, None, false).unwrap();
    assert_eq!(page.versions[0].data["status"], "interrupted");
    assert!(enqueue(
        &db,
        "A",
        1,
        Some((Some(id), rev)),
        &Uuid::new_v4().to_string(),
        "rainfall"
    )
    .is_err());
}

#[tokio::test]
async fn explicitly_scoped_chat_request_is_atomic_across_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = ProjectStore::new(tmp.path().into());
    let store = ChatStore::new(tmp.path().into());
    let text = "联合检索：rainfall";
    assert!(public_topic("请解释联合检索").is_none());
    let query = public_topic(text).unwrap();
    assert!(submit(&store, "A", Some(2), Some(ID), text, query)
        .await
        .is_err());
    assert!(
        submit(&store, "A", Some(1), Some(ID), text, "/private/ids.csv")
            .await
            .is_err()
    );
    assert_eq!(store.load().await.unwrap().1.history().len(), 0);
    for _ in 0..2 {
        assert_eq!(
            submit(&store, "A", Some(1), Some(ID), text, query)
                .await
                .unwrap()
                .mode,
            "study_discovery"
        );
    }
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    let first = store
        .run(|conn| {
            let id = selected(&conn, "A", 1, false)?.unwrap();
            create(&conn, "A", 1, "another study")?;
            Ok(id)
        })
        .await
        .unwrap();
    assert!(submit(&store, "A", Some(1), Some(ID), text, query)
        .await
        .is_err());
    store
        .run(move |conn| select(&conn, "A", 1, first))
        .await
        .unwrap();
    drop(store);
    let reopened = ChatStore::open(tmp.path().into()).unwrap();
    // The project was never registered. Recovery must not contact any provider.
    run(reopened.clone(), projects, true, true).await.unwrap();
    reopened
        .run(|conn| {
            let page = read(&conn, "A", 1, None, false)?;
            assert!(page.monitor.search.is_none() && !page.monitor.pending);
            assert!(page
                .versions
                .iter()
                .any(|v| v.kind == "discovery" && v.data["status"] == "interrupted"));
            Ok(())
        })
        .await
        .unwrap();
}

#[test]
fn corrupt_discovery_or_registration_blocks_derived_comparisons() {
    for damaged in ["discovery", "analysis"] {
        let mut db = crate::storage::test_connection();
        let (matrix, samples) = ("a".repeat(64), "b".repeat(64));
        let study = fixture_comparison(&db, &matrix, &samples).unwrap();
        let mut initial = json!({"input":"matrix","recipe":{"environment_lock":{
            "inputs":{"matrix":matrix},"companions":{"samples":samples}
        }}});
        let mut result = initial.clone();
        let save = |data| {
            append_to(
                &db,
                study,
                Observation {
                    project: "A",
                    session: 1,
                    kind: "analysis",
                    origin: ID,
                    title: "example",
                    legacy: false,
                },
                data,
            )
            .unwrap()
        };
        bind_inputs(&db, "A", 1, ID, &mut initial).unwrap();
        assert_eq!(initial["evidence"][0]["locator"], "datasets[0]");
        save(initial.clone());
        db.execute(
            "UPDATE desktop_study_versions SET body='{}' WHERE kind=?1",
            [damaged],
        )
        .unwrap();
        bind_inputs(&db, "A", 1, ID, &mut result).unwrap();
        if damaged == "discovery" {
            assert_eq!(result["evidence"], initial["evidence"]);
        }
        result["receipt"] = json!({"status":"succeeded"});
        save(result);
        let page = read(&db, "A", 1, None, false).unwrap();
        assert!(page.versions[0].data["validation_warning"].is_string());
        assert!(revise(&mut db).unwrap());
        let page = read(&db, "A", 1, None, false).unwrap();
        assert!(page.versions.iter().all(|v| v.kind != "validation"
            || v.data["evidence"][0]["version"]
                != page
                    .versions
                    .iter()
                    .find(|v| v.kind == "analysis")
                    .unwrap()
                    .id));
    }
}

#[test]
fn notices_require_a_receipt_and_survive_a_broken_briefing() {
    let mut db = crate::storage::test_connection();
    let id = enqueue(&db, "A", 1, None, ID, "rainfall").unwrap();
    let notice = |target, revision| Change::Validate {
        id,
        revision,
        op: validation::Action::Notice {
            target,
            source_id: None,
            state: "corrected".into(),
            source: "station bulletin".into(),
            reason: "unit".into(),
        },
    };
    let page = read(&db, "A", 1, None, false).unwrap();
    assert!(change(&db, "A", 1, notice(page.versions[0].id, page.revision)).is_err());
    let task = claim(&db).unwrap().unwrap();
    finish(&db, &task, Ok(json!({"summary":"example","datasets":[]}))).unwrap();
    assert!(revise(&mut db).unwrap());
    db.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE kind='briefing'",
        [],
    )
    .unwrap();
    let page = read(&db, "A", 1, None, false).unwrap();
    let target = page
        .versions
        .iter()
        .find(|v| v.kind == "discovery")
        .unwrap()
        .id;
    change(&db, "A", 1, notice(target, page.revision)).unwrap();
    assert!(revise(&mut db).unwrap());
    let page = read(&db, "A", 1, None, false).unwrap();
    assert!(page.monitor.error.is_some());
    assert!(
        page.versions.iter().find(|v| v.id == target).unwrap().data["validation_warning"]
            .is_string()
    );
}
