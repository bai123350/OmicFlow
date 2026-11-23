use kagent_core::chat::Conversation;
use rusqlite::{params, Connection};
use std::{fs, path::PathBuf, time::Duration};

pub struct ChatStore {
    directory: PathBuf,
}

impl ChatStore {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(Connection) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let directory = self.directory.clone();
        tauri::async_runtime::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(|e| format!("无法打开对话目录：{e}"))?;
            let conn = Connection::open(directory.join("conversation.sqlite3"))
                .map_err(|e| format!("无法打开对话数据库：{e}"))?;
            conn.busy_timeout(Duration::from_secs(3))
                .map_err(|e| e.to_string())?;
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS conversation (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    revision INTEGER NOT NULL, body TEXT NOT NULL
                );
                INSERT OR IGNORE INTO conversation (id, revision, body) VALUES (1, 0, '{}');",
            )
            .map_err(|e| format!("无法初始化对话数据库：{e}"))?;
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
        self.run(|conn| {
            conn.execute(
                "UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1",
                [],
            )
            .map_err(|e| format!("清空对话失败：{e}"))?;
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
