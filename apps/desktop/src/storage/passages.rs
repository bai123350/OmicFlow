//! Optional local reading material. Never appended to model requests or exports.
use super::{chat::ChatStore, report_exports::active_session};
use crate::{models::CredentialSnapshot, projects::ProjectStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::State;

const MISSING: &str = "未找到获授权的原文，可能已过期、撤回或清理。请重新检索。";
const LIMIT: usize = 128;
pub(crate) const BYTES: usize = 4 * 1024 * 1024;

fn db(e: rusqlite::Error) -> String {
    format!("原文回读失败：{e}")
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("
    CREATE TABLE IF NOT EXISTS passage_grants(
        project TEXT NOT NULL, session INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
        expires INTEGER NOT NULL, PRIMARY KEY(project,session));
    CREATE TABLE IF NOT EXISTS saved_passages(
        id TEXT PRIMARY KEY, project TEXT NOT NULL, session INTEGER NOT NULL,
        info TEXT NOT NULL, body TEXT NOT NULL, digest TEXT NOT NULL, chars INTEGER NOT NULL,
        reads INTEGER NOT NULL DEFAULT 0, last_offset INTEGER, last_count INTEGER, accessed INTEGER,
        FOREIGN KEY(project,session) REFERENCES passage_grants(project,session) ON DELETE CASCADE);
    CREATE INDEX IF NOT EXISTS passage_scope ON saved_passages(project,session);").map_err(db)?;
    expire(conn)
}

fn expire(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM passage_grants WHERE expires<=unixepoch()", [])
        .map_err(db)?;
    Ok(())
}

pub(super) fn clear(conn: &Connection, session: i64) -> Result<(), String> {
    conn.execute("DELETE FROM passage_grants WHERE session=?1", [session])
        .map_err(db)?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Material {
    pub number: usize,
    pub title: String,
    pub address: String,
    pub level: String,
    #[serde(skip)]
    pub text: String,
}
pub(crate) struct Batch {
    pub project: String,
    pub session: Option<i64>,
    pub origin: String,
    pub items: Vec<Material>,
}

fn grant(conn: &Connection, project: &str, session: i64) -> Result<Option<i64>, String> {
    conn.query_row("SELECT expires FROM passage_grants WHERE project=?1 AND session=?2 AND expires>unixepoch()",
        params![project,session],|r| r.get(0)).optional().map_err(db)
}

fn fingerprint(
    project: &str,
    session: i64,
    expires: i64,
    id: &str,
    info: &str,
    body: &str,
) -> String {
    let mut hash = Sha256::new();
    hash.update(json!([project, session, expires, id, info]).to_string());
    hash.update(body);
    format!("{:x}", hash.finalize())
}

pub(super) fn save(conn: &Connection, batch: Batch) -> Result<(), String> {
    let project = batch.project;
    let session = active_session(conn, batch.session)?;
    let Some(expires) = grant(conn, &project, session)? else {
        return Ok(());
    };
    let keys = CredentialSnapshot::read();
    let mut total = 0;
    for item in batch.items.into_iter().take(LIMIT) {
        let info = json!({"origin":batch.origin,"source":item}).to_string();
        let bytes = info.len() + item.text.len();
        if total + bytes > BYTES
            || item.text.trim().is_empty()
            || keys.contains_key(&info)
            || keys.contains_key(&item.text)
        {
            continue;
        }
        total += bytes;
        // Even a repeated or absent upstream call id must never replace another result.
        let id = uuid::Uuid::new_v4().to_string();
        let digest = fingerprint(&project, session, expires, &id, &info, &item.text);
        conn.execute(
            "INSERT INTO saved_passages(id,project,session,info,body,digest,chars)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                project,
                session,
                info,
                item.text,
                digest,
                item.text.chars().count()
            ],
        )
        .map_err(db)?;
    }
    conn.execute("DELETE FROM saved_passages WHERE rowid IN (
            SELECT rid FROM (SELECT rowid rid,row_number() OVER (ORDER BY rowid DESC) n,
                sum(length(CAST(body AS BLOB))+length(CAST(info AS BLOB))) OVER (ORDER BY rowid DESC) bytes
                FROM saved_passages WHERE project=?1 AND session=?2)
            WHERE n>?3 OR bytes>?4)",params![project,session,LIMIT,BYTES]).map_err(db)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    List,
    Allow {
        days: u32,
    },
    Revoke,
    Read {
        id: String,
        digest: String,
        offset: usize,
        count: usize,
    },
}
fn apply(
    conn: &Connection,
    project: &str,
    session: i64,
    request: Request,
) -> Result<Value, String> {
    active_session(conn, Some(session))?;
    expire(conn)?;
    match request {
        Request::Allow { days } => {
            if !matches!(days, 1 | 7 | 30) {
                return Err("请选择有效保存期限。".into());
            }
            conn.execute(
                "INSERT INTO passage_grants VALUES(?1,?2,unixepoch()+?3)",
                params![project, session, days * 86400],
            )
            .map_err(db)?;
        }
        Request::Revoke => {
            conn.execute(
                "DELETE FROM passage_grants WHERE project=?1 AND session=?2",
                params![project, session],
            )
            .map_err(db)?;
        }
        Request::List => {}
        Request::Read {
            id,
            digest,
            offset,
            count,
        } => {
            let expires = grant(conn, project, session)?.ok_or(MISSING)?;
            let (info,text):(String,String)=conn.query_row("SELECT info,body FROM saved_passages WHERE id=?1 AND project=?2 AND session=?3 AND digest=?4",
                params![id,project,session,digest],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db)?.ok_or(MISSING)?;
            let keys = CredentialSnapshot::read();
            if fingerprint(project, session, expires, &id, &info, &text) != digest
                || keys.contains_key(&text)
                || keys.contains_key(&info)
            {
                return Err("原文完整性或敏感信息校验失败。".into());
            }
            if !(1..=2000).contains(&count) || offset >= text.chars().count() {
                return Err("所选字符范围无效。".into());
            }
            let page: String = text.chars().skip(offset).take(count).collect();
            let end = offset + page.chars().count();
            conn.execute("UPDATE saved_passages SET reads=reads+1,last_offset=?2,last_count=?3,accessed=unixepoch() WHERE id=?1",
                params![id,offset,end-offset]).map_err(db)?;
            return Ok(json!({"text":page,"offset":offset,"end":end,"expires":expires}));
        }
    }
    let expires = grant(conn, project, session)?;
    let mut items = Vec::new();
    if expires.is_some() {
        let keys = CredentialSnapshot::read();
        let mut statement=conn.prepare("SELECT id,info,digest,chars,reads,last_offset,last_count,accessed FROM saved_passages
            WHERE project=?1 AND session=?2 ORDER BY rowid DESC").map_err(db)?;
        let mut rows = statement.query(params![project, session]).map_err(db)?;
        while let Some(r) = rows.next().map_err(db)? {
            let info: String = r.get(1).map_err(db)?;
            if keys.contains_key(&info) {
                continue;
            }
            let info: Value = serde_json::from_str(&info).map_err(|_| "原文索引已损坏。")?;
            items.push(json!({"id":r.get::<_,String>(0).map_err(db)?,"info":info,"digest":r.get::<_,String>(2).map_err(db)?,
                "chars":r.get::<_,usize>(3).map_err(db)?,"reads":r.get::<_,usize>(4).map_err(db)?,
                "offset":r.get::<_,Option<usize>>(5).map_err(db)?,"count":r.get::<_,Option<usize>>(6).map_err(db)?,
                "accessed":r.get::<_,Option<i64>>(7).map_err(db)?}));
        }
    }
    Ok(json!({"expires":expires,"items":items}))
}

#[tauri::command]
pub(crate) async fn research_passages(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let result = apply(&tx, &project_path, session_id, request)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
        .await
}

#[cfg(test)]
mod tests;
