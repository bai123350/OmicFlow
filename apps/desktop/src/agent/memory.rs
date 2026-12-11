use crate::storage::chat::ChatStore;
use kagent_core::agent::memory::{self, MemoryOperation, NamedMemory, Preference, ProjectScope};
use kagent_core::chat::{ChatTurn, Conversation};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;
pub(crate) mod settings;

fn database_error(error: rusqlite::Error) -> String {
    format!("访问项目记忆失败：{error}")
}

fn read_preference(row: &rusqlite::Row<'_>) -> rusqlite::Result<Preference> {
    Ok(Preference {
        value: row.get(0)?,
        version: row.get(1)?,
        updated_at_unix: row.get(2)?,
    })
}

fn preference(conn: &Connection, scope: &ProjectScope) -> Result<Option<Preference>, String> {
    conn.query_row(
        "SELECT value, version, updated_at_unix FROM project_preferences
         WHERE host = ?1 AND workdir = ?2",
        params![scope.host, scope.workdir],
        read_preference,
    )
    .optional()
    .map_err(database_error)
}

fn delete_named_memory(
    conn: &Connection,
    scope: &ProjectScope,
    name: &str,
    expected_version: Option<i64>,
) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM agent_memories WHERE host=?1 AND workdir=?2 AND name=?3
         AND (?4 IS NULL OR version=?4)",
        params![scope.host, scope.workdir, name, expected_version],
    )
}

fn apply_command(
    conn: &Connection,
    scope: &ProjectScope,
    name: Option<&str>,
    operation: MemoryOperation,
    version: i64,
) -> Result<String, String> {
    let project = format!("{} 的 {}", scope.host, scope.workdir);
    let label = name.map_or_else(|| "偏好".to_owned(), |name| format!("记忆「{name}」"));
    let missing = || format!("{project} 还没有保存的{label}。");
    match operation {
        MemoryOperation::Set(value) => {
            if let Some(name) = name {
                conn.execute(
                    "INSERT INTO agent_memories(host, workdir, name, value, version, updated_at_unix)
                     VALUES (?1, ?2, ?3, ?4, ?5, unixepoch())
                     ON CONFLICT(host, workdir, name) DO UPDATE SET value = excluded.value,
                       version = excluded.version, updated_at_unix = excluded.updated_at_unix",
                    params![scope.host, scope.workdir, name, value, version],
                )
            } else {
                conn.execute(
                    "INSERT INTO project_preferences(host, workdir, value, version, updated_at_unix)
                     VALUES (?1, ?2, ?3, ?4, unixepoch())
                     ON CONFLICT(host, workdir) DO UPDATE SET value = excluded.value,
                       version = excluded.version, updated_at_unix = excluded.updated_at_unix",
                    params![scope.host, scope.workdir, value, version],
                )
            }
            .map_err(database_error)?;
            Ok(format!("已保存 {project} 的{label}：{value}"))
        }
        MemoryOperation::Show => {
            let stored = if let Some(name) = name {
                conn.query_row(
                    "SELECT value, version, updated_at_unix FROM agent_memories
                     WHERE host = ?1 AND workdir = ?2 AND name = ?3",
                    params![scope.host, scope.workdir, name],
                    read_preference,
                )
                .optional()
                .map_err(database_error)?
            } else {
                preference(conn, scope)?
            };
            Ok(match stored {
                Some(item) => format!(
                    "{project} 的{label}（用户保存，版本 {}）：{}",
                    item.version, item.value
                ),
                None => missing(),
            })
        }
        MemoryOperation::Forget => {
            let changed = if let Some(name) = name {
                delete_named_memory(conn, scope, name, None)
            } else {
                conn.execute(
                    "DELETE FROM project_preferences WHERE host = ?1 AND workdir = ?2",
                    params![scope.host, scope.workdir],
                )
            }
            .map_err(database_error)?;
            Ok(if changed == 0 {
                missing()
            } else {
                format!("已撤回 {project} 的{label}。")
            })
        }
    }
}

pub async fn handle(question: &str, store: &ChatStore) -> Result<Option<ChatTurn>, String> {
    let (scope, name, operation) =
        if let Some((scope, name, op)) = memory::parse_named_command(question)? {
            (scope, Some(name), op)
        } else if let Some((scope, op)) = memory::parse_command(question)? {
            (scope, None, op)
        } else {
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
            let answer = apply_command(&tx, &scope, name.as_deref(), operation, revision + 1)?;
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
        return memory::model_context_fields(context, None, &[]);
    };
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(database_error)?;
            let pref = preference(&tx, &scope)?;
            let memories = named_memories(&tx, &scope, memory::MAX_CONTEXT_MEMORIES as i64)?;
            tx.commit().map_err(database_error)?;
            memory::model_context_fields(context, Some((&scope, pref.as_ref())), &memories)
        })
        .await
}

fn named_memories(
    conn: &Connection,
    scope: &ProjectScope,
    limit: i64,
) -> Result<Vec<NamedMemory>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, value, version, updated_at_unix FROM agent_memories
         WHERE host = ?1 AND workdir = ?2 ORDER BY version DESC, name ASC LIMIT ?3",
        )
        .map_err(database_error)?;
    let rows = stmt
        .query_map(params![scope.host, scope.workdir, limit], |row| {
            Ok(NamedMemory {
                name: row.get(0)?,
                value: row.get(1)?,
                version: row.get(2)?,
                updated_at_unix: row.get(3)?,
            })
        })
        .map_err(database_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn scoped_named_memories_survive_clear_and_revoke_individually() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().into());
        let project = "关于 node-a 的 /p，应该采用哪种方法？";
        for command in [
            "记住 node-a 的 /p 的偏好：报告中文",
            "记住 node-a 的 /p 的记忆「基线」：方法 A",
            "记住 node-a 的 /p 的记忆「指标」：F1",
            "记住 node-b 的 /p 的记忆「基线」：其他主机",
            "记住 node-a 的 /q 的记忆「基线」：其他目录",
            "记住 node-a 的 /p 的记忆「基线」：方法 B",
        ] {
            handle(command, &store).await.unwrap().unwrap();
        }
        store.clear().await.unwrap();
        let reopened = ChatStore::new(tmp.path().into());
        let context = augment_context(project, json!({}), &reopened)
            .await
            .unwrap();
        assert_eq!(context["project_preference"]["value"], "报告中文");
        let memories = context["project_memories"].as_array().unwrap();
        assert_eq!(memories.len(), 2);
        assert_eq!(memories[0]["name"], "基线");
        assert_eq!(memories[0]["value"], "方法 B");
        assert_eq!(memories[1]["value"], "F1");
        let (revision, before) = reopened.load().await.unwrap();
        handle("忘记 node-a 的 /p 的记忆「基线」", &reopened)
            .await
            .unwrap()
            .unwrap();
        assert!(reopened.save(revision, before).await.is_err());
        let (_, after) = reopened.load().await.unwrap();
        let base = after.model_context(&Default::default());
        let context = augment_context(project, base.clone(), &reopened)
            .await
            .unwrap();
        assert_eq!(context["project_memories"].as_array().unwrap().len(), 1);
        assert_eq!(context["project_memories"][0]["value"], "F1");
        assert_eq!(context["project_preference"]["value"], "报告中文");
        for q in [
            "查看 node-b 的 /p 的记忆「基线」",
            "查看 node-a 的 /q 的记忆「基线」",
        ] {
            assert!(handle(q, &reopened)
                .await
                .unwrap()
                .unwrap()
                .answer
                .contains("其他"));
        }
        assert!(handle("查看 node-a 的 /p 的记忆「基线」", &reopened)
            .await
            .unwrap()
            .unwrap()
            .answer
            .contains("还没有"));
        let unscoped = augment_context("这个项目呢？", base, &reopened)
            .await
            .unwrap();
        assert!(unscoped.get("project_memories").is_none());
    }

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
