use std::time::{Duration, Instant};

mod artifacts;
pub(crate) mod chat;
pub(crate) mod claim_checks;
pub(crate) mod control;
pub(crate) mod decision;
pub(crate) mod evidence;
pub(crate) mod experiments;
pub(crate) mod jobs;
pub(crate) mod mixed;
pub(crate) mod passages;
pub(crate) mod report_exports;
mod report_schema;
pub(crate) mod research_journal;
pub(crate) mod research_settings;
pub(crate) mod sessions;
pub(crate) mod studies;
pub(crate) mod workflow_history;
pub(crate) mod workspace_research;

mod schema;
pub(crate) mod workers;

pub(crate) fn open_database(
    directory: &std::path::Path,
    name: &str,
    initialize: impl FnOnce(&mut rusqlite::Connection) -> Result<(), String>,
) -> Result<rusqlite::Connection, String> {
    std::fs::create_dir_all(directory).map_err(|e| format!("无法打开应用数据目录：{e}"))?;
    let mut conn = rusqlite::Connection::open(directory.join(name))
        .map_err(|e| format!("无法打开 {name}：{e}"))?;
    let busy_timeout = Duration::from_secs(3);
    conn.busy_timeout(busy_timeout).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")
        .map_err(|e| format!("配置 {name} 失败：{e}"))?;
    // Validate and migrate first so a rejected database retains its journal mode.
    initialize(&mut conn)?;
    let deadline = Instant::now() + busy_timeout;
    loop {
        match conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)) {
            Ok(mode) if mode == "wal" => return Ok(conn),
            Ok(mode) => return Err(format!("{name} 无法启用 WAL，当前日志模式为 {mode}")),
            // A simultaneous journal-mode change may return SQLITE_BUSY immediately
            // to break a lock-upgrade deadlock, bypassing SQLite's busy handler.
            Err(e)
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(format!("配置 {name} 失败：{e}")),
        }
    }
}

#[cfg(test)]
pub(crate) fn test_connection() -> rusqlite::Connection {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    schema::initialize(&mut conn).unwrap();
    conn
}
