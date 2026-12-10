use kagent_core::chat::Conversation;
use rusqlite::{params, Connection, TransactionBehavior};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;

mod legacy_pubmed;

// Every active review reserves its ID. Only an automatic research operation
// exposes a stop signal while it is retrieving evidence or calling its model.
type ActiveReviews = Mutex<HashMap<String, Option<watch::Sender<bool>>>>;

#[derive(Clone)]
pub struct ChatStore {
    directory: PathBuf,
    pub session_gate: Arc<tokio::sync::RwLock<()>>,
    active_reviews: Arc<ActiveReviews>,
}

pub(crate) struct RunningReview<'a> {
    id: &'a str,
    active: &'a ActiveReviews,
}

impl RunningReview<'_> {
    pub(crate) fn allow_stop(&self) -> watch::Receiver<bool> {
        let (sender, receiver) = watch::channel(false);
        self.active
            .lock()
            .unwrap()
            .insert(self.id.into(), Some(sender));
        receiver
    }

    /// Close the stop window before committing the final receipt. A stop already
    /// acknowledged by the command wins even if the model finished concurrently.
    pub(crate) fn finish_stop(&self) -> bool {
        self.active
            .lock()
            .unwrap()
            .get_mut(self.id)
            .and_then(Option::take)
            .is_some_and(|sender| *sender.borrow())
    }
}

impl Drop for RunningReview<'_> {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(self.id);
    }
}

impl ChatStore {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            session_gate: Arc::default(),
            active_reviews: Arc::default(),
        }
    }

    pub(crate) fn data_dir(&self) -> &std::path::Path {
        &self.directory
    }

    // chat_send holds session_gate through completion. Only one session is active
    // in the desktop, and dropping the guard also handles errors and cancellation.
    pub(crate) fn start_review<'a>(&'a self, id: &'a str) -> Result<RunningReview<'a>, String> {
        match self.active_reviews.lock().unwrap().entry(id.into()) {
            std::collections::hash_map::Entry::Occupied(_) => {
                return Err("此调研请求已在运行，请等待原任务完成。".into())
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(None);
            }
        }
        Ok(RunningReview {
            id,
            active: &self.active_reviews,
        })
    }

    pub(crate) fn can_stop_research(&self, id: &str) -> bool {
        self.active_reviews
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(Option::is_some)
    }

    pub(crate) fn stop_research(&self, id: &str) -> bool {
        let active = self.active_reviews.lock().unwrap();
        let Some(Some(sender)) = active.get(id) else {
            return false;
        };
        sender.send_replace(true);
        true
    }

    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(Connection) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let directory = self.directory.clone();
        let recorder = crate::servers::local_console::trace::current();
        tauri::async_runtime::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(|e| format!("无法打开对话目录：{e}"))?;
            let mut conn = Connection::open(directory.join("conversation.sqlite3"))
                .map_err(|e| format!("无法打开对话数据库：{e}"))?;
            conn.busy_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())?;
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
            super::workflow_history::initialize(&mut conn)?;
            super::mixed::initialize(&mut conn)?;
            super::decision::initialize(&mut conn)?;
            super::control::initialize(&mut conn)?;
            super::artifacts::initialize(&conn)?;
            super::report_schema::initialize(&mut conn)
                .map_err(|e| format!("初始化报告导出记录失败：{e}"))?;
            super::workspace_research::initialize(&conn)?;
            super::claim_checks::initialize(&conn)?;
            crate::servers::local_console::trace::with_recorder(recorder, || work(conn))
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
            let mut conversation = serde_json::from_str(&body)
                .map_err(|e| format!("对话记录解析失败，可清空对话后重新开始：{e}"))?;
            legacy_pubmed::restore_paper_source(&mut conversation);
            Ok((revision, conversation))
        })
        .await
    }

    pub async fn save(&self, revision: i64, mut conversation: Conversation) -> Result<(), String> {
        crate::servers::local_console::trace::attach(&mut conversation);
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
            super::sessions::initialize(&tx).map_err(|e| e.to_string())?;
            tx.execute("UPDATE job_requests SET turn=NULL WHERE id IN (
                    SELECT request_id FROM research_report_exports WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL))", []).map_err(|e|e.to_string())?;
            tx.execute("DELETE FROM research_report_exports WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)", []).map_err(|e|e.to_string())?;
            tx.execute("DELETE FROM literature_summaries WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)", []).map_err(|e|e.to_string())?;
            super::claim_checks::clear_active(&tx)?;
            crate::agent::experiments::clear_finished(&tx)?;
            crate::agent::experiments::hypotheses::clear_active(&tx)?;
            tx.execute("DELETE FROM workspace_research_reports WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)", []).map_err(|e|e.to_string())?;
            let shared: bool = tx.query_row("SELECT count(*) > 1 FROM desktop_chat_sessions", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if shared {
                tx.execute("UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1", [])
                    .map_err(|e| e.to_string())?;
                return tx.commit().map_err(|e| e.to_string());
            }
            tx.execute_batch(
                "UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1;
                DELETE FROM jobs WHERE operation IN (
                    SELECT operation FROM agent_jobs WHERE operation NOT IN (
                        SELECT operation FROM mixed_steps WHERE operation IS NOT NULL
                    ) AND task_id IN (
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
mod legacy_pubmed_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn v3_adds_empty_named_memory_storage_and_preserves_existing_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store.load().await.unwrap();
        let db = Connection::open(dir.path().join("conversation.sqlite3")).unwrap();
        db.execute_batch(
            "DROP TABLE agent_memories;
            UPDATE conversation SET revision=12 WHERE id=1;
            INSERT INTO project_preferences VALUES ('node-a','/lab','保留 DOI',10,123);
            PRAGMA user_version=3;",
        )
        .unwrap();
        let (first, second) = tokio::join!(store.load(), store.load());
        assert_eq!(first.unwrap().0, 12);
        assert_eq!(second.unwrap().0, 12);
        let stored: (i64, String, i64, i64) = db
            .query_row(
                "SELECT (SELECT count(*) FROM agent_memories),value,version,updated_at_unix
             FROM project_preferences WHERE host='node-a' AND workdir='/lab'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(stored, (0, "保留 DOI".into(), 10, 123));
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            5
        );
    }

    #[tokio::test]
    async fn experimental_research_database_is_never_opened_as_a_desktop_store() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("conversation.sqlite3")).unwrap();
        db.pragma_update(None, "user_version", 4).unwrap();
        let store = ChatStore::new(dir.path().into());
        assert!(store.clear().await.unwrap_err().contains("v4"));
        let table_count: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 0);
    }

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
