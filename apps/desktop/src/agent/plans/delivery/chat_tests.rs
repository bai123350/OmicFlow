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
    let first = fs::read_dir(&folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(fs::read_to_string(&first)
        .unwrap()
        .contains("任务编号 · original"));
    assert_eq!(store.load().await.unwrap().1.history().len(), 1);
    assert!(store
        .previous_request("save-one".into(), ask.into())
        .await
        .is_err());
    db.execute_batch("DROP TRIGGER fail_finish").unwrap();
    plan(&store, "newer", &project).await;
    let reopened = ChatStore::new(app);
    let (a, b) = tokio::join!(send(&reopened), send(&reopened));
    let answer = a.unwrap().answer;
    assert_eq!(b.unwrap().answer, answer);
    assert!(answer.contains(first.to_str().unwrap()) && answer.contains("任务编号：original"));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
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
    let mut altered = fs::read(&first).unwrap();
    altered[0] = b'!';
    fs::write(&first, &altered).unwrap();
    assert!(send(&reopened).await.unwrap_err().contains("同名报告"));
    assert_eq!(fs::read(&first).unwrap(), altered);
    assert_eq!(reopened.load().await.unwrap().1.history().len(), 4);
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
