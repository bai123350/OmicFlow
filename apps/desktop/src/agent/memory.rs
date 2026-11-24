use crate::storage::chat::ChatStore;
use kagent_core::agent::memory::{self, MemoryOperation, Preference, ProjectScope};
use kagent_core::chat::{ChatTurn, Conversation};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;

fn database_error(error: rusqlite::Error) -> String {
    format!("访问项目偏好失败：{error}")
}

fn preference(conn: &Connection, scope: &ProjectScope) -> Result<Option<Preference>, String> {
    conn.query_row(
        "SELECT value, version, updated_at_unix FROM project_preferences
         WHERE host = ?1 AND workdir = ?2",
        params![scope.host, scope.workdir],
        |row| {
            Ok(Preference {
                value: row.get(0)?,
                version: row.get(1)?,
                updated_at_unix: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(database_error)
}

pub async fn handle(question: &str, store: &ChatStore) -> Result<Option<ChatTurn>, String> {
    let Some((scope, operation)) = memory::parse_command(question)? else {
        return Ok(None);
    };
    let question = question.to_owned();
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(database_error)?;
            let (revision, body): (i64, String) = tx
                .query_row(
                    "SELECT revision, body FROM conversation WHERE id = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(database_error)?;
            let mut conversation: Conversation =
                serde_json::from_str(&body).map_err(|e| format!("读取对话失败：{e}"))?;
            let project = format!("{} 的 {}", scope.host, scope.workdir);
            let answer = match operation {
                MemoryOperation::Set(value) => {
                    let statement =
                        "INSERT INTO project_preferences(host, workdir, value, version, updated_at_unix)
                         VALUES (?1, ?2, ?3, ?4, unixepoch())
                         ON CONFLICT(host, workdir) DO UPDATE SET value = excluded.value,
                           version = excluded.version, updated_at_unix = excluded.updated_at_unix";
                    tx.execute(statement, params![scope.host, scope.workdir, value, revision + 1])
                        .map_err(database_error)?;
                    format!("已保存 {project} 的偏好：{value}")
                }
                MemoryOperation::Show => match preference(&tx, &scope)? {
                    Some(pref) => format!(
                        "{project} 的偏好（用户保存，版本 {}）：{}",
                        pref.version, pref.value
                    ),
                    None => format!("{project} 还没有保存的偏好。"),
                },
                MemoryOperation::Forget => {
                    let changed = tx
                        .execute(
                            "DELETE FROM project_preferences WHERE host = ?1 AND workdir = ?2",
                            params![scope.host, scope.workdir],
                        )
                        .map_err(database_error)?;
                    if changed == 0 {
                        format!("{project} 还没有保存的偏好。")
                    } else {
                        format!("已撤回 {project} 的偏好。")
                    }
                }
            };
            let turn = conversation.record_memory(&question, answer);
            let body = serde_json::to_string(&conversation).map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE conversation SET revision = revision + 1, body = ?1 WHERE id = 1",
                [body],
            )
            .map_err(database_error)?;
            tx.commit().map_err(database_error)?;
            Ok(Some(turn))
        })
        .await
}

pub async fn augment_context(
    question: &str,
    context: Value,
    store: &ChatStore,
) -> Result<Value, String> {
    let Some(scope) = memory::discussion_scope(question) else {
        return memory::model_context(context, None);
    };
    store
        .run(move |conn| {
            let pref = preference(&conn, &scope)?;
            memory::model_context(context, Some((&scope, pref.as_ref())))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn preferences_survive_reopen_and_only_match_the_explicit_project() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().to_owned());
        let set = "记住 node-a 的 /srv/project 的偏好：保留论文 DOI";
        let question = "关于 node-a 的 /srv/project，综述要记录哪些字段？";
        assert!(handle(set, &store)
            .await
            .unwrap()
            .unwrap()
            .answer
            .contains("已保存"));
        store.clear().await.unwrap();
        let reopened = ChatStore::new(tmp.path().to_owned());
        let base =
            json!({"recent_dialogue":[{"reply":"other project"}], "raw_log":"private output"});
        let ctx = augment_context(question, base.clone(), &reopened)
            .await
            .unwrap();
        assert_eq!(ctx["project_preference"]["value"], "保留论文 DOI");
        assert_eq!(ctx["project_preference"]["source"], "explicit_user");
        assert!(ctx.get("recent_dialogue").is_none());
        assert!(ctx.get("raw_log").is_none());
        for other in [
            "关于 node-a 的 /srv/project-2，如何搜索？",
            "关于 node-b 的 /srv/project，如何搜索？",
            "关于 NODE-A 的 /srv/project，如何搜索？",
            "这个项目呢？",
            "关于 /srv/project，如何搜索？",
        ] {
            assert!(
                augment_context(other, base.clone(), &reopened)
                    .await
                    .unwrap()
                    .get("project_preference")
                    .is_none(),
                "{other}"
            );
        }
        let different_user = tempfile::tempdir().unwrap();
        let isolated = ChatStore::new(different_user.path().to_owned());
        assert!(augment_context(question, base, &isolated)
            .await
            .unwrap()
            .get("project_preference")
            .is_none());
        assert!(handle("查看 node-a 的 /srv/project 的偏好", &reopened)
            .await
            .unwrap()
            .unwrap()
            .answer
            .contains("保留论文 DOI"));
        assert!(handle("查询 CPU", &reopened).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn update_and_forget_invalidate_inflight_turns_without_reintroducing_values() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().to_owned());
        let question = "关于 node-a 的 /p，采用哪套样式？";
        handle("记住 node-a 的 /p 的偏好：旧样式", &store)
            .await
            .unwrap();
        let old = augment_context(question, json!({}), &store).await.unwrap();
        handle("记住 node-a 的 /p 的偏好：新样式", &store)
            .await
            .unwrap();
        let new = augment_context(question, json!({}), &store).await.unwrap();
        assert!(
            old["project_preference"]["version"].as_i64()
                < new["project_preference"]["version"].as_i64()
        );
        assert_eq!(new["project_preference"]["value"], "新样式");
        let (revision, history) = store.load().await.unwrap();
        let deleted = handle("忘记 node-a 的 /p 的偏好", &store)
            .await
            .unwrap()
            .unwrap();
        assert!(deleted.answer.contains("已撤回"));
        assert!(store.save(revision, history).await.is_err());
        let (_, latest) = store.load().await.unwrap();
        let base = latest.model_context(&Default::default());
        let revoked = augment_context(question, base.clone(), &store)
            .await
            .unwrap();
        assert!(revoked.get("project_preference").is_none());
        for q in [question, "这个项目呢？"] {
            let content = augment_context(q, base.clone(), &store)
                .await
                .unwrap()
                .to_string();
            assert!(!content.contains("旧样式") && !content.contains("新样式"));
        }
        assert!(handle("查看 node-a 的 /p 的偏好", &store)
            .await
            .unwrap()
            .unwrap()
            .answer
            .contains("还没有"));
    }
}
