use super::catalog::db;
use super::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS desktop_hypothesis_plans(
        id TEXT PRIMARY KEY,project TEXT,session_id INTEGER,phenomenon TEXT,requested_base TEXT,bound_base TEXT,body TEXT);
        CREATE INDEX IF NOT EXISTS desktop_hypothesis_scope ON desktop_hypothesis_plans(project,session_id);
        CREATE TABLE IF NOT EXISTS desktop_hypothesis_limits(
            id TEXT PRIMARY KEY REFERENCES desktop_hypothesis_plans(id) ON DELETE CASCADE, settings TEXT NOT NULL
        );").map_err(db)
}
pub(crate) fn clear_active(conn: &Connection) -> Result<(), String> {
    initialize(conn)?;
    conn.execute(
        "DELETE FROM desktop_hypothesis_limits WHERE id IN (SELECT id FROM desktop_hypothesis_plans
        WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL))",
        [],
    )
    .map_err(db)?;
    conn.execute("UPDATE desktop_hypothesis_plans SET project=NULL,session_id=NULL,phenomenon=NULL,requested_base=NULL,bound_base=NULL,body=NULL
        WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)",[]).map_err(db)?;
    Ok(())
}
fn decode(raw: String) -> Result<Plan, String> {
    serde_json::from_str(&raw).map_err(|_| "本机保存的竞争假设计划无法读取。".into())
}
pub(super) enum Bound {
    Completed(Box<Plan>),
    Pending(Option<String>),
}
pub(super) async fn reserve(
    store: &ChatStore,
    project: &str,
    session: i64,
    id: &str,
    phenomenon: &str,
    baseline: Option<&str>,
    limits: &Limits,
) -> Result<Bound, String> {
    let settings = limits.binding()?;
    let project = catalog::project_key(project)?;
    records::check_id(id)?;
    if let Some(base) = baseline.filter(|b| *b != "latest") {
        records::check_id(base)?;
    }
    let (id, phenomenon, baseline) = (
        id.to_owned(),
        phenomenon.to_owned(),
        baseline.map(str::to_owned),
    );
    store.run(move |mut conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        initialize(&tx)?;
        records::check_active(&tx, session)?;
        let previous = tx.query_row(
            "SELECT project IS ?2 AND session_id IS ?3 AND phenomenon IS ?4 AND requested_base IS ?5
                 AND (SELECT settings FROM desktop_hypothesis_limits WHERE id=?1) IS ?6, bound_base, body
             FROM desktop_hypothesis_plans WHERE id=?1",
            params![id, project, session, phenomenon, baseline, settings],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
        ).optional().map_err(db)?;
        if let Some((same, base, body)) = previous {
            if !same {
                return Err("该编号不能用于当前项目、会话或不同的现象、基线和测量约束。".into());
            }
            return match body {
                Some(json) => Ok(Bound::Completed(Box::new(decode(json)?))),
                None => Ok(Bound::Pending(base)),
            };
        }
        records::initialize(&tx)?;
        let base = if let Some(choice) = baseline.as_deref() {
            let found = tx.query_row(
                "SELECT run_id FROM desktop_experiment_runs WHERE project=?1 AND session_id=?2
                 AND (?3='latest' OR run_id=?3) AND json_extract(receipt,'$.status')='succeeded'
                 AND length(json_extract(receipt,'$.input_sha256'))=64
                 AND json_extract(receipt,'$.script_sha256')=json_extract(spec,'$.recipe.script_sha256')
                 AND EXISTS (SELECT 1 FROM json_each(receipt,'$.metrics'))
                 ORDER BY rowid DESC LIMIT 1",
                params![project, session, choice], |r| r.get::<_, String>(0),
            ).optional().map_err(db)?;
            if choice != "latest" && found.is_none() {
                return Err("本会话中没有这条带实测指标的已核验基线。".into());
            }
            found
        } else {
            None
        };
        tx.execute(
            "INSERT INTO desktop_hypothesis_plans(id,project,session_id,phenomenon,requested_base,bound_base)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, project, session, phenomenon, baseline, base],
        ).map_err(db)?;
        if let Some(settings) = settings {
            tx.execute("INSERT INTO desktop_hypothesis_limits(id,settings) VALUES(?1,?2)",params![id,settings]).map_err(db)?;
        }
        // Record ownership before the model call. A task may finish after the
        // researcher has selected another study in this same project and chat.
        crate::storage::studies::pin_hypothesis(&tx, &project, session, &id, &phenomenon)?;
        tx.commit().map_err(db)?;
        Ok(Bound::Pending(base))
    }).await
}
pub(super) async fn finish(store: &ChatStore, plan: Plan) -> Result<Plan, String> {
    let body = serde_json::to_string(&plan).map_err(|e| e.to_string())?;
    store.run(move |mut conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        records::check_active(&tx, plan.session_id)?;
        let changed = tx.execute(
            "UPDATE desktop_hypothesis_plans SET body=?1 WHERE id=?2 AND project=?3 AND session_id=?4 AND body IS NULL",
            params![body, plan.plan_id, plan.project, plan.session_id],
        ).map_err(db)?;
        if changed == 0 {
            return read(&tx, &plan.project, plan.session_id, &plan.plan_id);
        }
        crate::storage::studies::record_hypothesis(&tx, &plan.project, plan.session_id, &plan.plan_id)?;
        tx.commit().map_err(db)?;
        Ok(plan)
    }).await
}
fn read(conn: &Connection, project: &str, session: i64, id: &str) -> Result<Plan, String> {
    let body = conn.query_row(
        "SELECT body FROM desktop_hypothesis_plans WHERE id=?1 AND project=?2 AND session_id=?3 AND body IS NOT NULL",
        params![id, project, session], |r| r.get(0),
    ).optional().map_err(db)?.ok_or("此项目会话中没有这条已保存的竞争假设计划。")?;
    decode(body)
}
pub(crate) async fn get(
    store: &ChatStore,
    project: &str,
    session: i64,
    id: &str,
) -> Result<Plan, String> {
    records::check_id(id)?;
    let (project, id) = (project.to_owned(), id.to_owned());
    store
        .run(move |conn| {
            initialize(&conn)?;
            records::check_active(&conn, session)?;
            read(&conn, &project, session, &id)
        })
        .await
}
pub(super) async fn history(
    store: &ChatStore,
    project: &str,
    session: i64,
) -> Result<Vec<Plan>, String> {
    let project = project.to_owned();
    store.run(move |conn| {
        initialize(&conn)?;
        records::check_active(&conn, session)?;
        let mut stmt = conn.prepare(
            "SELECT body FROM desktop_hypothesis_plans WHERE project=?1 AND session_id=?2 AND body IS NOT NULL ORDER BY rowid DESC"
        ).map_err(db)?;
        let rows = stmt.query_map(params![project, session], |r| r.get(0)).map_err(db)?;
        rows.map(|r| decode(r.map_err(db)?)).collect()
    }).await
}

#[tokio::test]
async fn pending_hypothesis_keeps_its_original_study_when_selection_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let id = uuid::Uuid::new_v4().to_string();
    reserve(&store, "P", 1, &id, "Observation", None, &Limits::default())
        .await
        .unwrap();
    let original = store.run(|conn| {
        let id = conn.query_row(
            "SELECT study FROM desktop_study_versions WHERE kind='hypothesis' AND json_extract(body,'$.pending')=1",
            [],|r|r.get::<_,i64>(0)
        ).map_err(db)?;
        conn.execute("INSERT INTO desktop_studies(project,title) VALUES('P','Second')",[]).map_err(db)?;
        conn.execute("UPDATE desktop_study_selection SET study=?1 WHERE session=1",[conn.last_insert_rowid()]).map_err(db)?;
        Ok(id)
    }).await.unwrap();
    finish(
        &store,
        Plan {
            plan_id: id,
            project: "P".into(),
            session_id: 1,
            phenomenon: "Observation".into(),
            baseline_id: None,
            explanations: vec![],
            selected: None,
            alternatives: vec![],
            missing: vec!["No data".into()],
            literature: None,
            limits: Limits::default(),
        },
    )
    .await
    .unwrap();
    store.run(move |conn| {
        let saved = conn.query_row("SELECT study FROM desktop_study_versions WHERE kind='hypothesis' AND json_extract(body,'$.plan_id') IS NOT NULL",[],|r|r.get::<_,i64>(0)).map_err(db)?;
        assert_eq!(saved,original);
        Ok(())
    }).await.unwrap();
}
