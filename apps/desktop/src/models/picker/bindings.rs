use super::{ModelProvider, ModelSelection};
use rusqlite::{params, Connection, OptionalExtension};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS desktop_model_defaults (
    id INTEGER PRIMARY KEY CHECK(id=1), selection TEXT
); CREATE TABLE IF NOT EXISTS desktop_session_models (
    session_id INTEGER PRIMARY KEY, selection TEXT NOT NULL
);";

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    crate::storage::sessions::initialize(conn).map_err(|e| e.to_string())?;
    conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    // Keep the existing app-wide choice for old sessions on their first use.
    // The sentinel row prevents later model edits from triggering migration again.
    let migrated = conn
        .execute(
            "INSERT OR IGNORE INTO desktop_model_defaults(id, selection)
        VALUES(1, (SELECT selection FROM chat_model_preference WHERE id=1))",
            [],
        )
        .map_err(|e| e.to_string())?;
    if migrated != 0 {
        conn.execute("INSERT OR IGNORE INTO desktop_session_models(session_id, selection)
            SELECT s.id, d.selection FROM desktop_chat_sessions s CROSS JOIN desktop_model_defaults d
            WHERE d.id=1 AND d.selection IS NOT NULL", []).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn decode(raw: Option<String>) -> Result<Option<ModelSelection>, String> {
    raw.map(|value| {
        serde_json::from_str(&value)
            .map_err(|_| "已保存的模型选择格式无效，请重新选择。".to_owned())
    })
    .transpose()
}

pub(super) fn active(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
        [],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub(super) fn preferred(conn: &Connection) -> Result<Option<ModelSelection>, String> {
    let value = conn
        .query_row(
            "SELECT selection FROM desktop_model_defaults WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    decode(value)
}

pub(super) fn for_session(
    conn: &Connection,
    session: i64,
) -> Result<Option<ModelSelection>, String> {
    let row = conn
        .query_row(
            "SELECT b.selection FROM desktop_chat_sessions s
        LEFT JOIN desktop_session_models b ON b.session_id=s.id WHERE s.id=?1",
            [session],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("会话不存在，无法读取模型选择。")?;
    decode(row)
}

pub(super) fn bind(conn: &Connection, session: i64, selection: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO desktop_session_models(session_id, selection) VALUES(?1, ?2)
        ON CONFLICT(session_id) DO UPDATE SET selection=excluded.selection",
        params![session, selection],
    )
    .map_err(|e| format!("保存会话模型失败：{e}"))?;
    Ok(())
}

fn fallback() -> ModelSelection {
    super::super::default_selection().unwrap_or(ModelSelection {
        provider: ModelProvider::Local,
        model: None,
        base_url: None,
    })
}

fn raw_default(conn: &Connection) -> Result<String, String> {
    // A malformed legacy default must not stop users from creating a new chat.
    let raw: Option<String> = conn
        .query_row(
            "SELECT selection FROM desktop_model_defaults WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let previous = raw
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_else(fallback);
    serde_json::to_string(&previous).map_err(|e| e.to_string())
}

pub(crate) fn bind_new(conn: &Connection, session: i64) -> Result<(), String> {
    initialize(conn)?;
    bind(conn, session, &raw_default(conn)?)
}

pub(super) fn set_default(conn: &Connection, selection: &str) -> Result<(), String> {
    let old = raw_default(conn)?;
    conn.execute(
        "INSERT OR IGNORE INTO desktop_session_models(session_id, selection)
        SELECT id, ?1 FROM desktop_chat_sessions",
        [old],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE desktop_model_defaults SET selection=?1 WHERE id=1",
        [selection],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn replace_default(
    conn: &Connection,
    original: &str,
    replacement: &str,
) -> Result<(), String> {
    conn.execute(
        "UPDATE desktop_model_defaults SET selection=?1 WHERE id=1 AND selection=?2",
        [replacement, original],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
