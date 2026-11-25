use super::{database_error, delete_named_memory, named_memories, preference};
use crate::storage::chat::ChatStore;
use kagent_core::agent::memory::{NamedMemory, Preference, ProjectScope};
use rusqlite::TransactionBehavior;
use serde::Serialize;
use tauri::State;

#[derive(Serialize)]
pub(crate) struct ProjectMemories {
    preference: Option<Preference>,
    memories: Vec<NamedMemory>,
}

fn scope(host: &str, workdir: &str) -> Result<ProjectScope, String> {
    ProjectScope::checked(host, workdir).ok_or_else(|| "请输入主机及其绝对工作目录。".into())
}

async fn list(store: &ChatStore, scope: ProjectScope) -> Result<ProjectMemories, String> {
    store
        .run(move |mut conn| {
            let tx = conn.transaction().map_err(database_error)?;
            let result = ProjectMemories {
                preference: preference(&tx, &scope)?,
                // Settings lists every row in the requested scope, including
                // memories older than the model's context window.
                memories: named_memories(&tx, &scope, -1)?,
            };
            tx.commit().map_err(database_error)?;
            Ok(result)
        })
        .await
}

async fn forget(
    store: &ChatStore,
    scope: ProjectScope,
    name: String,
    version: i64,
) -> Result<(), String> {
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(database_error)?;
            let removed =
                delete_named_memory(&tx, &scope, &name, Some(version)).map_err(database_error)?;
            if removed == 0 {
                return Err("这条记忆已更改或撤回，请刷新后再确认。".into());
            }
            // Invalidate replies still being generated against the previous memory.
            tx.execute("UPDATE conversation SET revision=revision+1 WHERE id=1", [])
                .map_err(database_error)?;
            tx.commit().map_err(database_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn project_named_memories(
    host: String,
    workdir: String,
    store: State<'_, ChatStore>,
) -> Result<ProjectMemories, String> {
    list(&store, scope(&host, &workdir)?).await
}

#[tauri::command]
pub(crate) async fn project_forget_named_memory(
    host: String,
    workdir: String,
    name: String,
    version: i64,
    store: State<'_, ChatStore>,
) -> Result<(), String> {
    forget(&store, scope(&host, &workdir)?, name, version).await
}

#[cfg(test)]
mod tests {
    use super::super::handle;
    use super::*;

    #[tokio::test]
    async fn settings_lists_the_whole_scope_and_forgets_only_the_displayed_version() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        let project = scope("node-a", "/papers A").unwrap();
        assert!(scope("node-a", "/papers/../private").is_err());
        assert!(scope("node-a 的 /papers", "/papers").is_err());
        assert!(scope("本机", r"D:\文献 资料").is_ok());
        for i in 0..10 {
            let command = format!("记住 node-a 的 “/papers A” 的记忆「论文{i}」：注释 {i}");
            handle(&command, &store).await.unwrap().unwrap();
        }
        for command in [
            "记住 node-a 的 “/papers A” 的偏好：保留 DOI",
            "记住 node-b 的 “/papers A” 的记忆「论文0」：另一主机",
            "记住 node-a 的 /other 的记忆「论文0」：另一目录",
        ] {
            handle(command, &store).await.unwrap().unwrap();
        }
        let records = list(&store, project.clone()).await.unwrap();
        assert_eq!(records.memories.len(), 10);
        assert_eq!(records.memories[0].name, "论文9");
        assert_eq!(records.preference.unwrap().value, "保留 DOI");
        let old = records.memories.last().unwrap();
        let write = handle("记住 node-a 的 “/papers A” 的记忆「论文0」：新注释", &store)
            .await
            .unwrap()
            .unwrap();
        assert!(write.answer.contains("新注释"));
        assert!(
            forget(&store, project.clone(), old.name.clone(), old.version)
                .await
                .is_err()
        );
        let current = list(&store, project.clone())
            .await
            .unwrap()
            .memories
            .remove(0);
        assert_eq!(current.value, "新注释");
        let (revision, pending) = store.load().await.unwrap();
        forget(
            &store,
            project.clone(),
            current.name.clone(),
            current.version,
        )
        .await
        .unwrap();
        assert!(store.save(revision, pending).await.is_err());
        assert!(
            forget(&store, project.clone(), current.name, current.version)
                .await
                .is_err()
        );
        assert_eq!(list(&store, project).await.unwrap().memories.len(), 9);
        assert_eq!(
            list(&store, scope("node-b", "/papers A").unwrap())
                .await
                .unwrap()
                .memories[0]
                .value,
            "另一主机"
        );
        assert_eq!(
            list(&store, scope("node-a", "/other").unwrap())
                .await
                .unwrap()
                .memories[0]
                .value,
            "另一目录"
        );
    }
}
