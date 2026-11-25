use crate::storage::chat::ChatStore;
use kagent_core::agent::research_loop::AgentSettings;
use serde::Serialize;

pub(crate) async fn load(store: &ChatStore) -> Result<AgentSettings, String> {
    store
        .read_research_setting::<AgentSettings>("agent")
        .await?
        .validate()
}

pub(crate) async fn for_review(
    store: &ChatStore,
    max_iterations: Option<u32>,
) -> Result<AgentSettings, String> {
    let mut settings = load(store).await?;
    if let Some(iterations) = max_iterations {
        settings.max_iterations = iterations;
    }
    settings.validate()
}

async fn save(store: &ChatStore, settings: AgentSettings) -> Result<AgentSettings, String> {
    settings.validate()?;
    store.write_research_setting("agent", settings).await?;
    Ok(settings)
}

#[derive(Serialize)]
pub(crate) struct AgentSettingsView {
    max_iterations: u32,
    max_search_pages: Option<u32>,
    max_context_sources: Option<u32>,
    default_max_iterations: u32,
}

impl From<AgentSettings> for AgentSettingsView {
    fn from(settings: AgentSettings) -> Self {
        Self {
            max_iterations: settings.max_iterations,
            max_search_pages: settings.max_search_pages,
            max_context_sources: settings.max_context_sources,
            default_max_iterations: AgentSettings::default().max_iterations,
        }
    }
}

#[tauri::command]
pub(crate) async fn get_agent_settings(
    store: tauri::State<'_, ChatStore>,
) -> Result<AgentSettingsView, String> {
    load(&store).await.map(Into::into)
}

#[tauri::command]
pub(crate) async fn save_agent_settings(
    settings: AgentSettings,
    store: tauri::State<'_, ChatStore>,
) -> Result<AgentSettingsView, String> {
    save(&store, settings).await.map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn persists_valid_budgets_without_overwriting_on_invalid_edits() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        assert_eq!(load(&store).await.unwrap().max_iterations, 10);
        // A value explicitly stored by an older release must survive the new default.
        store
            .write_research_setting("agent", serde_json::json!({"max_iterations": 6}))
            .await
            .unwrap();
        assert_eq!(load(&store).await.unwrap().max_iterations, 6);
        let view = AgentSettingsView::from(load(&store).await.unwrap());
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({"max_iterations":6,"default_max_iterations":10,"max_search_pages":null,"max_context_sources":null})
        );
        let budgets = AgentSettings {
            max_search_pages: Some(3),
            max_context_sources: Some(8),
            ..AgentSettings::default()
        };
        for n in [1, 21, 300, u32::MAX] {
            let settings = AgentSettings {
                max_iterations: n,
                ..budgets
            };
            save(&store, settings).await.unwrap();
            let reopened = ChatStore::new(data.path().into());
            assert_eq!(load(&reopened).await.unwrap(), settings);
        }
        for invalid in [
            AgentSettings {
                max_iterations: 0,
                ..budgets
            },
            AgentSettings {
                max_search_pages: Some(0),
                ..budgets
            },
            AgentSettings {
                max_context_sources: Some(0),
                ..budgets
            },
        ] {
            assert!(save(&store, invalid).await.is_err());
        }
        assert!(for_review(&store, Some(0)).await.is_err());
        assert_eq!(
            for_review(&store, Some(512)).await.unwrap(),
            AgentSettings {
                max_iterations: 512,
                ..budgets
            }
        );
        assert_eq!(
            for_review(&store, None).await.unwrap(),
            AgentSettings {
                max_iterations: u32::MAX,
                ..budgets
            }
        );
    }
}
