mod artifacts;
pub(crate) mod chat;
pub(crate) mod claim_checks;
pub(crate) mod control;
pub(crate) mod decision;
pub(crate) mod evidence;
pub(crate) mod experiments;
pub(crate) mod jobs;
pub(crate) mod mixed;
pub(crate) mod report_exports;
mod report_schema;
pub(crate) mod research_settings;
pub(crate) mod sessions;
pub(crate) mod workflow_history;
pub(crate) mod workspace_research;

mod schema;
pub(crate) mod workers;

pub(crate) fn open_database(
    directory: &std::path::Path,
    name: &str,
) -> Result<rusqlite::Connection, String> {
    std::fs::create_dir_all(directory).map_err(|e| format!("无法打开应用数据目录：{e}"))?;
    let conn = rusqlite::Connection::open(directory.join(name))
        .map_err(|e| format!("无法打开 {name}：{e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
    )
    .map_err(|e| format!("配置 {name} 失败：{e}"))?;
    Ok(conn)
}

#[cfg(test)]
pub(crate) fn test_connection() -> rusqlite::Connection {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    schema::initialize(&mut conn).unwrap();
    conn
}
