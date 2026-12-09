use super::chat::ChatStore;
use kagent_core::chat::Conversation;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use tauri::State;

// NULL means this session's live context is in the original conversation row.
// Older databases acquire their first session without copying or resetting it.
pub(crate) fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_chat_sessions (
            id INTEGER PRIMARY KEY, title TEXT NOT NULL, snapshot TEXT
        );
        CREATE UNIQUE INDEX IF NOT EXISTS desktop_chat_session_active
            ON desktop_chat_sessions ((1)) WHERE snapshot IS NULL;
        INSERT OR IGNORE INTO desktop_chat_sessions(id,title,snapshot) VALUES(1,'',NULL);",
    )
}

#[derive(Serialize)]
pub struct Session {
    id: i64,
    title: String,
    active: bool,
}

fn title(body: &str) -> Result<String, String> {
    let context: Conversation = serde_json::from_str(body).map_err(|e| e.to_string())?;
    Ok(context.history().first().map_or_else(
        || "新会话".into(),
        |turn| {
            turn.user
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(64)
                .collect()
        },
    ))
}

fn db_error(error: rusqlite::Error) -> String {
    format!("访问科研会话失败：{error}")
}

pub(crate) fn transcript(conn: &Connection, id: i64) -> Result<Conversation, String> {
    initialize(conn).map_err(db_error)?;
    read_transcript(conn, id)
}

pub(super) fn read_transcript(conn: &Connection, id: i64) -> Result<Conversation, String> {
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

impl ChatStore {
    pub(crate) async fn shared_transcript(&self, id: i64) -> Result<Conversation, String> {
        self.run(move |conn| transcript(&conn, id)).await
    }

    pub(crate) async fn transcript_for_export(&self, id: i64) -> Result<Conversation, String> {
        self.run(move |conn| {
            initialize(&conn).map_err(db_error)?;
            // The active ID and body come from a single SQLite snapshot, including
            // when another desktop process switches sessions.
            let body: String = conn.query_row(
                "SELECT c.body FROM conversation c JOIN desktop_chat_sessions s ON s.snapshot IS NULL
                 WHERE c.id=1 AND s.id=?1", [id], |row| row.get(0),
            ).optional().map_err(db_error)?.ok_or("会话已切换，请重新选择要导出的会话。")?;
            serde_json::from_str(&body).map_err(|_| "无法解析此会话的记录。".into())
        }).await
    }

    async fn sessions(&self) -> Result<Vec<Session>, String> {
        self.run(|conn| {
            initialize(&conn).map_err(db_error)?;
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
                    Some(text) => title(&text)?,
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
            initialize(&conn).map_err(db_error)?;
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
            initialize(&tx).map_err(db_error)?;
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
                params![title(&body)?, body, active],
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
mod tests {
    use super::*;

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
