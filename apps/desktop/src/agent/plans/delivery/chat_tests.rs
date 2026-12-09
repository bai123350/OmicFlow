use super::*;
use std::{fs, path::Path};

async fn plan(store: &ChatStore, id: &str, project: &str) {
    let (rev, mut chat) = store.load().await.unwrap();
    let turn = chat.record_research_plan(id, "科研计划", "已登记".into());
    store
        .reserve_mixed(
            rev,
            chat,
            turn,
            "graph data".into(),
            project.into(),
            vec![("node".into(), "/lab".into(), "tmux.py".into())],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn same_request_recovers_published_snapshot_and_commits_one_turn() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let store = ChatStore::new(app.clone());
    let projects = ProjectStore::new(app.clone());
    let project = projects.test_project(root.path(), "研究");
    plan(&store, "original", &project).await;
    let ask = "导出研究报告";
    let send = |store: &ChatStore| {
        let store = store.clone();
        let projects = projects.clone();
        let project = project.clone();
        async move {
            export_chat(
                &store,
                &projects,
                Some(&project),
                None,
                ask,
                "save-one",
                Some(1),
            )
            .await
        }
    };
    // Simulate a crash after publishing the file but before committing the chat receipt.
    let db = rusqlite::Connection::open(app.join("conversation.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_finish BEFORE UPDATE OF sha256 ON research_report_exports
        BEGIN SELECT RAISE(ABORT,'injected disk failure'); END;",
    )
    .unwrap();
    assert!(send(&store)
        .await
        .unwrap_err()
        .contains("injected disk failure"));
    let folder = Path::new(&project).join("reports");
    let exported = |extension| {
        fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().and_then(|v| v.to_str()) == Some(extension))
            .unwrap()
    };
    let first = exported("md");
    let package = exported("html");
    let original_package = fs::read(&package).unwrap();
    assert!(fs::read_to_string(&first)
        .unwrap()
        .contains("任务编号 · original"));
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    assert!(store
        .previous_request("save-one".into(), ask.into())
        .await
        .is_err());
    db.execute_batch("DROP TRIGGER fail_finish").unwrap();
    let token = store
        .mixed_claim_local("original".into(), 1)
        .await
        .unwrap()
        .unwrap();
    store
        .mixed_local_result("original".into(), 1, token, Ok("later observation".into()))
        .await
        .unwrap();
    plan(&store, "newer", &project).await;
    let reopened = ChatStore::new(app);
    let (a, b) = tokio::join!(send(&reopened), send(&reopened));
    let answer = a.unwrap().answer;
    assert_eq!(b.unwrap().answer, answer);
    assert!(answer.contains(first.to_str().unwrap()) && answer.contains("任务编号：original"));
    assert!(answer.contains(package.to_str().unwrap()));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    assert_eq!(fs::read(&package).unwrap(), original_package);
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 3);
    // A new request selects the newer plan, while replay checks the exact original file.
    let new = export_chat(
        &reopened,
        &projects,
        Some(&project),
        None,
        ask,
        "another",
        Some(1),
    )
    .await
    .unwrap();
    assert!(new.answer.contains("任务编号：newer"));
    fs::write(&package, b"changed evidence").unwrap();
    assert!(send(&reopened).await.is_err());
    assert_eq!(fs::read(&package).unwrap(), b"changed evidence");
    fs::write(&package, original_package).unwrap();
    let mut altered = fs::read(&first).unwrap();
    altered[0] = b'!';
    fs::write(&first, &altered).unwrap();
    assert!(send(&reopened).await.unwrap_err().contains("同名报告"));
    assert_eq!(fs::read(&first).unwrap(), altered);
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 4);
}

#[tokio::test]
async fn file_checks_use_observed_bytes_even_without_a_requested_comparison() {
    use kagent_core::agent::comparison::BoundExperiment;
    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    plan(&store, "collection", "project").await;
    let mut snapshot = store
        .research_snapshot("collection".into())
        .await
        .unwrap()
        .unwrap();
    let step = snapshot
        .0
        .steps
        .iter_mut()
        .find(|step| step.kind == "metrics")
        .unwrap();
    step.operation = Some("metrics-op".into());
    step.state = "succeeded".into();
    step.exit_code = Some(0);
    let capture = serde_json::from_value(serde_json::json!({
        "metrics_sha256": "a".repeat(64), "manifest_sha256": "b".repeat(64),
        "split_evidence": {"file_sha256": "c".repeat(64), "membership_sha256": "e".repeat(64), "sample_count": 1},
        "prediction_evidence": {"file_sha256": "d".repeat(64), "checked_count": 1, "mismatch_count": 0}
    })).unwrap();
    snapshot.4.insert(
        "metrics-op".into(),
        BoundExperiment {
            capture,
            fingerprint: "f".repeat(64),
        },
    );
    let html = freeze(PlanReportSnapshot::standalone(snapshot))
        .unwrap()
        .package
        .unwrap();
    for (file, digest) in [
        ("metrics.csv", "a"),
        ("experiment.json", "b"),
        ("split.csv", "c"),
        ("predictions.csv", "d"),
    ] {
        assert!(html.contains(&format!(
            "<option value=\"{}\">node · /lab/{file} · 操作 metrics-op</option>",
            digest.repeat(64)
        )));
    }
    assert_eq!(html.matches("<option value=").count(), 4);
    assert!(html.contains(&"e".repeat(64)));
    assert!(!html.contains(&format!("value=\"{}\"", "e".repeat(64))));
}

#[tokio::test]
async fn retrying_a_legacy_pending_export_keeps_its_original_markdown_only() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let store = ChatStore::new(app.clone());
    let projects = ProjectStore::new(app.clone());
    let project = projects.test_project(root.path(), "旧项目");
    plan(&store, "old-plan", &project).await;
    let ask = "导出研究报告";
    let request = ExportRequest {
        expected_session: Some(1),
        id: "legacy".into(),
        project: project.clone(),
        task: Some("old-plan".into()),
        question: ask.into(),
    };
    store
        .prepare_report(request, |_| {
            Ok(FrozenReport {
                markdown: "当时冻结的报告".into(),
                package: None,
            })
        })
        .await
        .unwrap();
    for _ in 0..2 {
        let turn = export_chat(
            &store,
            &projects,
            Some(&project),
            Some("old-plan"),
            ask,
            "legacy",
            Some(1),
        )
        .await
        .unwrap();
        assert!(!turn.answer.contains("离线证据包"));
    }
    let files: Vec<_> = fs::read_dir(Path::new(&project).join("reports"))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(
        fs::read_to_string(files[0].as_ref().unwrap().path()).unwrap(),
        "当时冻结的报告"
    );
}

#[tokio::test]
async fn scopes_latest_to_session_and_project_and_clears_failed_requests() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let store = ChatStore::new(app.clone());
    let projects = ProjectStore::new(app.clone());
    let first = projects.test_project(root.path(), "A");
    let second = projects.test_project(root.path(), "B");
    let ask = "导出研究报告";
    plan(&store, "a", &first).await;
    plan(&store, "b", &second).await;
    assert!(export_chat(
        &store,
        &projects,
        Some(&first),
        Some("b"),
        ask,
        "wrong-project",
        Some(1)
    )
    .await
    .unwrap_err()
    .contains("所属"));
    assert!(export_chat(
        &store,
        &projects,
        Some(&first),
        None,
        ask,
        "wrong-session",
        Some(2)
    )
    .await
    .unwrap_err()
    .contains("会话已切换"));
    // Legacy sessions can still resolve a retained plan for the selected project.
    let db = rusqlite::Connection::open(app.join("conversation.sqlite3")).unwrap();
    db.execute(
        "UPDATE conversation SET body=json_remove(body,'$.project_plans') WHERE id=1",
        [],
    )
    .unwrap();
    let success = export_chat(
        &store,
        &projects,
        Some(&first),
        None,
        ask,
        "a-export",
        Some(1),
    )
    .await
    .unwrap();
    assert!(success.answer.contains("任务编号：a"));
    assert!(export_chat(
        &store,
        &projects,
        Some(&second),
        None,
        ask,
        "a-export",
        Some(1)
    )
    .await
    .is_err());
    let obstacle = Path::new(&second).join("reports");
    fs::write(&obstacle, b"unrelated project file").unwrap();
    assert!(export_chat(
        &store,
        &projects,
        Some(&second),
        None,
        ask,
        "retry",
        Some(1)
    )
    .await
    .is_err());
    assert_eq!(store.load().await.unwrap().1.history().len(), 3);
    assert!(db.query_row("SELECT pending_markdown IS NOT NULL FROM research_report_exports WHERE request_id='retry'",[],|r|r.get::<_,bool>(0)).unwrap());
    store.clear().await.unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM research_report_exports", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(export_chat(
        &store,
        &projects,
        Some(&second),
        None,
        ask,
        "retry",
        Some(1)
    )
    .await
    .unwrap_err()
    .contains("清空"));
    assert!(
        export_chat(&store, &projects, Some(&first), None, ask, "new", Some(1))
            .await
            .unwrap_err()
            .contains("当前会话")
    );
    assert_eq!(fs::read(&obstacle).unwrap(), b"unrelated project file");
    // Explicit project-bound IDs stay available after the conversation was cleared.
    assert!(export_chat(
        &store,
        &projects,
        Some(&first),
        Some("a"),
        ask,
        "explicit",
        Some(1)
    )
    .await
    .unwrap()
    .answer
    .contains("任务编号：a"));
}
