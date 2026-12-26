use rusqlite::{Connection, TransactionBehavior};

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    let schema: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| format!("无法读取数据库版本：{e}"))?;
    if matches!(schema, 0..=3) {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("无法初始化对话数据库：{e}"))?;
        let locked_schema: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if locked_schema == 0 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS conversation (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            revision INTEGER NOT NULL, body TEXT NOT NULL
        );
        INSERT OR IGNORE INTO conversation (id, revision, body) VALUES (1, 0, '{}');
        CREATE TABLE IF NOT EXISTS job_requests (id TEXT PRIMARY KEY, turn TEXT);
        CREATE TABLE IF NOT EXISTS jobs (
            operation TEXT PRIMARY KEY, request_id TEXT NOT NULL, host TEXT NOT NULL,
            helper TEXT NOT NULL, workdir TEXT NOT NULL, kind TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            reason TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'queued',
            detail TEXT NOT NULL DEFAULT '', output TEXT NOT NULL DEFAULT '',
            exit_code INTEGER, version INTEGER NOT NULL DEFAULT 0,
            next_poll INTEGER NOT NULL DEFAULT 0, UNIQUE(request_id,host)
        );
        CREATE INDEX IF NOT EXISTS jobs_poll ON jobs(state,next_poll);",
            )
            .map_err(|e| format!("无法初始化对话数据库：{e}"))?;
            tx.execute_batch(include_str!("sql/evidence.sql"))
                .map_err(|e| format!("无法初始化日志索引：{e}"))?;
        }
        if matches!(locked_schema, 0 | 1) {
            tx.execute_batch(include_str!("sql/workflow.sql"))
                .map_err(|e| e.to_string())?;
            tx.execute_batch(include_str!("sql/agent_memory.sql"))
                .map_err(|e| e.to_string())?;
        }
        if matches!(locked_schema, 0..=2) {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS chat_model_preference (
                id INTEGER PRIMARY KEY CHECK(id=1), selection TEXT NOT NULL
            )",
            )
            .map_err(|e| format!("无法初始化模型选择：{e}"))?;
        }
        if matches!(locked_schema, 0..=3) {
            tx.execute_batch(include_str!("sql/named_memories.sql"))
                .map_err(|e| format!("无法初始化项目记忆：{e}"))?;
            // Version 4 identifies the earlier experimental research schema.
            tx.pragma_update(None, "user_version", 5)
                .map_err(|e| e.to_string())?;
        } else if locked_schema != 5 {
            return Err(format!("不支持的数据库版本 {locked_schema}"));
        }
        tx.commit().map_err(|e| e.to_string())?;
    } else if schema == 4 {
        return Err("此数据库使用实验性科研表结构 v4，请选择桌面应用数据目录。".into());
    } else if schema != 5 {
        return Err(format!("对话数据库版本 {schema} 需要更新版 OmicFlow"));
    }
    conn.execute_batch(super::research_settings::TABLE)
        .map_err(|e| e.to_string())?;
    super::workflow_history::initialize(conn)?;
    super::mixed::initialize(conn)?;
    super::decision::initialize(conn)?;
    super::control::initialize(conn)?;
    super::artifacts::initialize(conn)?;
    super::report_schema::initialize(conn).map_err(|e| format!("初始化报告导出记录失败：{e}"))?;
    super::workspace_research::initialize(conn)?;
    super::claim_checks::initialize(conn)?;
    super::sessions::initialize(conn).map_err(|e| e.to_string())?;
    super::passages::initialize(conn)?;
    super::research_journal::initialize(conn)?;
    super::studies::initialize(conn)?;
    conn.execute_batch(include_str!("sql/study_work.sql"))
        .map_err(|e| format!("初始化课题队列失败。{e}"))?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS jobs_terminal_host ON jobs(host,helper)
        WHERE state IN ('starting','running','unknown') OR exit_code IS NOT NULL",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
