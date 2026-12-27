use super::chat::ChatStore;
use kagent_core::chat::{ArchivedTurn, Conversation, ResearchFocus};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use tauri::State;

pub(crate) mod fork;

// NULL means this session's live context is in the original conversation row.
// Older databases acquire their first session without copying or resetting it.
pub(crate) fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_chat_sessions (
            id INTEGER PRIMARY KEY, title TEXT NOT NULL, snapshot TEXT
        );
        CREATE UNIQUE INDEX IF NOT EXISTS desktop_chat_session_active
            ON desktop_chat_sessions ((1)) WHERE snapshot IS NULL;
        INSERT OR IGNORE INTO desktop_chat_sessions(id,title,snapshot) VALUES(1,'',NULL);
        CREATE TABLE IF NOT EXISTS desktop_session_forks(
            child INTEGER PRIMARY KEY REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
            parent INTEGER NOT NULL, ordinal INTEGER NOT NULL, project TEXT NOT NULL,
            digest TEXT NOT NULL, creation TEXT UNIQUE NOT NULL
        );
        CREATE TABLE IF NOT EXISTS desktop_chat_archive (
            id INTEGER PRIMARY KEY,
            session_id INTEGER NOT NULL REFERENCES desktop_chat_sessions(id) ON DELETE CASCADE,
            turn TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS desktop_chat_archive_session ON desktop_chat_archive(session_id,id);
        CREATE INDEX IF NOT EXISTS desktop_chat_archive_receipt
            ON desktop_chat_archive(session_id,json_extract(turn,'$.request_id'))
            WHERE json_valid(turn);
        CREATE INDEX IF NOT EXISTS desktop_chat_archive_pubmed_reads
            ON desktop_chat_archive(session_id,json_extract(turn,'$.research_tool.pubmed_read.bibliography_request_id'))
            WHERE json_valid(turn) AND json_extract(turn,'$.research_tool.pubmed_read.bibliography_request_id') IS NOT NULL;",
    )
}

#[derive(Serialize)]
pub struct Session {
    id: i64,
    title: String,
    active: bool,
}

fn title(conn: &Connection, session: i64, body: &str) -> Result<String, String> {
    let archived: Option<String> = conn.query_row(
        "SELECT json_extract(turn,'$.user') FROM desktop_chat_archive WHERE session_id=?1 ORDER BY id LIMIT 1",
        [session], |row| row.get(0),
    ).optional().map_err(db_error)?;
    let first = if let Some(question) = archived {
        question
    } else {
        let context: Conversation = serde_json::from_str(body).map_err(|e| e.to_string())?;
        let Some(turn) = context.history().first() else {
            return Ok("新会话".into());
        };
        turn.user.clone()
    };
    Ok(first
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect())
}

fn db_error(error: rusqlite::Error) -> String {
    format!("访问科研会话失败：{error}")
}

pub(crate) fn transcript(conn: &Connection, id: i64) -> Result<Conversation, String> {
    read_transcript(conn, id)
}

pub(super) fn read_transcript(conn: &Connection, id: i64) -> Result<Conversation, String> {
    // NULL sorts first, followed by the archived prefix in arrival order. Both
    // come from one statement even when another process switches or clears a chat.
    let mut stmt = conn
        .prepare(
            "SELECT NULL AS seq, COALESCE(s.snapshot,c.body) FROM desktop_chat_sessions s
         LEFT JOIN conversation c ON c.id=1 AND s.snapshot IS NULL WHERE s.id=?1
         UNION ALL SELECT id,turn FROM desktop_chat_archive WHERE session_id=?1
         ORDER BY seq",
        )
        .map_err(db_error)?;
    let mut rows = stmt.query([id]).map_err(db_error)?;
    let row = rows.next().map_err(db_error)?.ok_or("找不到所选会话。")?;
    let body: String = row.get(1).map_err(db_error)?;
    let chat: Conversation = serde_json::from_str(&body).map_err(|_| "无法解析所选会话。")?;
    let mut earlier = Vec::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        let json: String = row.get(1).map_err(db_error)?;
        earlier.push(serde_json::from_str(&json).map_err(|_| "无法解析历史对话。")?);
    }
    Ok(chat.with_earlier_turns(earlier))
}

fn session_tail(conn: &Connection, id: i64) -> Result<Conversation, String> {
    let body: String = conn
        .query_row(
            "SELECT COALESCE(s.snapshot,c.body) FROM desktop_chat_sessions s
                 LEFT JOIN conversation c ON c.id=1 AND s.snapshot IS NULL WHERE s.id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("找不到所选会话。")?;
    serde_json::from_str(&body).map_err(|_| "无法解析所选会话。".into())
}

/// A replay has its own ID and never owns the original bibliography.
fn archived_receipt(
    conn: &Connection,
    session: i64,
    origin: &str,
) -> Result<Option<ArchivedTurn>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT turn FROM desktop_chat_archive
             WHERE session_id=?1 AND json_valid(turn) AND json_extract(turn,'$.request_id')=?2
               AND json_extract(turn,'$.mode') <> 'replay'
             LIMIT 2",
        )
        .map_err(db_error)?;
    let mut rows = stmt.query(params![session, origin]).map_err(db_error)?;
    let Some(row) = rows.next().map_err(db_error)? else {
        return Ok(None);
    };
    let raw: String = row.get(0).map_err(db_error)?;
    if rows.next().map_err(db_error)?.is_some() {
        return Err("原检索编号对应多条历史记录，请重新检索。".into());
    }
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|_| "无法解析历史书目。".into())
}

/// Read one bibliography with the bounded tail that owns its cached excerpts.
/// Include archived bindings even for a recent ID to detect conflicting scopes.
pub(crate) fn receipt_context(
    conn: &Connection,
    session: i64,
    id: &str,
) -> Result<Conversation, String> {
    let chat = session_tail(conn, session)?;
    Ok(match archived_receipt(conn, session, id)? {
        Some(turn) => chat.with_earlier_turns(vec![turn]),
        None => chat,
    })
}

impl ChatStore {
    pub(crate) async fn shared_transcript(&self, id: i64) -> Result<Conversation, String> {
        self.run(move |conn| session_tail(&conn, id)).await
    }

    /// A read-only projection of the bounded tail, one archived origin and,
    /// for summaries only, its independently recorded abstract reads.
    /// Verify that a concurrent change hasn't replaced the selected task.
    pub(crate) async fn active_research_context(
        &self,
        expected_session: Option<i64>,
        expected: &ResearchFocus,
        include_reads: bool,
    ) -> Result<Conversation, String> {
        let expected = expected.clone();
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db_error)?;
            let session = super::report_exports::active_session(&tx, expected_session)?;
            let chat = session_tail(&tx, session)?;
            if chat.research_focus() != Some(&expected) {
                return Err("当前检索已变化，请重新选择要查看的记录。".into());
            }
            let turn = archived_receipt(&tx, session, &expected.origin)?
                .ok_or("无法找到当前检索的历史记录，请重新选择来源。")?;
            let mut earlier = vec![turn];
            if include_reads {
                // Keep at most one successful read per number, even if a
                // paper was opened many times. The caller verifies the
                // project, binding, PMID and evidence against the origin.
                let mut stmt = tx.prepare(
                    "SELECT turn FROM desktop_chat_archive WHERE id IN (
                        SELECT MAX(id) FROM desktop_chat_archive AS read
                        WHERE session_id=?1 AND json_valid(turn)
                          AND json_extract(turn,'$.research_tool.pubmed_read.bibliography_request_id')=?2
                          AND json_extract(turn,'$.research_tool.status')='succeeded'
                          AND NOT EXISTS (
                              SELECT 1 FROM desktop_chat_archive AS other
                              WHERE other.session_id=?1 AND json_valid(other.turn) AND other.id<>read.id
                                AND json_extract(other.turn,'$.request_id')=json_extract(read.turn,'$.request_id')
                          )
                        GROUP BY json_extract(turn,'$.research_tool.pubmed_read.source_id')
                     ) ORDER BY id",
                ).map_err(db_error)?;
                let mut rows = stmt.query(params![session, expected.origin]).map_err(db_error)?;
                while let Some(row) = rows.next().map_err(db_error)? {
                    let raw: String = row.get(0).map_err(db_error)?;
                    earlier.push(serde_json::from_str(&raw).map_err(|_| "无法解析历史摘要阅读记录。")?);
                }
            }
            Ok(chat.with_earlier_turns(earlier))
        })
        .await
    }

    /// Read the active snapshot and the explicitly selected bibliography together.
    /// Never feed an export transcript back through the bounded history writer.
    pub(crate) async fn load_for_bibliography(
        &self,
        expected_session: Option<i64>,
        origin: &str,
    ) -> Result<(i64, Conversation), String> {
        let origin = origin.to_owned();
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db_error)?;
            let session = super::report_exports::active_session(&tx, expected_session)?;
            let (revision, mut chat) = super::chat::load_snapshot(&tx)?;
            if chat.pubmed_bibliography(&origin).is_none() {
                if let Some(turn) = archived_receipt(&tx, session, &origin)? {
                    chat.restore_archived_bibliography(turn);
                }
            }
            Ok((revision, chat))
        })
        .await
    }

    /// The session identity, archive and live tail must come from one snapshot.
    pub(crate) async fn active_transcript(
        &self,
        expected_id: Option<i64>,
    ) -> Result<Conversation, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db_error)?;
            let id: i64 = tx.query_row(
                "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL AND (?1 IS NULL OR id=?1)",
                [expected_id], |row| row.get(0),
            ).optional().map_err(db_error)?.ok_or("会话已切换，请重新选择要查看的会话。")?;
            read_transcript(&tx, id)
        }).await
    }

    pub(crate) async fn transcript_for_export(&self, id: i64) -> Result<Conversation, String> {
        self.active_transcript(Some(id)).await
    }

    async fn sessions(&self) -> Result<Vec<Session>, String> {
        self.run(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT s.id,s.title,c.body FROM desktop_chat_sessions s
                 LEFT JOIN conversation c ON c.id=1 AND s.snapshot IS NULL
                 ORDER BY s.snapshot IS NOT NULL,s.id DESC",
                )
                .map_err(db_error)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?))
                })
                .map_err(db_error)?;
            rows.map(|row| {
                let (id, saved_title, body) = row.map_err(db_error)?;
                let active = body.is_some();
                let title = match body {
                    Some(text) => title(&conn, id, &text)?,
                    None => saved_title,
                };
                Ok(Session { id, title, active })
            })
            .collect()
        })
        .await
    }

    pub async fn verify_session(&self, expected: Option<i64>) -> Result<(), String> {
        let Some(id) = expected else { return Ok(()) };
        self.run(move |conn| {
            let active: i64 = conn
                .query_row(
                    "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if active != id {
                return Err("科研会话已切换，请重新打开会话。".into());
            }
            Ok(())
        })
        .await
    }

    async fn select(&self, requested: Option<i64>, expected: i64) -> Result<i64, String> {
        let _guard = self
            .session_gate
            .try_write()
            .map_err(|_| "当前对话正在处理，请稍后切换会话。")?;
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let active: i64 = tx
                .query_row(
                    "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if active != expected {
                return Err("会话列表已更新，请重新选择。".into());
            }
            if requested == Some(active) {
                return Ok(active);
            }
            let body: String = tx
                .query_row("SELECT body FROM conversation WHERE id=1", [], |r| r.get(0))
                .map_err(db_error)?;
            tx.execute(
                "UPDATE desktop_chat_sessions SET title=?1, snapshot=?2 WHERE id=?3",
                params![title(&tx, active, &body)?, body, active],
            )
            .map_err(db_error)?;
            let (id, next) = if let Some(id) = requested {
                let snapshot: String = tx
                    .query_row(
                        "SELECT snapshot FROM desktop_chat_sessions WHERE id=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_error)?
                    .ok_or("会话不存在。")?;
                tx.execute(
                    "UPDATE desktop_chat_sessions SET snapshot=NULL WHERE id=?1",
                    [id],
                )
                .map_err(db_error)?;
                (id, snapshot)
            } else {
                tx.execute("INSERT INTO desktop_chat_sessions(title) VALUES('')", [])
                    .map_err(db_error)?;
                let id = tx.last_insert_rowid();
                crate::models::picker::bindings::bind_new(&tx, id)?;
                (id, "{}".to_owned())
            };
            tx.execute(
                "UPDATE conversation SET revision=revision+1,body=?1 WHERE id=1",
                [next],
            )
            .map_err(db_error)?;
            tx.commit().map_err(db_error)?;
            Ok(id)
        })
        .await
    }
}

#[tauri::command]
pub async fn chat_sessions(store: State<'_, ChatStore>) -> Result<Vec<Session>, String> {
    store.sessions().await
}

#[tauri::command]
pub async fn chat_select_session(
    id: Option<i64>,
    expected_id: i64,
    store: State<'_, ChatStore>,
) -> Result<i64, String> {
    store.select(id, expected_id).await
}

#[cfg(test)]
pub(crate) async fn open_second_test_session(store: &ChatStore) -> i64 {
    store.select(None, 1).await.unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ordinary_reply_cannot_use_a_session_switched_by_another_desktop() {
        use crate::agent::{dispatcher::Dispatcher, service::DesktopAgent};
        use kagent_core::{agent::respond, monitor::FleetMonitor};
        let root = tempfile::tempdir().unwrap();
        let first = ChatStore::new(root.path().into());
        let other = ChatStore::new(root.path().into());
        let agent = DesktopAgent {
            max_iterations: None,
            progress: None,
            store: &first,
            session_id: Some(1),
            projects: &crate::projects::ProjectStore::new(root.path().into()),
            fleet: &FleetMonitor::new(),
            routes: &Dispatcher::default(),
            model_selection: None,
            console: crate::servers::local_console::Scope {
                console: &Default::default(),
                project: None,
            },
        };
        let _guard = first.session_gate.read().await;
        first.verify_session(Some(1)).await.unwrap();
        let bound = first.for_turn(Some(1));
        let second = other.select(None, 1).await.unwrap();
        let result = respond(&agent, "有哪些服务器？", None).await;
        assert!(bound.load().await.is_err());
        let memory =
            crate::agent::memory::handle("记住 node-a 的 /papers 的偏好：报告中文", &bound).await;
        assert!(memory.is_err());
        let transcript = other.active_transcript(Some(second)).await.unwrap();
        assert!(transcript.history().is_empty());
        assert!(result.is_err());
        other.select(Some(1), second).await.unwrap();
        respond(&agent, "有哪些服务器？", None).await.unwrap();
        assert_eq!(
            first
                .active_transcript(Some(1))
                .await
                .unwrap()
                .history()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn archived_bibliography_requires_one_matching_turn_in_the_active_session() {
        let root = tempfile::tempdir().unwrap();
        let store = ChatStore::new(root.path().into());
        let archive = || {
            store.run(|conn| {
                let turn = serde_json::json!({
                    "request_id":"first", "user":"query", "answer":"result",
                    "mode":"local", "action":"research", "evidence":[],
                    "research_tool":{"label":"PubMed", "status":"succeeded",
                        "pubmed_bibliography":{"sources":[{"id":1,"pmid":"101"}]}}
                });
                conn.execute(
                    "INSERT INTO desktop_chat_archive(session_id,turn) VALUES(1,?1)",
                    [turn.to_string()],
                )
                .map_err(db_error)
            })
        };
        archive().await.unwrap();
        let (_, chat) = store.load_for_bibliography(Some(1), "first").await.unwrap();
        assert_eq!(
            chat.pubmed_bibliography("first").unwrap().pmid(1),
            Some("101")
        );
        assert!(chat.history().is_empty());

        let other = ChatStore::new(root.path().into());
        let second = other.select(None, 1).await.unwrap();
        assert!(store.load_for_bibliography(Some(1), "first").await.is_err());
        let (_, chat) = store
            .load_for_bibliography(Some(second), "first")
            .await
            .unwrap();
        assert!(chat.pubmed_bibliography("first").is_none());
        other.select(Some(1), second).await.unwrap();
        archive().await.unwrap();
        assert!(store.load_for_bibliography(Some(1), "first").await.is_err());
    }

    #[tokio::test]
    async fn stale_clear_cannot_erase_the_session_opened_by_another_store() {
        let root = tempfile::tempdir().unwrap();
        let first = ChatStore::new(root.path().into());
        let other = ChatStore::new(root.path().into());
        let (revision, mut original) = first.load().await.unwrap();
        original.record_job_report("first", "saved".into());
        first.save(revision, original).await.unwrap();

        // The other desktop switches after the first one checked the visible session.
        first.verify_session(Some(1)).await.unwrap();
        let second = other.select(None, 1).await.unwrap();
        let (revision, mut chat) = other.load().await.unwrap();
        for i in 0..17 {
            chat.record_job_report(&format!("second {i}"), "saved".into());
        }
        other.save(revision, chat).await.unwrap();

        assert!(first.active_transcript(Some(1)).await.is_err());
        let stale = first.clear_session(1).await;
        let preserved = other.active_transcript(Some(second)).await.unwrap();
        assert_eq!(preserved.history().len(), 17);
        assert_eq!(preserved.history()[0].user, "second 0");
        assert_eq!(preserved.history()[16].user, "second 16");
        assert!(stale.is_err());

        first.clear_session(second).await.unwrap();
        assert!(other
            .active_transcript(Some(second))
            .await
            .unwrap()
            .history()
            .is_empty());
        other.select(Some(1), second).await.unwrap();
        let original = first.active_transcript(Some(1)).await.unwrap();
        assert_eq!(original.history()[0].user, "first");
    }

    #[tokio::test]
    async fn long_session_history_survives_rollover_reopen_and_session_switch() {
        let root = tempfile::tempdir().unwrap();
        let store = ChatStore::new(root.path().into());
        let (revision, mut initial) = store.load().await.unwrap();
        let append = |chat: &mut Conversation, i| {
            let question = format!("question {i}");
            let fleet = Default::default();
            let mut plan = chat.local_plan(&question, &fleet);
            plan.action = kagent_core::chat::Action::Discuss;
            plan.message = Some(format!("answer {i}"));
            chat.apply(plan, &question, &fleet, "model").unwrap();
        };
        let scope = r#"["crossref","project-a"]"#;
        initial.record_crossref_search(
            "review-0",
            scope.into(),
            "question 0",
            "paper A".into(),
            vec![],
        );
        initial.record_crossref_search(
            "review-1",
            scope.into(),
            "question 1",
            "paper B".into(),
            vec![],
        );
        for i in 2..16 {
            append(&mut initial, i);
        }
        store.save(revision, initial).await.unwrap();
        // The previous schema only stored the tail in the conversation row.
        store
            .run(|conn| {
                conn.execute_batch("DROP TABLE desktop_chat_archive")
                    .map_err(db_error)
            })
            .await
            .unwrap();
        drop(store);
        let store = ChatStore::new(root.path().into());
        let (revision, mut chat) = store.load().await.unwrap();
        for i in 16..20 {
            append(&mut chat, i);
        }
        store
            .run(|conn| {
                conn.execute_batch(
                    "CREATE TEMP TRIGGER fail_archive BEFORE INSERT ON desktop_chat_archive
             BEGIN SELECT RAISE(ABORT,'write failed'); END",
                )
                .map_err(db_error)
            })
            .await
            .unwrap();
        assert!(store.save(revision, chat.clone()).await.is_err());
        assert_eq!(store.load().await.unwrap().0, revision);
        store
            .run(|conn| {
                conn.execute_batch("DROP TRIGGER fail_archive")
                    .map_err(db_error)
            })
            .await
            .unwrap();
        store.save(revision, chat.clone()).await.unwrap();
        assert!(store.save(revision, chat).await.is_err());
        assert_eq!(
            store.load().await.unwrap().1.history()[0].user,
            "question 4"
        );
        assert_eq!(store.sessions().await.unwrap()[0].title, "question 0");
        let second = store.select(None, 1).await.unwrap();
        assert_eq!(
            store
                .run(|conn| Ok(read_transcript(&conn, 1)?.history().len()))
                .await
                .unwrap(),
            20
        );
        assert_eq!(
            store.shared_transcript(1).await.unwrap().history().len(),
            16
        );
        assert!(store
            .active_transcript(None)
            .await
            .unwrap()
            .history()
            .is_empty());
        store.clear().await.unwrap();
        store.select(Some(1), second).await.unwrap();
        drop(store);
        let store = ChatStore::new(root.path().into());
        let chat = store.transcript_for_export(1).await.unwrap();
        assert_eq!(chat.review_binding("review-0"), Some(scope));
        assert_eq!(
            store.load().await.unwrap().1.review_binding("review-0"),
            None
        );
        let questions: Vec<_> = chat
            .history()
            .iter()
            .map(|turn| turn.user.clone())
            .collect();
        assert_eq!(
            questions,
            (0..20).map(|i| format!("question {i}")).collect::<Vec<_>>()
        );
        store.clear().await.unwrap();
        assert!(store
            .active_transcript(None)
            .await
            .unwrap()
            .history()
            .is_empty());
        assert_eq!(store.sessions().await.unwrap()[0].title, "新会话");
    }

    #[tokio::test]
    async fn default_model_applies_only_to_new_sessions() {
        use crate::models::{catalog::ModelProvider, picker::ModelPicker, ModelSelection};
        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::new(folder.path().into());
        let picker = ModelPicker::default();
        let config = |model: &str| ModelSelection {
            provider: ModelProvider::Custom,
            model: Some(model.into()),
            base_url: Some("https://example.invalid/v1".into()),
        };
        let first = picker.add(&store, config("first-model")).await.unwrap();
        let second = picker.add(&store, config("second-model")).await.unwrap();
        picker.select(&store, first.clone()).await.unwrap();
        picker.set_default(&store, second.clone()).await.unwrap();
        assert_eq!(store.model_for_turn(None).await.unwrap(), first);
        let next = store.select(None, 1).await.unwrap();
        assert_eq!(store.model_for_turn(None).await.unwrap(), second);
        picker.select(&store, first.clone()).await.unwrap();
        let third = store.select(None, next).await.unwrap();
        assert_eq!(store.model_for_turn(None).await.unwrap(), second);
        assert_eq!(
            store.model_for_session(Some(next), None).await.unwrap(),
            first
        );
        assert_eq!(store.select(Some(1), third).await.unwrap(), 1);
        assert_eq!(store.model_for_turn(None).await.unwrap(), first);
        let reopened = ChatStore::new(folder.path().into());
        assert_eq!(
            picker.menu(&reopened, false).await.unwrap().default_profile,
            Some(second)
        );
        assert_eq!(reopened.model_for_turn(None).await.unwrap(), first);
    }
    #[tokio::test]
    async fn pending_exports_belong_to_one_session_even_for_the_same_project() {
        use crate::storage::report_exports::{ExportRequest, ExportState};
        let root = tempfile::tempdir().unwrap();
        let store = ChatStore::new(root.path().into());
        let (revision, mut chat) = store.load().await.unwrap();
        let turn = chat.record_research_plan("plan", "科研计划", "已登记".into());
        store
            .reserve_mixed(
                revision,
                chat,
                turn,
                "query".into(),
                "project".into(),
                vec![("node".into(), "/lab".into(), "tmux.py".into())],
            )
            .await
            .unwrap();
        let request = ExportRequest {
            id: "first-export".into(),
            project: "project".into(),
            task: None,
            question: "导出研究报告".into(),
            expected_session: Some(1),
        };
        let render = |_| {
            Ok(crate::projects::evidence_package::FrozenReport {
                markdown: "pinned report".into(),
                package: Some("pinned evidence".into()),
            })
        };
        store.prepare_report(request.clone(), render).await.unwrap();
        let second = store.select(None, 1).await.unwrap();
        let mut from_second = request.clone();
        from_second.expected_session = Some(second);
        assert!(store
            .prepare_report(from_second.clone(), render)
            .await
            .err()
            .unwrap()
            .contains("其他会话"));
        from_second.id = "second-export".into();
        assert!(store
            .prepare_report(from_second.clone(), render)
            .await
            .err()
            .unwrap()
            .contains("当前会话"));
        from_second.task = Some("plan".into());
        store
            .prepare_report(from_second.clone(), render)
            .await
            .unwrap();
        store.clear().await.unwrap();
        assert!(store
            .prepare_report(from_second, render)
            .await
            .err()
            .unwrap()
            .contains("清空"));
        assert!(store
            .finish_report(request.clone(), "0".repeat(64), "saved".into())
            .await
            .unwrap_err()
            .contains("会话已切换"));
        store.select(Some(1), second).await.unwrap();
        assert!(
            matches!(store.prepare_report(request,render).await.unwrap(),ExportState::Pending {report, ..}
                if report.markdown=="pinned report" && report.package.as_deref()==Some("pinned evidence"))
        );
    }
    #[tokio::test]
    async fn switches_restore_live_context_and_conflicts_cannot_replace_it() {
        let root = tempfile::tempdir().unwrap();
        let store = ChatStore::new(root.path().into());
        let (revision, mut original) = store.load().await.unwrap();
        original.record_research("第一项科研问题", "文献结果".into());
        store.save(revision, original.clone()).await.unwrap();
        assert_eq!(store.sessions().await.unwrap()[0].title, "第一项科研问题");
        let stale = store.load().await.unwrap().0;
        let second = store.select(None, 1).await.unwrap();
        assert!(store.load().await.unwrap().1.history().is_empty());
        assert!(store.save(stale, original).await.is_err());
        assert!(store.select(Some(1), 1).await.is_err());
        assert!(store.select(Some(1000), second).await.is_err());
        let restarted = ChatStore::new(root.path().into());
        assert_eq!(restarted.sessions().await.unwrap()[0].id, second);
        let db = Connection::open(root.path().join("conversation.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO job_requests(id,turn) VALUES('shared-request','原始任务回执')",
            [],
        )
        .unwrap();
        restarted.clear().await.unwrap();
        let receipt: String = db
            .query_row(
                "SELECT turn FROM job_requests WHERE id='shared-request'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(receipt, "原始任务回执");
        restarted.select(Some(1), second).await.unwrap();
        assert_eq!(
            restarted.load().await.unwrap().1.history()[0].answer,
            "文献结果"
        );
        let _reader = restarted.session_gate.read().await;
        assert!(restarted.select(None, 1).await.is_err());
    }
}
