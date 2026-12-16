use super::*;
use kagent_core::agent::research_loop::{DatabaseSearch, SearchKind};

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
    store.run(|mut conn|{
        let v=read(&conn,"A",1,None,false)?;
        assert_eq!(v.versions.len(),1);
        assert_eq!(v.versions[0].data["sources"][0]["title"],"Study A");
        conn.execute_batch("DROP TABLE desktop_study_versions; DROP TABLE desktop_study_selection; DROP TABLE desktop_studies").unwrap();
        initialize(&mut conn)?;
        initialize(&mut conn)?;
        assert_eq!(read(&conn,"A",2,None,false)?.versions.len(),1);
        assert!(read(&conn,"B",1,None,false)?.versions.is_empty());
        Ok(())
    }).await.unwrap();
    store.clear_session(1).await.unwrap();
    drop(store);
    ChatStore::new(dir.path().into())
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
