use super::*;
use crate::token_usage::{delete_before, scope, summarize, Call, Origin};
use crate::{models::catalog::ModelProvider, storage::chat::ChatStore};

fn select(key: &str, session_id: Option<i64>, page: u32) -> Selection {
    Selection {
        workspace: Some(key.into()),
        session_id,
        page,
    }
}

#[test]
fn historical_counts_survive_migration_without_inferred_ownership_and_follow_retention() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(TABLE).unwrap();
    conn.execute_batch(
        "INSERT INTO model_usage VALUES('old','2025-01-01','custom','past',8,3,1);
        INSERT INTO model_usage VALUES('later','2025-01-05','custom','past',NULL,NULL,NULL);",
    )
    .unwrap();
    let overview = summarize(&mut conn, None, Selection::default()).unwrap();
    assert_eq!(
        (
            overview.totals.calls,
            overview.totals.reported_calls,
            overview.totals.input
        ),
        (2, 1, 8)
    );
    assert!(matches!(&overview.groups[..], [Group::Workspace {key,path:None,..}] if key==UNKNOWN));
    let historical = summarize(&mut conn, None, select(UNKNOWN, None, 0)).unwrap();
    assert!(
        matches!(&historical.groups[..], [Group::Session {id:None,totals}] if totals.calls==2 && totals.remote_calls==0)
    );
    assert_eq!(delete_before(&conn, "2025-01-04").unwrap(), 1);
    let remaining = summarize(&mut conn, None, select(UNKNOWN, None, 0)).unwrap();
    assert_eq!(remaining.totals.calls, 1);
    assert_eq!(remaining.totals.reported_calls, 0);
    assert_eq!(remaining.models[0].totals.calls, 1);
}

#[test]
fn pagination_and_period_filter_apply_to_one_workspace_and_one_session() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate(&mut conn).unwrap();
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    for id in 1..=21 {
        conn.execute(
            "INSERT INTO model_usage(call_id,day,provider,model,input,scope_key,session_id,origin)
            VALUES(?1,'2025-01-01','custom','first',1,?2,?3,'desktop')",
            params![format!("a-{id}"), a, id],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO model_usage(call_id,day,provider,model,input,scope_key,session_id,origin)
        VALUES('another-day','2025-01-02','custom','later',7,?1,1,'remote'),
              ('other-project','2025-01-02','custom','other',99,?2,1,'desktop')",
        params![a, b],
    )
    .unwrap();
    let one = summarize(&mut conn, None, select(&a, None, 0)).unwrap();
    assert_eq!(one.totals.calls, 22);
    assert_eq!(one.groups.len(), 20);
    assert!(one.more);
    assert!(matches!(&one.groups[0],Group::Session{id:Some(1),totals} if totals.calls==2));
    let last = summarize(&mut conn, None, select(&a, None, 1)).unwrap();
    assert!(matches!(
        &last.groups[..],
        [Group::Session { id: Some(2), .. }]
    ));
    assert!(!last.more);
    let selected = summarize(
        &mut conn,
        Some(("2025-01-02".into(), "2025-01-02".into())),
        select(&a, Some(1), 0),
    )
    .unwrap();
    assert_eq!(
        (
            selected.totals.calls,
            selected.totals.remote_calls,
            selected.totals.input
        ),
        (1, 1, 7)
    );
    assert!(selected.groups.is_empty());
    assert_eq!(selected.recent_days.len(), 1);
    assert_eq!(selected.models.len(), 1);
    assert_eq!(selected.models[0].model, "later");
    assert_eq!(selected.models[0].totals, selected.totals);
    assert_eq!(selected.recent_days[0].totals, selected.totals);
    assert!(select("outside", Some(1), 0).validate().is_err());
    assert!(Selection {
        session_id: Some(1),
        ..Default::default()
    }
    .validate()
    .is_err());
}

#[tokio::test]
async fn recording_uses_the_actual_scope_even_when_projects_share_a_session_id() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let a = dir.path().join("alpha");
    let b = dir.path().join("beta");
    let cases = [
        (a.to_str(), None, Origin::Desktop),
        (a.to_str(), Some(1), Origin::Remote),
        (b.to_str(), Some(1), Origin::Desktop),
        (None, Some(1), Origin::Desktop),
    ];
    for (path, id, origin) in cases {
        scope(&store, path, id, origin, async {
            Call::start(ModelProvider::Custom, "fixture")
                .await
                .unwrap()
                .record(br#"{"usage":{"prompt_tokens":2,"completion_tokens":3}}"#)
                .await;
        })
        .await;
    }
    let key = project(a.to_str()).0.unwrap();
    store
        .run(move |mut conn| {
            let report = summarize(&mut conn, None, Selection::default())?;
            assert_eq!(report.totals.calls, 4);
            assert_eq!(report.groups.len(), 3);
            assert!(report
                .groups
                .iter()
                .any(|g| matches!(g,Group::Workspace{key,..} if key==NO_PROJECT)));
            let a = summarize(&mut conn, None, select(&key, Some(1), 0))?;
            assert_eq!(
                (a.totals.calls, a.totals.remote_calls, a.totals.output),
                (2, 1, 6)
            );
            Ok(())
        })
        .await
        .unwrap();
}
