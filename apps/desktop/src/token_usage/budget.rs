use super::{detail, Local, RequestScope, SCOPE};
use crate::{projects::ProjectStore, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use tauri::State;

#[cfg(test)]
mod tests;

const LIMIT: &str = "本项目今日剩余模型请求额度不足，本次请求组未发送。";
const STALE: &str = "预留额度已过期或项目已变化，请核对后重试。";
tokio::task_local! {static GROUP:String;}

fn db(e: rusqlite::Error) -> String {
    format!("无法核对模型请求额度，本次停止发送：{e}")
}

fn today() -> String {
    Local::now().date_naive().to_string()
}

fn schema(c: &Connection) -> Result<(), String> {
    detail::schema(c)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS project_request_limits(scope_key TEXT PRIMARY KEY,requests INTEGER NOT NULL CHECK(requests>0));
        CREATE TABLE IF NOT EXISTS model_reservations(id TEXT PRIMARY KEY,scope_key TEXT NOT NULL,day TEXT NOT NULL,remaining INTEGER NOT NULL CHECK(remaining>=0));
        CREATE INDEX IF NOT EXISTS model_reservation_scope ON model_reservations(scope_key,day);
        CREATE INDEX IF NOT EXISTS model_daily_usage ON model_usage(scope_key,day);").map_err(db)?;
    for (name, kind) in [("request_state", "TEXT"), ("estimated_input", "INTEGER")] {
        if !c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_usage') WHERE name=?1)",
                [name],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db)?
        {
            c.execute_batch(&format!("ALTER TABLE model_usage ADD COLUMN {name} {kind}"))
                .map_err(db)?;
        }
    }
    Ok(())
}

pub(super) fn attribution(project: Option<&str>) -> (Option<String>, Option<String>) {
    // Resolve local aliases in the same way as the project's model permissions.
    let canonical = project.map(|path| crate::project_permissions::project_key(path.to_owned()));
    let project = canonical.as_deref();
    let (key, label) = detail::project(project);
    // A legacy internal scope can have a stable id without a displayable path.
    // Give it a separate opaque key so it still participates in atomic accounting.
    if key.is_none() {
        if let Some(id) = project.filter(|s| !s.is_empty()) {
            use sha2::{Digest, Sha256};
            return (
                Some(format!("{:x}", Sha256::digest(format!("scope\0{id}")))),
                None,
            );
        }
    }
    (key, label)
}

fn key(project: Option<&str>) -> Result<String, String> {
    attribution(project)
        .0
        .ok_or_else(|| "无法识别模型请求所属项目。".into())
}

fn cap(c: &Connection, scope: &str) -> Result<Option<usize>, String> {
    c.query_row(
        "SELECT requests FROM project_request_limits WHERE scope_key=?1",
        [scope],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

fn reserved(c: &Connection, scope: &str, day: &str) -> Result<usize, String> {
    c.query_row(
        "SELECT coalesce(sum(remaining),0) FROM model_reservations WHERE scope_key=?1 AND day=?2",
        params![scope, day],
        |r| r.get(0),
    )
    .map_err(db)
}

// Always called under BEGIN IMMEDIATE. The existing usage rows include legacy calls,
// unconfirmed sends, retries, and calls from other processes sharing the same database.
fn check(c: &Connection, scope: &str, day: &str, n: usize) -> Result<(), String> {
    if let Some(max) = cap(c, scope)? {
        let sent: usize = c
            .query_row(
                "SELECT count(*) FROM model_usage WHERE scope_key=?1 AND day=?2",
                params![scope, day],
                |r| r.get(0),
            )
            .map_err(db)?;
        if sent + reserved(c, scope, day)? + n > max {
            return Err(LIMIT.into());
        }
    }
    Ok(())
}

fn reserve(c: &Connection, scope: &str, day: &str, id: &str, n: usize) -> Result<(), String> {
    schema(c)?;
    check(c, scope, day, n)?;
    c.execute("DELETE FROM model_reservations WHERE day<?1", [day])
        .map_err(db)?;
    c.execute(
        "INSERT INTO model_reservations(id,scope_key,day,remaining) VALUES(?1,?2,?3,?4)",
        params![id, scope, day, n],
    )
    .map_err(db)?;
    Ok(())
}

pub(super) fn group_id() -> Option<String> {
    GROUP.try_with(Clone::clone).ok()
}

pub(super) fn dispatch(
    c: &Connection,
    scope: Option<&str>,
    day: &str,
    group: Option<&str>,
) -> Result<(), String> {
    schema(c)?;
    let scope = scope.ok_or(STALE)?;
    if let Some(group) = group {
        if c.execute("UPDATE model_reservations SET remaining=remaining-1 WHERE id=?1 AND scope_key=?2 AND day=?3 AND remaining>0",
            params![group,scope,day]).map_err(db)?!=1{return Err(STALE.into());}
    } else {
        check(c, scope, day, 1)?;
    }
    Ok(())
}

async fn start_group(scope: &RequestScope, n: usize) -> Result<String, String> {
    let path = scope.project.clone();
    let id = uuid::Uuid::new_v4().to_string();
    scope
        .store
        .run(move |mut c| {
            let project = key(path.as_deref())?;
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            reserve(&tx, &project, &today(), &id, n)?;
            tx.commit().map_err(db)?;
            Ok(id)
        })
        .await
}

/// Reserve the entire set before polling any of its futures. Only slots that never
/// reached the dispatch transaction may be returned on normal completion or error.
pub(crate) async fn group<F: Future>(n: usize, work: F) -> Result<F::Output, String> {
    let Ok(scope) = SCOPE.try_with(Clone::clone) else {
        return Ok(work.await);
    };
    if n < 2 {
        return Ok(work.await);
    }
    let id = start_group(&scope, n).await?;
    let result = GROUP.scope(id.clone(), work).await;
    scope
        .store
        .run(move |c| {
            c.execute("DELETE FROM model_reservations WHERE id=?1", [id])
                .map_err(db)?;
            Ok(())
        })
        .await?;
    Ok(result)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Read,
    Set { limit: u32 },
    Disable,
    Release { reservation: String },
}

fn update(c: &Connection, project: &str, request: Request) -> Result<Value, String> {
    schema(c)?;
    let scope = key(Some(project))?;
    let day = today();
    match request{
        Request::Read=>{},
        Request::Set{limit}=>{
            if limit==0{return Err("请填写正整数，或单独关闭上限。".into());}
            c.execute("INSERT OR REPLACE INTO project_request_limits(scope_key,requests) VALUES(?1,?2)",params![scope,limit]).map_err(db)?;
        },
        Request::Disable=>{
            c.execute("DELETE FROM project_request_limits WHERE scope_key=?1",[&scope]).map_err(db)?;
        },
        Request::Release{reservation}=>{
            if c.execute("DELETE FROM model_reservations WHERE scope_key=?1 AND day=?2 AND id=?3 AND remaining>0",params![scope,day,reservation]).map_err(db)?!=1{return Err(STALE.into());}
        }
    }
    let mut stmt=c.prepare("SELECT id,remaining FROM model_reservations WHERE scope_key=?1 AND day=?2 AND remaining>0 ORDER BY rowid").map_err(db)?;
    let holds = stmt
        .query_map(params![scope, day], |r| {
            Ok(json!({"id":r.get::<_,String>(0)?,"remaining":r.get::<_,usize>(1)?}))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db)?;
    let mut result=c.query_row("SELECT count(*),count(*) FILTER (WHERE request_state='dispatched'),
        count(*) FILTER (WHERE request_state='settled'),count(*) FILTER (WHERE request_state='unconfirmed' OR request_state IS NULL),
        sum(estimated_input),sum(input),sum(output),count(input),count(output)
        FROM model_usage WHERE scope_key=?1 AND day=?2",params![scope,day],|r|Ok(json!({
            "sent":r.get::<_,u64>(0)?,"dispatched":r.get::<_,u64>(1)?,"settled":r.get::<_,u64>(2)?,
            "unconfirmed":r.get::<_,u64>(3)?,"estimated":r.get::<_,Option<u64>>(4)?,
            "input":r.get::<_,Option<u64>>(5)?,"output":r.get::<_,Option<u64>>(6)?,
            "input_reports":r.get::<_,u64>(7)?,"output_reports":r.get::<_,u64>(8)?
        }))).map_err(db)?;
    result["limit"] = json!(cap(c, &scope)?);
    result["day"] = json!(day);
    result["reserved"] = json!(reserved(c, &scope, &day)?);
    result["holds"] = json!(holds);
    Ok(result)
}

#[tauri::command]
pub(crate) async fn project_model_budget(
    project_path: String,
    request: Request,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let value = update(&tx, &project_path, request)?;
            tx.commit().map_err(db)?;
            Ok(value)
        })
        .await
}
