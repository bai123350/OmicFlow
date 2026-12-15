use super::*;
use serde_json::json;

fn entry(kind: &str, text: &str) -> Entry {
    serde_json::from_value(json!({"kind":kind, "text":text, "links":[]})).unwrap()
}

#[tokio::test]
async fn research_journal_reopens_in_reverse_order_and_keeps_superseded_questions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let projects = ProjectStore::new(root.into());
    let path = projects.test_project(root, "observations");
    let store = ChatStore::new(root.into());
    let empty = journal(&store, &projects, &path, 1, None).await.unwrap();
    assert_eq!(
        json!(empty),
        json!({"revision":0,"question":"","entries":[]})
    );
    let mut revision = 0;
    for (kind, text) in [
        ("question", "测站数量是否变化？"),
        ("observation", "新增三个站点。"),
        ("question", "只比较相同测站，趋势如何？"),
        ("plan", "核对站点编号。"),
        ("interpretation", "测站变化可能有影响。"),
    ] {
        let view = journal(
            &store,
            &projects,
            &path,
            1,
            Some((revision, entry(kind, text))),
        )
        .await
        .unwrap();
        assert!(view.revision > revision);
        revision = view.revision;
    }
    let review = json!({"kind":"review","text":"再次核对\n关联材料", "links":[
        {"kind":"literature","id":"turn-1/3","title":"测站综述"},
        {"kind":"analysis","id":"run-a","title":"首次分析"},
        {"kind":"hypothesis","id":"h1","title":"解释 A"},
        {"kind":"workflow","id":"flow-1","title":"复核"}
    ]});
    let saved = journal(
        &store,
        &projects,
        &path,
        1,
        Some((revision, serde_json::from_value(review.clone()).unwrap())),
    )
    .await
    .unwrap();
    assert_eq!(saved.question, "只比较相同测站，趋势如何？");
    let wire = json!(saved);
    let rows = wire["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[5]["text"], "测站数量是否变化？");
    assert_eq!(rows[0]["links"], review["links"]);
    assert_eq!(rows[0]["kind"], "review");
    assert_eq!(rows[0]["text"], review["text"]);
    assert!(rows
        .windows(2)
        .all(|pair| pair[0]["id"].as_i64().unwrap() > pair[1]["id"].as_i64().unwrap()));
    let time = rows[0]["created_at"].as_str().unwrap();
    assert!(
        time.len() == 24 && time.as_bytes()[10] == b'T' && time.ends_with('Z'),
        "{time}"
    );
    drop(store);
    let reopened = ChatStore::new(root.into());
    assert_eq!(
        json!(journal(&reopened, &projects, &path, 1, None).await.unwrap()),
        wire
    );
    assert!(reopened
        .active_transcript(Some(1))
        .await
        .unwrap()
        .history()
        .is_empty());
}

#[tokio::test]
async fn research_journal_masks_only_affected_history_after_a_credential_change() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    store
        .run(|conn| {
            let link = json!({"kind":"analysis","id":"run","title":"private-token"});
            for note in [
                json!(entry("question", "first question")),
                json!(entry("review", "unaffected")),
                json!({"kind":"plan","text":"check results","links":[link]}),
                json!(entry("question", "changed to private-token")),
            ] {
                conn.execute(
                    "INSERT INTO research_journal_entries(session_id,project,body) VALUES(1,'project',?1)",
                    [note.to_string()],
                ).map_err(db)?;
            }
            let keys = CredentialSnapshot::new("private-token", "");
            let view = read(&conn, "project", 1, &keys)?;
            assert_eq!(view.entries.len(), 4);
            assert_eq!(view.revision, view.entries[0].id);
            assert!(view.question.contains("已隐藏"));
            assert!(!json!(view).to_string().contains("private-token"));
            assert!(view.entries[1].entry.links.is_empty());
            assert_eq!(view.entries[2].entry.text, "unaffected");
            let original = read(&conn, "project", 1, &CredentialSnapshot::new("", ""))?;
            assert_eq!(original.question, "changed to private-token");
            assert_eq!(view.revision, original.revision);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn research_journal_survives_default_chat_clear_even_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let projects = ProjectStore::new(root.into());
    let path = projects.test_project(root, "keep-notes");
    let store = ChatStore::new(root.into());
    let (revision, mut chat) = store.load().await.unwrap();
    chat.record_research("待清空的问题", "已保存答复".into());
    store.save(revision, chat).await.unwrap();
    let note = entry("question", "这个问题仍需复核。");
    let saved = journal(&store, &projects, &path, 1, Some((0, note)))
        .await
        .unwrap();
    store.clear_session(1).await.unwrap();
    drop(store);
    let reopened = ChatStore::new(root.into());
    assert!(reopened
        .active_transcript(Some(1))
        .await
        .unwrap()
        .history()
        .is_empty());
    assert_eq!(
        json!(journal(&reopened, &projects, &path, 1, None).await.unwrap()),
        json!(saved)
    );
}

#[tokio::test]
async fn research_journal_rejects_competing_writes_and_clears_only_the_active_chat() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let projects = ProjectStore::new(root.into());
    let a = projects.test_project(root, "project-a");
    let b = projects.test_project(root, "project-b");
    let first = ChatStore::new(root.into());
    let second = ChatStore::new(root.into());
    let proposal = || Some((0, entry("question", "来自会话 1")));
    assert!(
        journal(&first, &projects, root.to_str().unwrap(), 1, proposal())
            .await
            .is_err()
    );
    let (one, two) = tokio::join!(
        journal(&first, &projects, &a, 1, proposal()),
        journal(&second, &projects, &a, 1, proposal())
    );
    assert_ne!(one.is_ok(), two.is_ok());
    let saved = one.or(two).unwrap();
    assert_eq!(saved.entries.len(), 1);
    assert!(journal(&first, &projects, &b, 1, None)
        .await
        .unwrap()
        .entries
        .is_empty());
    journal(&second, &projects, &b, 1, proposal())
        .await
        .unwrap();
    first
        .run(|conn| {
            conn.execute_batch(
                "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=1;
         INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'',NULL);",
            )
            .map_err(db)
        })
        .await
        .unwrap();
    assert!(journal(&first, &projects, &a, 1, None).await.is_err());
    assert!(journal(
        &first,
        &projects,
        &a,
        1,
        Some((saved.revision, entry("plan", "过时写入")))
    )
    .await
    .is_err());
    assert!(journal(&first, &projects, &a, 2, None)
        .await
        .unwrap()
        .entries
        .is_empty());
    let temp = journal(&first, &projects, &a, 2, proposal()).await.unwrap();
    assert!(first.clear_session_and_journal(1).await.is_err());
    first.clear_session(2).await.unwrap();
    assert_eq!(
        json!(journal(&second, &projects, &a, 2, None).await.unwrap()),
        json!(temp)
    );
    first.clear_session_and_journal(2).await.unwrap();
    assert!(journal(&second, &projects, &a, 2, None)
        .await
        .unwrap()
        .entries
        .is_empty());
    journal(&second, &projects, &a, 2, proposal())
        .await
        .unwrap();
    assert!(journal(
        &first,
        &projects,
        &a,
        2,
        Some((temp.revision, entry("plan", "已清空内容")))
    )
    .await
    .is_err());
    first
        .run(|conn| {
            conn.execute_batch(
                "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=2;
         UPDATE desktop_chat_sessions SET snapshot=NULL WHERE id=1;",
            )
            .map_err(db)
        })
        .await
        .unwrap();
    assert_eq!(
        json!(journal(&second, &projects, &a, 1, None).await.unwrap()),
        json!(saved)
    );
    first.clear_session_and_journal(1).await.unwrap();
    for path in [a, b] {
        assert!(journal(&second, &projects, &path, 1, None)
            .await
            .unwrap()
            .entries
            .is_empty());
    }
}

#[test]
fn research_journal_rejects_unknown_fields_oversize_values_and_secrets_in_any_field() {
    let link = json!({"kind":"analysis","id":"run-1","title":"测站"});
    let draft = json!({"kind":"observation","text":"第一行\n第二行","links":[link]});
    for (at, value) in [
        ("/kind", json!("unsupported")),
        ("/links/0/kind", json!("url")),
        ("/text", json!(" \n ")),
        ("/text", json!("原文\u{0}")),
        ("/text", json!("字".repeat(4001))),
        ("/links", json!(vec![link.clone(); 9])),
        ("/links/0/id", json!("")),
        ("/links/0/title", json!("字".repeat(513))),
        ("/text", json!("private-token")),
        ("/links/0/id", json!("private-token")),
        ("/links/0/title", json!("其中含 private-token")),
    ] {
        let mut invalid = draft.clone();
        *invalid.pointer_mut(at).unwrap() = value;
        if let Ok(note) = serde_json::from_value::<Entry>(invalid) {
            assert!(
                note.validate(|s| s.contains("private-token")).is_err(),
                "{at}"
            );
        }
    }
    let mut spoofed = draft;
    spoofed["id"] = json!(101);
    assert!(serde_json::from_value::<Entry>(spoofed).is_err());
}

#[tokio::test]
async fn research_journal_explicit_clear_rolls_back_if_chat_clear_fails() {
    let dir = tempfile::tempdir().unwrap();
    let projects = ProjectStore::new(dir.path().into());
    let path = projects.test_project(dir.path(), "rollback");
    let store = ChatStore::new(dir.path().into());
    let saved = journal(
        &store,
        &projects,
        &path,
        1,
        Some((0, entry("plan", "核对输出"))),
    )
    .await
    .unwrap();
    store
        .run(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER fail_chat_clear BEFORE UPDATE OF body ON conversation
         BEGIN SELECT RAISE(ABORT, 'test interrupted'); END;",
            )
            .map_err(db)
        })
        .await
        .unwrap();
    assert!(store.clear_session_and_journal(1).await.is_err());
    assert_eq!(
        json!(journal(&store, &projects, &path, 1, None).await.unwrap()),
        json!(saved)
    );
}

#[tokio::test]
async fn research_journal_full_scope_rejects_new_entries_without_losing_history() {
    let dir = tempfile::tempdir().unwrap();
    let projects = ProjectStore::new(dir.path().into());
    let path = projects.test_project(dir.path(), "full");
    let store = ChatStore::new(dir.path().into());
    let copy = path.clone();
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            let body = json!(entry("review", "已核对")).to_string();
            for _ in 0..500 {
                tx.execute(
                    "INSERT INTO research_journal_entries(session_id,project,body) VALUES(1,?1,?2)",
                    rusqlite::params![copy, body],
                )
                .map_err(db)?;
            }
            tx.commit().map_err(db)
        })
        .await
        .unwrap();
    let saved = journal(&store, &projects, &path, 1, None).await.unwrap();
    assert_eq!(saved.entries.len(), 500);
    assert!(journal(
        &store,
        &projects,
        &path,
        1,
        Some((saved.revision, entry("plan", "不能追加")))
    )
    .await
    .is_err());
    assert_eq!(
        json!(journal(&store, &projects, &path, 1, None).await.unwrap()),
        json!(saved)
    );
}
