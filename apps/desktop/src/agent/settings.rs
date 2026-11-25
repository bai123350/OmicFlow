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
    match max_iterations {
        Some(max_iterations) => AgentSettings { max_iterations }.validate(),
        None => load(store).await,
    }
}

async fn save(store: &ChatStore, settings: AgentSettings) -> Result<AgentSettings, String> {
    settings.validate()?;
    store.write_research_setting("agent", settings).await?;
    Ok(settings)
}

#[derive(Serialize)]
pub(crate) struct AgentSettingsView {
    max_iterations: u32,
    default_max_iterations: u32,
}

impl From<AgentSettings> for AgentSettingsView {
    fn from(settings: AgentSettings) -> Self {
        Self {
            max_iterations: settings.max_iterations,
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
            serde_json::json!({"max_iterations":6,"default_max_iterations":10})
        );
        for n in [1, 21, 300, u32::MAX] {
            save(&store, AgentSettings { max_iterations: n })
                .await
                .unwrap();
            let reopened = ChatStore::new(data.path().into());
            assert_eq!(load(&reopened).await.unwrap().max_iterations, n);
        }
        assert!(save(&store, AgentSettings { max_iterations: 0 })
            .await
            .is_err());
        assert!(for_review(&store, Some(0)).await.is_err());
        assert_eq!(
            for_review(&store, Some(512)).await.unwrap().max_iterations,
            512
        );
        assert_eq!(
            for_review(&store, None).await.unwrap().max_iterations,
            u32::MAX
        );
    }
}
