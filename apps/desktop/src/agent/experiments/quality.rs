//! Reproducible offline checks, scoped observations and human-approved cases.
//! The UI never submits scores or observed tool calls.
use super::*;
use crate::storage::studies;
use catalog::db;
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::Value;
use sha2::{Digest, Sha256};
use studies::regression;

mod benchmark;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read {
        before: Option<i64>,
    },
    Evaluate {
        study: Option<i64>,
        nonce: String,
    },
    SaveCase {
        study: i64,
        change: regression::Change,
    },
    ReviewOverlap {
        review: regression::overlap::Review,
    },
}

fn stamp(
    project: &str,
    session: i64,
    study: Option<i64>,
    id: &str,
    created: &str,
    body: &str,
) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(project, session, study, id, created, body)).unwrap())
    )
}

fn run(c: &Connection, project: &str, session: i64, request: Request) -> Result<Value, String> {
    records::check_active(c, session)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_quality_history(
        seq INTEGER PRIMARY KEY, project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER,
        nonce TEXT NOT NULL UNIQUE,created TEXT NOT NULL,body TEXT NOT NULL,hash TEXT NOT NULL,
        FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE);
        CREATE INDEX IF NOT EXISTS desktop_quality_scope ON desktop_quality_history(project,session,study,seq);").map_err(db)?;
    let current = studies::selected(c, project, session, false)?;
    let before = match request {
        Request::Read { before } => before,
        Request::ReviewOverlap { review } => {
            if Some(review.study) != current {
                return Err("课题已切换，请刷新后重试。".into());
            }
            regression::overlap::review(c, project, session, review)?;
            None
        }
        Request::SaveCase { study, change } => {
            if Some(study) != current {
                return Err("课题已切换，请刷新后重试。".into());
            }
            regression::save(c, project, session, study, change)?;
            None
        }
        Request::Evaluate { study, nonce } => {
            records::check_id(&nonce)?;
            if study != current {
                return Err("课题已切换，请刷新后重试。".into());
            }
            let created = chrono::Utc::now().to_rfc3339();
            let cases = regression::current(c, project, session, current)?;
            let body = json!({
                "build":env!("CARGO_PKG_VERSION"),
                "benchmark":benchmark::run()?,
                "replay":cases.iter().map(regression::Case::report).collect::<Vec<_>>(),
                "overlap":regression::overlap::audit(c,project,session,current,&cases)?,
                "manuscript":studies::manuscripts::coverage(c,project)?,
                "protocols":preregistration::audit(c,project,session)?,
                "screening":studies::screening::audit(c,project,session)?,
                "matrix":studies::matrix::coverage(c,project,session)?,
            })
            .to_string();
            let hash = stamp(project, session, study, &nonce, &created, &body);
            c.execute(
                "INSERT INTO desktop_quality_history(project,session,study,nonce,created,body,hash)
                VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(nonce) DO NOTHING",
                params![project, session, study, nonce, created, body, hash],
            )
            .map_err(db)?;
            None
        }
    };
    let mut q = c
        .prepare(
            "SELECT seq,nonce,created,body,hash FROM desktop_quality_history
        WHERE project=?1 AND session=?2 AND study IS ?3 AND (?4 IS NULL OR seq<?4)
        ORDER BY seq DESC LIMIT 11",
        )
        .map_err(db)?;
    let mut list = q
        .query(params![project, session, current, before])
        .map_err(db)?;
    let mut history = vec![];
    let mut more = false;
    while let Some(r) = list.next().map_err(db)? {
        if history.len() == 10 {
            more = true;
            break;
        }
        let seq: i64 = r.get(0).map_err(db)?;
        let nonce: String = r.get(1).map_err(db)?;
        let created: String = r.get(2).map_err(db)?;
        let body: String = r.get(3).map_err(db)?;
        let hash: String = r.get(4).map_err(db)?;
        if hash != stamp(project, session, current, &nonce, &created, &body) {
            history.push(json!({"id":seq,"invalid":true}));
            continue;
        }
        let mut entry: Value = serde_json::from_str(&body).map_err(|_| "评估历史无法读取。")?;
        entry["id"] = json!(seq);
        entry["created"] = json!(created);
        history.push(entry);
    }
    let cases = regression::current(c, project, session, current)?;
    Ok(json!({"study":current,"history":history,"more":more,
        "cases":cases,"overlap":regression::overlap::audit(c,project,session,current,&cases)?,
        "sources":regression::sources(c,project,session,current)?}))
}

#[tauri::command]
pub(crate) async fn research_quality(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let data = run(&tx, &project_path, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(data)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quality_keeps_aggregates_scoped_and_tamper_evident() {
        let c = crate::storage::test_connection();
        let (id, _) = studies::screening::fixture(&c);
        let nonce = uuid::Uuid::new_v4().to_string();
        let assess = || {
            run(
                &c,
                "A",
                1,
                Request::Evaluate {
                    study: Some(id),
                    nonce: nonce.clone(),
                },
            )
        };
        let first = assess().unwrap();
        let report = &first["history"][0];
        assert_eq!(report["screening"]["total"], 1);
        assert_eq!(report["screening"]["decided"], 1);
        assert!(report["manuscript"].is_null());
        assert_eq!(report["benchmark"]["total"], 23);
        assert!(!report.to_string().contains("12.5 mg"));
        assert_eq!(first, assess().unwrap());
        assert_eq!(
            run(&c, "B", 1, Request::Read { before: None }).unwrap()["history"],
            json!([])
        );
        assert!(run(&c, "A", 2, Request::Read { before: None }).is_err());
        assert!(run(&c, "A", 1, Request::Evaluate { study: None, nonce }).is_err());
        c.execute("UPDATE desktop_quality_history SET body='{}'", [])
            .unwrap();
        let read = run(&c, "A", 1, Request::Read { before: None }).unwrap();
        assert_eq!(read["history"][0]["invalid"], true);
    }
}
