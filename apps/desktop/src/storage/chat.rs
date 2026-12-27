use kagent_core::chat::Conversation;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::watch;

mod legacy_pubmed;

/// All snapshots of one research turn derive from the same initial transcript.
/// Advance its optimistic revision inside the database operation: cancelling a
/// caller can drop its future while SQLite is still committing the last page.
pub(crate) struct ReviewWrites {
    initial: i64,
    next: Arc<Mutex<Option<i64>>>,
}

impl ReviewWrites {
    pub(crate) fn new(revision: i64) -> Self {
        Self {
            initial: revision,
            next: Arc::new(Mutex::new(Some(revision))),
        }
    }

    pub(crate) async fn save(
        &self,
        store: &ChatStore,
        chat: Conversation,
        final_receipt: bool,
    ) -> Result<(), String> {
        self.save_with_passages(store, chat, final_receipt, None)
            .await
    }

    pub(crate) async fn save_with_passages(
        &self,
        store: &ChatStore,
        mut chat: Conversation,
        final_receipt: bool,
        batch: Option<super::passages::Batch>,
    ) -> Result<(), String> {
        if final_receipt {
            crate::servers::local_console::trace::attach(&mut chat);
        }
        let initial = self.initial;
        let next = self.next.clone();
        store
            .run(move |mut conn| {
                let mut next = next.lock().map_err(|_| "检索回执写入已中断。")?;
                let Some(revision) = *next else {
                    // A stop receipt can commit before an abandoned page write runs.
                    return Ok(());
                };
                if revision != initial {
                    // The first snapshot archived the turn displaced from the bounded history.
                    chat.take_evicted_turns();
                }
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                save_snapshot(&tx, revision, &mut chat)?;
                if let Some(batch) = batch {
                    super::passages::save(&tx, batch)?;
                }
                tx.commit().map_err(|e| e.to_string())?;
                *next = if final_receipt {
                    None
                } else {
                    Some(revision + 1)
                };
                Ok(())
            })
            .await
    }
}

pub(crate) fn load_snapshot(conn: &Connection) -> Result<(i64, Conversation), String> {
    let (revision, body): (i64, String) = conn
        .query_row(
            "SELECT revision,body FROM conversation WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("读取对话失败：{e}"))?;
    let mut conversation: Conversation = serde_json::from_str(&body)
        .map_err(|e| format!("对话记录解析失败，可清空对话后重新开始：{e}"))?;
    conversation.track_evicted_turns();
    legacy_pubmed::restore_paper_source(&mut conversation);
    Ok((revision, conversation))
}

pub(crate) fn load_turn_snapshot(
    tx: &Transaction<'_>,
    expected: Option<i64>,
) -> Result<(i64, Conversation), String> {
    super::report_exports::active_session(tx, expected)?;
    load_snapshot(tx)
}

pub(crate) fn save_snapshot(
    tx: &Transaction<'_>,
    revision: i64,
    conversation: &mut Conversation,
) -> Result<(), String> {
    let body = serde_json::to_string(&conversation).map_err(|e| e.to_string())?;
    let changed = tx
        .execute(
            "UPDATE conversation SET revision=revision+1, body=?1 WHERE id=1 AND revision=?2",
            params![body, revision],
        )
        .map_err(|e| format!("保存对话失败：{e}"))?;
    if changed != 1 {
        return Err("对话已更新，请重新载入对话后再发送。".into());
    }
    super::studies::record_latest(tx, conversation)?;
    for turn in conversation.take_evicted_turns() {
        let json = serde_json::to_string(&turn).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO desktop_chat_archive(session_id,turn)
             VALUES ((SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL),?1)",
            [json],
        )
        .map_err(|e| format!("保存历史对话失败：{e}"))?;
    }
    Ok(())
}

// Every active review reserves its ID. Only an automatic research operation
// exposes a stop signal while it is retrieving evidence or calling its model.
type ActiveReviews = Mutex<HashMap<String, Option<watch::Sender<bool>>>>;

#[derive(Clone)]
pub struct ChatStore {
    directory: PathBuf,
    database: Arc<Mutex<Connection>>,
    // Set only on the cheap handle passed to a single desktop chat turn.
    // Workers retain an unbound handle and may finish jobs in inactive sessions.
    pub(crate) turn_session: Option<i64>,
    pub(crate) work_changed: watch::Sender<()>,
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
    pub fn open(directory: PathBuf) -> Result<Self, String> {
        let conn = super::open_database(
            &directory,
            "conversation.sqlite3",
            super::schema::initialize,
        )?;
        let work_changed = super::workers::observe(&conn);
        Ok(Self {
            work_changed,
            directory,
            turn_session: None,
            database: Arc::new(Mutex::new(conn)),
            session_gate: Arc::default(),
            active_reviews: Arc::default(),
        })
    }

    #[cfg(test)]
    pub fn new(directory: PathBuf) -> Self {
        Self::open(directory).unwrap()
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

    pub(crate) fn review_is_active(&self, id: &str) -> bool {
        self.active_reviews.lock().unwrap().contains_key(id)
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
        work: impl FnOnce(MutexGuard<'_, Connection>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let database = Arc::clone(&self.database);
        let recorder = crate::servers::local_console::trace::current();
        tauri::async_runtime::spawn_blocking(move || {
            let conn = database.lock().map_err(|_| "对话数据库连接已中断")?;
            crate::servers::local_console::trace::with_recorder(recorder, || work(conn))
        })
        .await
        .map_err(|e| format!("无法访问本地对话：{e}"))?
    }

    pub(crate) fn for_turn(&self, session: Option<i64>) -> Self {
        Self {
            turn_session: session,
            ..self.clone()
        }
    }

    pub async fn load(&self) -> Result<(i64, Conversation), String> {
        self.load_for_session(self.turn_session).await
    }

    // A second desktop can switch sessions despite this process's session_gate.
    // Read the identity and revision together. Subsequent switches increment
    // the same revision checked by save_snapshot.
    pub(crate) async fn load_for_session(
        &self,
        expected: Option<i64>,
    ) -> Result<(i64, Conversation), String> {
        let Some(session) = expected.or(self.turn_session) else {
            return self.run(|conn| load_snapshot(&conn)).await;
        };
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            load_turn_snapshot(&tx, Some(session))
        })
        .await
    }

    pub async fn save(&self, revision: i64, conversation: Conversation) -> Result<(), String> {
        self.save_with_passages(revision, conversation, None).await
    }

    pub(crate) async fn save_with_passages(
        &self,
        revision: i64,
        mut conversation: Conversation,
        batch: Option<super::passages::Batch>,
    ) -> Result<(), String> {
        crate::servers::local_console::trace::attach(&mut conversation);
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            save_snapshot(&tx, revision, &mut conversation)?;
            if let Some(batch) = batch {
                super::passages::save(&tx, batch)?;
            }
            tx.commit().map_err(|e| e.to_string())
        })
        .await
    }

    pub(crate) async fn clear_session(&self, expected: i64) -> Result<(), String> {
        self.clear_session_records(expected, false).await
    }

    pub(crate) async fn clear_session_and_journal(&self, expected: i64) -> Result<(), String> {
        self.clear_session_records(expected, true).await
    }

    async fn clear_session_records(
        &self,
        expected: i64,
        clear_journal: bool,
    ) -> Result<(), String> {
        self.run(move |mut conn| {
            // session_gate is process-local. Hold the database write lock from
            // the identity check through the last update of the active chat.
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let session = super::report_exports::active_session(&tx, Some(expected))?;
            tx.execute(
                "DELETE FROM desktop_chat_archive WHERE session_id=?1",
                [session],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE job_requests SET turn=NULL WHERE id IN (
                    SELECT request_id FROM research_report_exports WHERE session_id=?1)",
                [session],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM research_report_exports WHERE session_id=?1",
                [session],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM literature_summaries WHERE session_id=?1",
                [session],
            )
            .map_err(|e| e.to_string())?;
            super::claim_checks::clear_active(&tx)?;
            crate::agent::templates::skill::clear(&tx, session)?;
            crate::agent::templates::checkpoint::clear(&tx, session)?;
            super::passages::clear(&tx, session)?;
            if clear_journal {
                tx.execute(
                    "DELETE FROM research_journal_entries WHERE session_id=?1",
                    [session],
                )
                .map_err(|e| e.to_string())?;
            }
            crate::agent::experiments::clear_finished(&tx)?;
            crate::agent::experiments::hypotheses::clear_active(&tx)?;
            tx.execute(
                "DELETE FROM workspace_research_reports WHERE session_id=?1",
                [session],
            )
            .map_err(|e| e.to_string())?;
            let shared: bool = tx
                .query_row("SELECT count(*) > 1 FROM desktop_chat_sessions", [], |r| {
                    r.get(0)
                })
                .map_err(|e| e.to_string())?;
            if shared {
                tx.execute(
                    "UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1",
                    [],
                )
                .map_err(|e| e.to_string())?;
                return tx.commit().map_err(|e| e.to_string());
            }
            tx.execute_batch(include_str!("sql/clear_completed.sql"))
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
    async fn candidate_research_schema_survives_real_desktop_clear() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store
            .run(|conn| {
                conn.execute_batch(include_str!(
                    "../../../../architecture/agent/storage/schema.sql"
                ))
                .unwrap();
                conn.execute(
                    "INSERT INTO research_runs(id,request_key,goal) VALUES ('a','key','study')",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .await
            .unwrap();
        store.clear_session(1).await.unwrap();
        store
            .run(|conn| {
                let goal: String = conn
                    .query_row("SELECT goal FROM research_runs WHERE id='a'", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(goal, "study");
                assert!(!conn
                    .prepare("PRAGMA foreign_key_check")
                    .unwrap()
                    .exists([])
                    .unwrap());
                Ok(())
            })
            .await
            .unwrap();
    }

    impl ChatStore {
        pub(crate) async fn clear(&self) -> Result<(), String> {
            let id = self
                .run(|conn| crate::storage::report_exports::active_session(&conn, None))
                .await?;
            self.clear_session(id).await
        }
    }

    #[test]
    fn concurrent_first_openers_share_the_migrated_database() {
        let dir = tempfile::tempdir().unwrap();
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|threads| {
            let open = || {
                gate.wait();
                ChatStore::open(dir.path().into()).unwrap()
            };
            let other = threads.spawn(open);
            let first = open();
            let second = other.join().unwrap();
            for store in [first, second] {
                assert_eq!(
                    store
                        .database
                        .lock()
                        .unwrap()
                        .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
                        .unwrap(),
                    "wal"
                );
            }
        });
    }

    #[tokio::test]
    async fn clones_reuse_the_configured_connection_and_reads_survive_another_writer() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store
            .run(|conn| {
                assert_eq!(
                    conn.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
                        .unwrap(),
                    "wal"
                );
                assert_eq!(
                    conn.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))
                        .unwrap(),
                    1
                );
                assert!(conn
                    .execute(
                        "INSERT INTO claim_check_requests VALUES ('alias','missing')",
                        []
                    )
                    .is_err());
                conn.execute_batch("CREATE TEMP TABLE connection_probe(id INTEGER)")
                    .unwrap();
                Ok(())
            })
            .await
            .unwrap();
        let other = Connection::open(dir.path().join("conversation.sqlite3")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .clone()
            .run(|conn| {
                assert_eq!(
                    conn.query_row("SELECT count(*) FROM connection_probe", [], |r| r
                        .get::<_, usize>(0))
                        .unwrap(),
                    0
                );
                Ok(())
            })
            .await
            .unwrap();
        store.verify_session(Some(1)).await.unwrap();
        assert!(store
            .terminal_operations("host".into(), "helper".into())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(store.load().await.unwrap().0, 0);
    }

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
        let store = ChatStore::new(dir.path().into());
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
        assert!(ChatStore::open(dir.path().into())
            .err()
            .unwrap()
            .contains("v4"));
        let table_count: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 0);
        assert_eq!(
            db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
                .unwrap(),
            "delete"
        );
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

#[cfg(test)]
mod review_writes_tests;
