use kagent_core::chat::Conversation;
use rusqlite::{params, Connection, TransactionBehavior};
use std::{fs, path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct ChatStore {
    directory: PathBuf,
}

impl ChatStore {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(Connection) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let directory = self.directory.clone();
        tauri::async_runtime::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(|e| format!("无法打开对话目录：{e}"))?;
            let mut conn = Connection::open(directory.join("conversation.sqlite3"))
                .map_err(|e| format!("无法打开对话数据库：{e}"))?;
            conn.busy_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())?;
            let schema: i64 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(|e| format!("无法读取数据库版本：{e}"))?;
            if schema < 3 {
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
                    tx.pragma_update(None, "user_version", 3)
                        .map_err(|e| e.to_string())?;
                } else if locked_schema != 3 {
                    return Err(format!("不支持的数据库版本 {locked_schema}"));
                }
                tx.commit().map_err(|e| e.to_string())?;
            } else if schema != 3 {
                return Err(format!("对话数据库版本 {schema} 需要更新版 Kagent"));
            }
            work(conn)
        })
        .await
        .map_err(|e| format!("无法访问本地对话：{e}"))?
    }

    pub async fn load(&self) -> Result<(i64, Conversation), String> {
        self.run(|conn| {
            let (revision, body): (i64, String) = conn
                .query_row(
                    "SELECT revision, body FROM conversation WHERE id = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| format!("读取对话失败：{e}"))?;
            let conversation = serde_json::from_str(&body)
                .map_err(|e| format!("对话记录解析失败，可清空对话后重新开始：{e}"))?;
            Ok((revision, conversation))
        })
        .await
    }

    pub async fn save(&self, revision: i64, conversation: Conversation) -> Result<(), String> {
        self.run(move |conn| {
            let body = serde_json::to_string(&conversation).map_err(|e| e.to_string())?;
            let changed = conn
                .execute(
                    "UPDATE conversation SET revision = revision + 1, body = ?1
                 WHERE id = 1 AND revision = ?2",
                    params![body, revision],
                )
                .map_err(|e| format!("保存对话失败：{e}"))?;
            if changed == 0 {
                return Err("对话已更新，请重新载入对话后再发送。".into());
            }
            Ok(())
        })
        .await
    }

    pub async fn clear(&self) -> Result<(), String> {
        self.run(|mut conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1;
                DELETE FROM jobs WHERE operation IN (
                    SELECT operation FROM agent_jobs WHERE task_id IN (
                        SELECT task_id FROM agent_jobs GROUP BY task_id
                        HAVING max(state NOT IN ('succeeded','failed','blocked'))=0
                    )
                );
                DELETE FROM workflow_steps WHERE NOT EXISTS (SELECT 1 FROM jobs WHERE request_id=batch_id);
                DELETE FROM workflow_contracts WHERE NOT EXISTS (SELECT 1 FROM workflow_steps WHERE request_id=workflow_contracts.id);
                UPDATE job_requests SET turn = NULL WHERE turn IS NOT NULL;",
            )
            .map_err(|e| format!("清空对话失败：{e}"))?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn old_database_opens_with_a_durable_job_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Connection::open(tmp.path().join("conversation.sqlite3")).unwrap();
        db.execute_batch("CREATE TABLE conversation (id INTEGER PRIMARY KEY, revision INTEGER NOT NULL, body TEXT NOT NULL);
            INSERT INTO conversation VALUES(1, 12, '{}');").unwrap();
        let store = ChatStore::new(tmp.path().to_owned());
        assert_eq!(store.load().await.unwrap().0, 12);
        let count: i64 = db
            .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn reopen_restores_turn_and_conflicts_cannot_overwrite_newer_history() {
        let tmp = tempfile::tempdir().unwrap();
        let first = ChatStore::new(tmp.path().to_owned());
        let second = ChatStore::new(tmp.path().to_owned());
        let (rev, mut conversation) = first.load().await.unwrap();
        let question = "有哪些服务器？";
        let sources = BTreeMap::new();
        let plan = conversation.local_plan(question, &sources);
        conversation
            .apply(plan, question, &sources, "local")
            .unwrap();
        first.save(rev, conversation.clone()).await.unwrap();
        assert!(second.save(rev, conversation.clone()).await.is_err());
        let (rev, restored) = second.load().await.unwrap();
        assert_eq!(restored.history()[0].user, question);
        second.clear().await.unwrap();
        assert!(first.save(rev, conversation).await.is_err());
        assert!(first.load().await.unwrap().1.history().is_empty());
    }
}
