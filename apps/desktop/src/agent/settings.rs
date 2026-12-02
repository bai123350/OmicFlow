use crate::storage::chat::ChatStore;
use kagent_core::agent::research_loop::AgentSettings;
use serde::Serialize;

async fn load(store: &ChatStore) -> Result<AgentSettings, String> {
    Ok(store.agent_settings(None).await?.0)
}

async fn resolve_run(
    store: &ChatStore,
    project: Option<&str>,
    max_iterations: Option<u32>,
) -> Result<AgentSettings, String> {
    let (mut settings, _) = store.agent_settings(project).await?;
    if let Some(iterations) = max_iterations {
        settings.max_iterations = iterations;
    }
    settings.validate()
}

impl super::service::DesktopAgent<'_> {
    pub(crate) async fn run_settings(&self) -> Result<AgentSettings, String> {
        resolve_run(self.store, self.console.project, self.max_iterations).await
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

#[derive(Serialize)]
pub(crate) struct ProjectAgentSettingsView {
    #[serde(flatten)]
    settings: AgentSettingsView,
    project_override: bool,
}

impl From<(AgentSettings, bool)> for ProjectAgentSettingsView {
    fn from((settings, project_override): (AgentSettings, bool)) -> Self {
        Self {
            settings: settings.into(),
            project_override,
        }
    }
}

fn check_project(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    let valid = kagent_core::agent::research::valid_local_research_path(path);
    #[cfg(not(windows))]
    let valid = std::path::Path::new(path).is_absolute();
    if valid {
        Ok(())
    } else {
        Err("请先打开本机项目，再设置项目 Agent 预算。".into())
    }
}

#[tauri::command]
pub(crate) async fn get_project_agent_settings(
    project_path: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<ProjectAgentSettingsView, String> {
    check_project(&project_path)?;
    store
        .agent_settings(Some(&project_path))
        .await
        .map(Into::into)
}

#[tauri::command]
pub(crate) async fn save_project_agent_settings(
    project_path: String,
    settings: AgentSettings,
    store: tauri::State<'_, ChatStore>,
) -> Result<ProjectAgentSettingsView, String> {
    check_project(&project_path)?;
    store
        .set_project_agent_settings(project_path, Some(settings))
        .await
        .map(Into::into)
}

#[tauri::command]
pub(crate) async fn reset_project_agent_settings(
    project_path: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<ProjectAgentSettingsView, String> {
    check_project(&project_path)?;
    store
        .set_project_agent_settings(project_path, None)
        .await
        .map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn project_budgets_shadow_global_as_a_unit_until_reset() {
        let data = tempfile::tempdir().unwrap();
        let store = ChatStore::new(data.path().into());
        let alpha = r"C:\research\alpha";
        let beta = r"C:\research\beta";
        let global = AgentSettings {
            max_iterations: 5,
            max_search_pages: Some(2),
            max_context_sources: Some(3),
        };
        save(&store, global).await.unwrap();
        assert_eq!(
            store.agent_settings(Some(alpha)).await.unwrap(),
            (global, false)
        );
        let custom = AgentSettings {
            max_iterations: 8,
            max_search_pages: None,
            max_context_sources: Some(1),
        };
        let saved = store
            .set_project_agent_settings(alpha.into(), Some(custom))
            .await
            .unwrap();
        assert_eq!(saved, (custom, true));
        let wire = serde_json::to_value(ProjectAgentSettingsView::from(saved)).unwrap();
        assert_eq!(wire["project_override"], true);
        assert!(wire["max_search_pages"].is_null());
        assert_eq!(
            wire["default_max_iterations"],
            AgentSettings::default().max_iterations
        );
        let invalid = AgentSettings {
            max_iterations: 0,
            ..custom
        };
        assert!(store
            .set_project_agent_settings(alpha.into(), Some(invalid))
            .await
            .is_err());

        let new_global = AgentSettings {
            max_iterations: 31,
            ..global
        };
        save(&store, new_global).await.unwrap();
        let reopened = ChatStore::new(data.path().into());
        assert_eq!(
            reopened.agent_settings(Some(alpha)).await.unwrap(),
            (custom, true)
        );
        assert_eq!(
            reopened.agent_settings(Some(beta)).await.unwrap(),
            (new_global, false)
        );
        let for_send = resolve_run(&reopened, Some(alpha), Some(12)).await.unwrap();
        assert_eq!(
            for_send,
            AgentSettings {
                max_iterations: 12,
                ..custom
            }
        );
        assert_eq!(
            resolve_run(&reopened, Some(alpha), None).await.unwrap(),
            custom
        );
        assert_eq!(
            reopened
                .set_project_agent_settings(alpha.into(), None)
                .await
                .unwrap(),
            (new_global, false)
        );
        assert_eq!(
            resolve_run(&reopened, Some(alpha), None).await.unwrap(),
            new_global
        );
    }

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
        assert!(resolve_run(&store, None, Some(0)).await.is_err());
        assert_eq!(
            resolve_run(&store, None, Some(512)).await.unwrap(),
            AgentSettings {
                max_iterations: 512,
                ..budgets
            }
        );
        assert_eq!(
            resolve_run(&store, None, None).await.unwrap(),
            AgentSettings {
                max_iterations: u32::MAX,
                ..budgets
            }
        );
    }
}
