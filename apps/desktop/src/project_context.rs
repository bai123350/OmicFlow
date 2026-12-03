//! User-approved instructions, frozen independently for each desktop project and chat.
mod files;
pub(crate) use files::open_file as open_regular_project_file;
#[cfg(test)]
mod tests;

use crate::{
    models::{self, CredentialSnapshot},
    projects::ProjectStore,
    storage::{chat::ChatStore, sessions},
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use tauri::State;

const MAX_BYTES: usize = 4096;
const TABLES: &str = "CREATE TABLE IF NOT EXISTS desktop_project_instructions (
    project TEXT PRIMARY KEY, revision INTEGER NOT NULL, text TEXT NOT NULL, source TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS desktop_session_instructions (
    project TEXT NOT NULL, session_id INTEGER NOT NULL, revision INTEGER NOT NULL, text TEXT NOT NULL,
    PRIMARY KEY(project,session_id));";

#[derive(Clone, Copy, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    #[default]
    Settings,
    Agents,
    Wisp,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Agents => "agents",
            Self::Wisp => "wisp",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct ContextView {
    text: String,
    source: String,
    revision: i64,
    session_id: i64,
    session_revision: Option<i64>,
    masked: bool,
}

fn validate(text: &str) -> Result<(), String> {
    if text.len() > MAX_BYTES
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("项目指令需要是 4 KiB 以内的普通文本。".into());
    }
    if models::contains_provider_key(text) {
        return Err("请先从项目指令中移除凭据。".into());
    }
    Ok(())
}

fn current(conn: &Connection, project: &str) -> rusqlite::Result<(i64, String, String)> {
    Ok(conn
        .query_row(
            "SELECT revision,text,source FROM desktop_project_instructions WHERE project=?1",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .unwrap_or_else(|| (0, String::new(), Source::Settings.label().into())))
}

fn transaction<T>(
    conn: &mut Connection,
    expected: Option<i64>,
    action: impl FnOnce(&Transaction, i64) -> Result<T, String>,
) -> Result<T, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    sessions::initialize(&tx).map_err(db_error)?;
    tx.execute_batch(TABLES).map_err(db_error)?;
    let id: i64 = tx
        .query_row(
            "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if expected.is_some_and(|expected| expected != id) {
        return Err("活动会话已改变，请重新打开项目指令。".into());
    }
    let value = action(&tx, id)?;
    tx.commit().map_err(db_error)?;
    Ok(value)
}

fn db_error(error: rusqlite::Error) -> String {
    format!("访问项目指令失败：{error}")
}

fn view(conn: &Connection, project: &str, id: i64) -> Result<ContextView, String> {
    let (revision, mut text, source) = current(conn, project).map_err(db_error)?;
    let masked = models::contains_provider_key(&text);
    if masked {
        text.clear();
    }
    let session_revision = conn
        .query_row(
            "SELECT revision FROM desktop_session_instructions WHERE project=?1 AND session_id=?2",
            params![project, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    Ok(ContextView {
        text,
        source,
        revision,
        session_id: id,
        session_revision,
        masked,
    })
}

fn store_rules(
    conn: &Connection,
    project: &str,
    expected: i64,
    text: &str,
    source: Source,
) -> Result<(), String> {
    validate(text)?;
    let (revision, old, old_source) = current(conn, project).map_err(db_error)?;
    if revision != expected {
        return Err("项目指令已被其他窗口更新，请重新读取再保存。".into());
    }
    let source = if text.is_empty() {
        Source::Settings
    } else {
        source
    };
    if old == text && old_source == source.label() {
        return Ok(());
    }
    conn.execute("INSERT INTO desktop_project_instructions(project,revision,text,source) VALUES(?1,?2,?3,?4)
        ON CONFLICT(project) DO UPDATE SET revision=excluded.revision,text=excluded.text,source=excluded.source",
        params![project,revision+1,text,source.label()]).map_err(db_error)?;
    Ok(())
}

fn pin(conn: &Connection, project: &str, session: i64, reload: bool) -> Result<String, String> {
    let (revision, text, _) = current(conn, project).map_err(db_error)?;
    conn.execute(
        "INSERT INTO desktop_session_instructions(project,session_id,revision,text) VALUES(?1,?2,?3,?4)
        ON CONFLICT(project,session_id) DO UPDATE SET revision=excluded.revision,text=excluded.text WHERE ?5",
        params![project,session,revision,text,reload],
    ).map_err(db_error)?;
    conn.query_row(
        "SELECT text FROM desktop_session_instructions WHERE project=?1 AND session_id=?2",
        params![project, session],
        |r| r.get(0),
    )
    .map_err(db_error)
}

tokio::task_local! { static INSTRUCTIONS: String; }

pub(crate) async fn scope<T>(
    store: &ChatStore,
    project: Option<&str>,
    session_id: Option<i64>,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let Some(project) = project.filter(|s| !s.is_empty()) else {
        return work.await;
    };
    let project = project.to_owned();
    let instructions = store
        .run(move |mut c| transaction(&mut c, session_id, |tx, id| pin(tx, &project, id, false)))
        .await?;
    INSTRUCTIONS.scope(instructions, work).await
}

pub(crate) fn attach(context: &mut Value, keys: &CredentialSnapshot) -> Result<bool, String> {
    INSTRUCTIONS
        .try_with(|text| {
            if text.is_empty() {
                return Ok(false);
            }
            if keys.contains_key(text) {
                return Err("当前会话的项目指令含凭据，请清除后重新载入。".into());
            }
            context
                .as_object_mut()
                .ok_or("模型上下文格式无效。")?
                .insert("project_instructions".into(), json!(text));
            Ok(true)
        })
        .unwrap_or(Ok(false))
}

#[tauri::command]
pub(crate) async fn get_project_context(
    project_path: String,
    session_id: Option<i64>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<ContextView, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut c| transaction(&mut c, session_id, |tx, id| view(tx, &project_path, id)))
        .await
}

#[tauri::command]
pub(crate) async fn save_project_context(
    project_path: String,
    session_id: Option<i64>,
    revision: i64,
    text: String,
    source: Source,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<ContextView, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut c| {
            transaction(&mut c, session_id, |tx, id| {
                store_rules(tx, &project_path, revision, text.trim(), source)?;
                view(tx, &project_path, id)
            })
        })
        .await
}

#[tauri::command]
pub(crate) async fn reload_project_context(
    project_path: String,
    session_id: i64,
    revision: i64,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<ContextView, String> {
    projects.registered_name(project_path.clone()).await?;
    store
        .run(move |mut c| {
            transaction(&mut c, Some(session_id), |tx, id| {
                if current(tx, &project_path).map_err(db_error)?.0 != revision {
                    return Err("项目指令已改变，请重新读取后再载入。".into());
                }
                pin(tx, &project_path, id, true)?;
                view(tx, &project_path, id)
            })
        })
        .await
}

#[tauri::command]
pub(crate) async fn preview_project_context_file(
    project_path: String,
    source: Source,
    projects: State<'_, ProjectStore>,
) -> Result<String, String> {
    projects.registered_name(project_path.clone()).await?;
    tauri::async_runtime::spawn_blocking(move || {
        files::preview(std::path::Path::new(&project_path), source)
    })
    .await
    .map_err(|_| "读取项目指令文件失败。".to_string())?
}
