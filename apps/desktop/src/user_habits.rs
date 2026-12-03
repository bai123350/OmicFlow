//! Research preferences authored in the desktop settings. Each desktop turn
//! freezes one snapshot, shared by all of its model calls.
use crate::{
    models::CredentialSnapshot,
    storage::{chat::ChatStore, research_settings},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::future::Future;
use tauri::State;
use uuid::Uuid;

const SECTION: &str = "global_user_habits";
const MAX_ENTRIES: usize = 12;
const ENTRY_BYTES: usize = 512;
const TOTAL_BYTES: usize = 3072;

#[derive(Clone, Serialize, Deserialize)]
struct Habit {
    id: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Habits {
    revision: u64,
    enabled: bool,
    entries: Vec<Habit>,
}

impl Default for Habits {
    fn default() -> Self {
        Self {
            revision: 0,
            enabled: true,
            entries: vec![],
        }
    }
}

#[derive(Serialize)]
pub(crate) struct View {
    revision: u64,
    enabled: bool,
    entries: Vec<EntryView>,
}

#[derive(Serialize)]
struct EntryView {
    id: String,
    text: String,
    masked: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Add { text: String },
    Replace { id: String, text: String },
    Delete { id: String },
    Enable { enabled: bool },
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= ENTRY_BYTES
        && !text.chars().any(|ch| ch.is_control() && ch != '\n')
}

fn validated(text: String, secret: &impl Fn(&str) -> bool) -> Result<String, String> {
    let text = text.trim();
    if !valid_text(text) {
        return Err("请填写 512 字节以内的普通文本。".into());
    }
    if secret(text) {
        return Err("请先从全局习惯中移除凭据。".into());
    }
    Ok(text.into())
}

impl Habits {
    fn view(self, secret: impl Fn(&str) -> bool) -> View {
        let entries = self
            .entries
            .into_iter()
            .map(|entry| {
                let masked = secret(&entry.text);
                EntryView {
                    id: entry.id,
                    text: if masked { String::new() } else { entry.text },
                    masked,
                }
            })
            .collect();
        View {
            revision: self.revision,
            enabled: self.enabled,
            entries,
        }
    }

    fn texts(self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        self.entries.into_iter().map(|entry| entry.text).collect()
    }
}

fn update(
    conn: &mut Connection,
    revision: u64,
    change: Change,
    secret: impl Fn(&str) -> bool,
) -> Result<View, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut habits: Habits = research_settings::read(&tx, SECTION)?;
    if habits.revision != revision {
        return Err("全局习惯已更新，请重新读取后再保存。".into());
    }
    match change {
        Change::Enable { enabled } => habits.enabled = enabled,
        Change::Add { text } => {
            if habits.entries.len() >= MAX_ENTRIES {
                return Err("最多保存 12 条全局习惯。".into());
            }
            habits.entries.push(Habit {
                id: Uuid::new_v4().to_string(),
                text: validated(text, &secret)?,
            });
        }
        Change::Replace { id, text } => {
            let entry = habits
                .entries
                .iter_mut()
                .find(|e| e.id == id)
                .ok_or("这条全局习惯已删除。")?;
            entry.text = validated(text, &secret)?;
        }
        Change::Delete { id } => {
            let index = habits
                .entries
                .iter()
                .position(|e| e.id == id)
                .ok_or("这条全局习惯已删除。")?;
            habits.entries.remove(index);
        }
    }
    if habits.entries.iter().map(|e| e.text.len()).sum::<usize>() > TOTAL_BYTES {
        return Err("全局习惯总长度超过 3 KiB。".into());
    }
    habits.revision = revision.checked_add(1).ok_or("全局习惯版本无效。")?;
    research_settings::write(&tx, SECTION, &habits)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(habits.view(secret))
}

#[tauri::command]
pub(crate) async fn get_user_habits(store: State<'_, ChatStore>) -> Result<View, String> {
    store
        .run(|conn| {
            let habits: Habits = research_settings::read(&conn, SECTION)?;
            let keys = CredentialSnapshot::read();
            Ok(habits.view(|text| keys.contains_key(text)))
        })
        .await
}

#[tauri::command]
pub(crate) async fn edit_user_habits(
    revision: u64,
    change: Change,
    store: State<'_, ChatStore>,
) -> Result<View, String> {
    store
        .run(move |mut conn| {
            let keys = CredentialSnapshot::read();
            update(&mut conn, revision, change, |text| keys.contains_key(text))
        })
        .await
}

tokio::task_local! {static SNAPSHOT: Vec<String>;}

pub(crate) async fn scope<T>(
    store: &ChatStore,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let habits: Habits = store.read_research_setting(SECTION).await?;
    SNAPSHOT.scope(habits.texts(), work).await
}

pub(crate) fn for_request(secret: impl Fn(&str) -> bool) -> Vec<String> {
    SNAPSHOT
        .try_with(|snapshot| {
            let mut used = 0;
            snapshot
                .iter()
                .take(MAX_ENTRIES)
                .filter(|text| valid_text(text) && !secret(text))
                .take_while(|text| {
                    used += text.len();
                    used <= TOTAL_BYTES
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
