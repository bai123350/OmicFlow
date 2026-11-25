use crate::storage::chat::ChatStore;
use kagent_core::agent::research_loop::AgentSettings;

pub(crate) async fn load(store: &ChatStore) -> Result<AgentSettings, String> {
    store
        .read_research_setting::<AgentSettings>("agent")
        .await?
        .validate()
}

pub(crate) async fn for_review(
    store: &ChatStore,
    max_iterations: Option<u8>,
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

#[tauri::command]
pub(crate) async fn get_agent_settings(
    store: tauri::State<'_, ChatStore>,
) -> Result<AgentSettings, String> {
    load(&store).await
}

#[tauri::command]
pub(crate) async fn save_agent_settings(
    settings: AgentSettings,
    store: tauri::State<'_, ChatStore>,
) -> Result<AgentSettings, String> {
    save(&store, settings).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn persists_valid_budgets_without_overwriting_on_invalid_edits() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        assert_eq!(load(&store).await.unwrap().max_iterations, 6);
        for n in [1, 20] {
            save(&store, AgentSettings { max_iterations: n })
                .await
                .unwrap();
        }
        for n in [0, 21] {
            assert!(save(&store, AgentSettings { max_iterations: n })
                .await
                .is_err());
            assert!(for_review(&store, Some(n)).await.is_err());
        }
        assert_eq!(for_review(&store, Some(3)).await.unwrap().max_iterations, 3);
        assert_eq!(for_review(&store, None).await.unwrap().max_iterations, 20);
        assert_eq!(
            load(&ChatStore::new(data.path().into()))
                .await
                .unwrap()
                .max_iterations,
            20
        );
    }
}
