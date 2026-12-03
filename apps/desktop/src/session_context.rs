use crate::storage::chat::ChatStore;
use serde::{Deserialize, Serialize};
use std::future::Future;

const SECTION: &str = "session_context_preferences";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
    dialogue: usize,
    compact: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            dialogue: 3,
            compact: true,
        }
    }
}

#[tauri::command]
pub(crate) async fn get_session_context(
    store: tauri::State<'_, ChatStore>,
) -> Result<Preferences, String> {
    store.read_research_setting(SECTION).await
}

#[tauri::command]
pub(crate) async fn save_session_context(
    preferences: Preferences,
    store: tauri::State<'_, ChatStore>,
) -> Result<Preferences, String> {
    if preferences.dialogue > 16 {
        return Err("可见的历史对话轮数应为 0 至 16。".into());
    }
    store.write_research_setting(SECTION, preferences).await?;
    Ok(preferences)
}

tokio::task_local! { static CONTEXT: Preferences; }

pub(crate) async fn scope<F: Future<Output = Result<T, String>>, T>(
    store: &ChatStore,
    work: F,
) -> Result<T, String> {
    let preferences: Preferences = store.read_research_setting(SECTION).await?;
    if preferences.dialogue > 16 {
        return Err("会话上下文设置无效，请保存有效的历史轮数。".into());
    }
    CONTEXT.scope(preferences, work).await
}

pub(crate) fn dialogue() -> usize {
    CONTEXT
        .try_with(|prefs| prefs.dialogue)
        .unwrap_or_else(|_| Preferences::default().dialogue)
}

pub(crate) fn compact() -> bool {
    CONTEXT.try_with(|prefs| prefs.compact).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_context_preference_is_scoped_to_each_turn() {
        let sandbox = tempfile::tempdir().unwrap();
        let store = ChatStore::new(sandbox.path().into());
        assert_eq!(dialogue(), 3);
        assert!(!compact());
        store
            .write_research_setting(
                SECTION,
                Preferences {
                    dialogue: 0,
                    compact: true,
                },
            )
            .await
            .unwrap();
        scope(&store, async {
            assert_eq!(dialogue(), 0);
            assert!(compact());
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(dialogue(), 3);
        assert!(!compact());
    }
}
