use crate::storage::chat::ChatStore;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const LITERATURE: &str = "research-literature";
const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_quick_actions (
    id TEXT PRIMARY KEY, label TEXT NOT NULL, enabled INTEGER NOT NULL,
    workflow_id TEXT, position INTEGER NOT NULL UNIQUE
)";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct QuickAction {
    id: String,
    label: String,
    enabled: bool,
    workflow_id: Option<String>,
}

fn read(conn: &Connection) -> Result<Vec<QuickAction>, String> {
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id,label,enabled,workflow_id FROM desktop_quick_actions ORDER BY position")
        .map_err(|e| e.to_string())?;
    let mut actions = stmt
        .query_map([], |row| {
            Ok(QuickAction {
                id: row.get(0)?,
                label: row.get(1)?,
                enabled: row.get(2)?,
                workflow_id: row.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if actions.is_empty() {
        actions.push(QuickAction {
            id: LITERATURE.into(),
            label: "调研文献".into(),
            enabled: true,
            workflow_id: None,
        });
    }
    Ok(actions)
}

pub(crate) fn uses_workflow(conn: &Connection, id: &str) -> Result<bool, String> {
    conn.execute_batch(TABLE).map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_quick_actions WHERE workflow_id=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

fn replace(
    conn: &mut Connection,
    previous: Vec<QuickAction>,
    mut actions: Vec<QuickAction>,
) -> Result<Vec<QuickAction>, String> {
    if actions.is_empty() || actions.len() > 64 {
        return Err("请保留内置文献动作，快捷动作最多 64 项。".into());
    }
    let credentials = crate::models::CredentialSnapshot::read();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    if read(&tx)? != previous {
        return Err("快捷动作已在其他窗口更新，请重新读取后再保存。".into());
    }
    let mut seen = HashSet::new();
    for action in &mut actions {
        action.label = action.label.trim().to_owned();
        if action.label.is_empty()
            || action.label.chars().count() > 80
            || action.label.chars().any(char::is_control)
        {
            return Err("请填写 1 至 80 字的动作名称。".into());
        }
        if credentials.contains_key(&action.label) {
            return Err("动作名称中含有模型密钥，请移除后保存。".into());
        }
        if !seen.insert(action.id.clone()) {
            return Err("动作标识重复。".into());
        }
        match (action.id.as_str(), action.workflow_id.as_deref()) {
            (LITERATURE, None) => (),
            (id, Some(workflow))
                if uuid::Uuid::parse_str(id).is_ok()
                    && super::templates::workflow_exists(&tx, workflow)? =>
            {
                ()
            }
            _ => return Err("自定义动作需要绑定已保存的工作流，内置动作使用文献调研。".into()),
        }
    }
    if !seen.contains(LITERATURE) {
        return Err("请保留内置文献动作。".into());
    }
    tx.execute("DELETE FROM desktop_quick_actions", [])
        .map_err(|e| e.to_string())?;
    for (position, action) in actions.iter().enumerate() {
        tx.execute("INSERT INTO desktop_quick_actions(id,label,enabled,workflow_id,position) VALUES(?1,?2,?3,?4,?5)",
            params![action.id,action.label,action.enabled,action.workflow_id,position as i64]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(actions)
}

#[tauri::command]
pub(crate) async fn quick_action_list(
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<QuickAction>, String> {
    store.run(|conn| read(&conn)).await
}

#[tauri::command]
pub(crate) async fn quick_action_save(
    previous: Vec<QuickAction>,
    actions: Vec<QuickAction>,
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<QuickAction>, String> {
    store
        .run(move |mut conn| replace(&mut conn, previous, actions))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bindings_and_rejects_stale_reorders() {
        let mut conn = Connection::open_in_memory().unwrap();
        let initial = read(&conn).unwrap();
        let custom = QuickAction {
            id: uuid::Uuid::new_v4().to_string(),
            label: "复核".into(),
            enabled: true,
            workflow_id: Some("evidence-review".into()),
        };
        let saved = replace(&mut conn, initial.clone(), vec![custom, initial[0].clone()]).unwrap();
        assert!(uses_workflow(&conn, "evidence-review").unwrap());
        assert!(replace(&mut conn, initial.clone(), initial.clone()).is_err());
        let mut missing = saved.clone();
        missing[0].workflow_id = Some("deleted-template".into());
        assert!(replace(&mut conn, saved.clone(), missing).is_err());
        assert_eq!(read(&conn).unwrap(), saved);
        replace(&mut conn, saved, initial).unwrap();
        assert!(!uses_workflow(&conn, "evidence-review").unwrap());
    }
}
