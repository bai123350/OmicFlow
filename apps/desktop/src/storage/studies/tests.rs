use super::*;
use kagent_core::agent::research_loop::{DatabaseSearch, SearchKind};

#[tokio::test]
async fn spoken_search_and_bound_abstract_reach_the_same_study() {
    use crate::{
        agent::{dispatcher::Dispatcher, service::DesktopAgent},
        models::mock_exchange,
        research::pubmed::FIXTURE_ENDPOINT,
        servers::local_console::Scope,
    };
    use kagent_core::monitor::FleetMonitor;

    let root = tempfile::tempdir().unwrap();
    let store = ChatStore::new(root.path().into());
    let projects = ProjectStore::new(root.path().into());
    let project = projects.test_project(root.path(), "voice-study");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for search in [true, false] {
            let mut calls = vec![
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
                Value::Null,
                json!({"tools":[{"name":"search_articles"},{"name":"get_article_metadata"}]}),
            ];
            if search {
                calls.push(json!({"structuredContent":{"pmids":["21"],"total_count":1}}));
            }
            calls.push(json!({"structuredContent":{"articles":[{
                "identifiers":{"pmid":"21"}, "title":"Sleep fixture", "abstract":"Example retained passage."
            }]}}));
            for result in calls {
                mock_exchange(&listener, "200 OK", |_, rpc| {
                    if rpc["params"]["name"] == "get_article_metadata" {
                        assert_eq!(rpc["params"]["arguments"]["pmids"], json!(["21"]));
                    }
                    json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}).to_string()
                });
            }
        }
    });
    let agent = DesktopAgent {
        max_iterations: None,
        progress: None,
        store: &store,
        projects: &projects,
        session_id: Some(1),
        fleet: &FleetMonitor::new(),
        routes: &Dispatcher::default(),
        model_selection: None,
        console: Scope {
            console: &Default::default(),
            project: Some(&project),
        },
    };
    let origin = "12345678-1234-4123-8123-123456789011";
    let followup = "12345678-1234-4123-8123-123456789012";
    FIXTURE_ENDPOINT
        .scope(endpoint, async {
            let turn = agent
                .spoken_turn("检索文献 睡眠", origin, "mic", None, None)
                .await
                .unwrap();
            let receipt =
                crate::chat_receipt::ChatReceipt::sent(turn, &store, Some(&project)).await;
            let projection = serde_json::to_value(receipt).unwrap();
            assert_eq!(
                projection["desk_literature"]["sources"][0]["title"],
                "Sleep fixture"
            );
            verify_literature_origin(&store, &project, 1, origin)
                .await
                .unwrap();
            agent
                .spoken_turn("读摘要", followup, "mic", Some((origin, 1)), None)
                .await
                .unwrap();
        })
        .await;
    server.join().unwrap();
    store.clear_session(1).await.unwrap();
    store
        .run(move |conn| {
            let page = read(&conn, &project, 2, None, false)?;
            assert_eq!(page.versions.len(), 2);
            assert_eq!(page.versions[1].origin, origin);
            assert_eq!(page.versions[0].origin, followup);
            let d = &page.versions[0].data;
            assert_eq!(d["pubmed_read"]["bibliography_request_id"], origin);
            assert_eq!(
                d["evidence"]["sources"][0]["text"],
                "Example retained passage."
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_empty_search_is_a_scoped_receipt_even_without_a_bibliography() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let id = "12345678-1234-4123-8123-123456789010";
    let mut search = DatabaseSearch::planned("pubmed", "PubMed", SearchKind::Topic);
    search.begin_batch(1, "sleep", None);
    search.page(0);
    chat.record_pubmed_result(
        Some((id, json!(["pubmed", "A"]).to_string())),
        "检索文献 sleep",
        "没有命中".into(),
        vec![],
        Some(
            serde_json::from_value(json!({
                "label":"PubMed","status":"no_results","database_searches":[search]
            }))
            .unwrap(),
        ),
    );
    store.save(revision, chat).await.unwrap();
    verify_literature_origin(&store, "A", 1, id).await.unwrap();
    assert!(verify_literature_origin(&store, "B", 1, id).await.is_err());
    assert!(verify_literature_origin(&store, "A", 2, id).await.is_err());
    store
        .run(|conn| {
            let page = read(&conn, "A", 2, None, false)?;
            let d = &page.versions[0].data;
            assert_eq!(d["status"], "no_results");
            assert_eq!(d["searches"][0]["returned"], 0);
            assert!(d["sources"].is_null());
            change(
                &conn,
                "A",
                1,
                Change::Create {
                    title: "Different question".into(),
                },
            )
        })
        .await
        .unwrap();
    assert!(verify_literature_origin(&store, "A", 1, id).await.is_err());
}

#[tokio::test]
async fn project_evidence_outlives_the_chat_and_backfills_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let (revision, mut chat) = store.load().await.unwrap();
    let doi = "https://doi.org/10.1234/fixture";
    chat.record_crossref_result(
        "12345678-1234-4123-8123-123456789000",
        json!(["crossref", "A"]).to_string(),
        "问题",
        format!("Crossref 书目检索 · 1 条结果\n\n1. Study A\nDOI：{doi}"),
        vec![doi.into()],
        DatabaseSearch::planned("crossref", "Crossref", SearchKind::Topic),
    );
    store.save(revision, chat).await.unwrap();
    let backup = dir.path().join("before-studies.sqlite3");
    let destination = backup.to_str().unwrap().to_owned();
    let expected = store
        .run(move |conn| {
            let v = read(&conn, "A", 1, None, false)?;
            assert_eq!(v.versions.len(), 1);
            assert_eq!(v.versions[0].data["sources"][0]["title"], "Study A");
            // Reconstruct the v5 fixture without the additive archive tables.
            conn.execute_batch(
                "DROP TABLE desktop_study_versions;
                 DROP TABLE desktop_study_selection;
                 DROP TABLE desktop_studies;
                 DROP TABLE desktop_study_retired;",
            )
            .unwrap();
            conn.execute("VACUUM INTO ?1", [destination]).unwrap();
            Ok(v.versions[0].data.clone())
        })
        .await
        .unwrap();
    drop(store);
    let before =
        Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        before
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        5
    );
    assert!(!exists(&before, "desktop_study_versions").unwrap());
    let old_chat: String = before
        .query_row("SELECT body FROM conversation WHERE id=1", [], |r| r.get(0))
        .unwrap();
    // Open two independent copies through the normal desktop entry point.
    // Neither migration may change the chat or the pre-migration backup.
    let mut migrated = Vec::new();
    for name in ["upgrade", "restore"] {
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::copy(&backup, path.join("conversation.sqlite3")).unwrap();
        let store = ChatStore::open(path).unwrap();
        let body = old_chat.clone();
        let data = expected.clone();
        store
            .run(move |mut conn| {
                initialize(&mut conn)?;
                let page = read(&conn, "A", 2, None, false)?;
                assert_eq!(page.versions.len(), 1);
                assert_eq!(page.versions[0].data, data);
                assert!(read(&conn, "B", 1, None, false)?.versions.is_empty());
                let current: String = conn
                    .query_row("SELECT body FROM conversation WHERE id=1", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(current, body);
                assert_eq!(
                    conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                        .unwrap(),
                    "ok"
                );
                Ok(())
            })
            .await
            .unwrap();
        migrated.push(store);
    }
    assert!(!exists(&before, "desktop_study_versions").unwrap());
    let store = migrated.pop().unwrap();
    store.clear_session(1).await.unwrap();
    drop(store);
    ChatStore::new(dir.path().join("restore"))
        .run(|conn| {
            let a = read(&conn, "A", 2, None, false)?;
            assert_eq!(a.versions.len(), 1);
            let id = a.active.unwrap();
            assert!(change(&conn, "B", 2, Change::Select { id }).is_err());
            assert!(change(&conn, "A", 2, Change::Delete { id, revision: 0 }).is_err());
            change(
                &conn,
                "A",
                2,
                Change::Delete {
                    id,
                    revision: a.revision,
                },
            )?;
            assert!(read(&conn, "A", 1, None, true)?.versions.is_empty());
            Ok(())
        })
        .await
        .unwrap();
}

#[test]
fn changed_study_and_repeated_receipt_cannot_move_or_overwrite_a_version() {
    let conn = super::super::test_connection();
    let write = |n| {
        append(
            &conn,
            Observation {
                project: "P",
                session: 1,
                origin: "r",
                kind: "analysis",
                legacy: false,
                title: "First",
            },
            json!({"value":n}),
        )
        .unwrap()
    };
    write(0);
    let id = read(&conn, "P", 1, None, false).unwrap().active.unwrap();
    change(
        &conn,
        "P",
        1,
        Change::Create {
            title: "Second".into(),
        },
    )
    .unwrap();
    write(1);
    write(1);
    assert!(read(&conn, "P", 2, None, false)
        .unwrap()
        .versions
        .is_empty());
    change(&conn, "P", 1, Change::Select { id }).unwrap();
    let now = read(&conn, "P", 2, None, false).unwrap();
    assert_eq!(now.versions.len(), 1);
    assert_eq!(now.versions[0].data["value"], 1);
    let old = read(&conn, "P", 1, Some(now.revision), true).unwrap();
    assert_eq!(old.versions[0].data["value"], 0);
    conn.execute(
        "UPDATE desktop_study_versions SET body='{}' WHERE id=?1",
        [now.revision],
    )
    .unwrap();
    assert_eq!(
        read(&conn, "P", 1, None, false).unwrap().versions[0].data["damaged"],
        true
    );
    change(
        &conn,
        "P",
        1,
        Change::Delete {
            id,
            revision: now.revision,
        },
    )
    .unwrap();
    write(2);
    assert!(read(&conn, "P", 1, None, true).unwrap().versions.is_empty());
}
