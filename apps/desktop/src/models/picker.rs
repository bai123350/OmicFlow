use super::catalog::{Keys, ModelOption, ModelProvider, ProviderView};
use super::{ModelCatalog, ModelSelection};
use crate::storage::chat::ChatStore;
use rusqlite::TransactionBehavior;
use serde::Serialize;
use std::sync::Mutex;

pub(crate) mod bindings;

/// Catalog discovery is independent of choosing a model. A slow provider must
/// not hold the catalog lock while the user switches to an already known model.
pub struct ModelPicker {
    catalog: Mutex<ModelCatalog>,
    refreshing: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
pub struct ModelMenu {
    pub selected: Option<ModelSelection>,
    pub default_profile: Option<ModelSelection>,
    pub saved_profiles: Vec<ModelSelection>,
    pub providers: Vec<ProviderView>,
    #[serde(flatten)]
    pub catalog: ModelCatalog,
}

impl Default for ModelPicker {
    fn default() -> Self {
        Self {
            catalog: Mutex::new(super::initial_catalog()),
            refreshing: tokio::sync::Mutex::new(()),
        }
    }
}

impl ChatStore {
    async fn added_models(&self) -> Result<Vec<ModelSelection>, String> {
        self.run(|conn| {
            conn.execute_batch(ADDED_MODELS)
                .map_err(|e| e.to_string())?;
            let mut query = conn
                .prepare("SELECT selection FROM desktop_model_catalog ORDER BY rowid")
                .map_err(|e| e.to_string())?;
            let rows = query
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.map(|row| {
                serde_json::from_str(&row.map_err(|e| e.to_string())?)
                    .map_err(|_| "已保存的模型配置格式无效。".to_owned())
            })
            .collect()
        })
        .await
    }

    async fn saved_model(&self) -> Result<Option<ModelSelection>, String> {
        self.run(|mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            bindings::initialize(&tx)?;
            let result = bindings::for_session(&tx, bindings::active(&tx)?);
            tx.commit().map_err(|e| e.to_string())?;
            result
        })
        .await
    }

    async fn saved_model_default(&self) -> Result<Option<ModelSelection>, String> {
        self.run(|mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            bindings::initialize(&tx)?;
            let result = bindings::preferred(&tx);
            tx.commit().map_err(|e| e.to_string())?;
            result
        })
        .await
    }

    async fn save_model_default(
        &self,
        selection: ModelSelection,
    ) -> Result<ModelSelection, String> {
        self.run(move |mut conn| {
            let value = serde_json::to_string(&selection).map_err(|e| e.to_string())?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            bindings::initialize(&tx)?;
            bindings::set_default(&tx, &value)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(selection)
        })
        .await
    }

    async fn save_model(
        &self,
        selection: ModelSelection,
        add_to_catalog: bool,
        previous: Option<ModelSelection>,
    ) -> Result<ModelSelection, String> {
        self.run(move |mut conn| {
            let value = serde_json::to_string(&selection).map_err(|e| e.to_string())?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            bindings::initialize(&tx)?;
            if add_to_catalog {
                tx.execute_batch(ADDED_MODELS).map_err(|e| e.to_string())?;
                if let Some(previous) = previous {
                    let original = serde_json::to_string(&previous).map_err(|e| e.to_string())?;
                    if tx
                        .execute(
                            "DELETE FROM desktop_model_catalog WHERE selection=?1",
                            [&original],
                        )
                        .map_err(|e| e.to_string())?
                        == 0
                    {
                        return Err("原模型配置已变化，请重新打开模型设置。".into());
                    }
                    bindings::replace_default(&tx, &original, &value)?;
                }
                tx.execute(
                    "INSERT OR IGNORE INTO desktop_model_catalog(selection) VALUES(?1)",
                    [&value],
                )
                .map_err(|e| format!("保存模型配置失败：{e}"))?;
            }
            bindings::bind(&tx, bindings::active(&tx)?, &value)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(selection)
        })
        .await
    }

    /// Freeze the provider and model for this inference. If another window
    /// changed the preference, an old composer cannot send to the new provider.
    pub async fn model_for_turn(
        &self,
        expected: Option<&ModelSelection>,
    ) -> Result<ModelSelection, String> {
        self.model_for_session(None, expected).await
    }

    pub(crate) async fn model_for_session(
        &self,
        session: Option<i64>,
        expected: Option<&ModelSelection>,
    ) -> Result<ModelSelection, String> {
        let selection = self
            .run(move |mut conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|e| e.to_string())?;
                bindings::initialize(&tx)?;
                let session = match session {
                    Some(id) => id,
                    None => bindings::active(&tx)?,
                };
                let saved = match bindings::for_session(&tx, session)? {
                    Some(selection) => Some(selection),
                    None => bindings::preferred(&tx)?,
                };
                tx.commit().map_err(|e| e.to_string())?;
                Ok(saved)
            })
            .await?;
        let selected = selection.map_or_else(super::default_selection, Ok)?;
        if expected.is_some_and(|expected| expected != &selected) {
            return Err("模型选择已变化，请打开模型菜单并点「刷新列表」，确认后再发送。".into());
        }
        Ok(selected)
    }
}

const ADDED_MODELS: &str =
    "CREATE TABLE IF NOT EXISTS desktop_model_catalog (selection TEXT PRIMARY KEY NOT NULL)";

fn include_model(catalog: &mut ModelCatalog, selection: &ModelSelection) {
    if let Some(label) = &selection.model {
        if !catalog
            .options
            .iter()
            .any(|item| &item.selection == selection)
        {
            catalog.options.push(ModelOption {
                selection: selection.clone(),
                label: label.clone(),
            });
        }
    }
}

impl ModelPicker {
    pub async fn menu(&self, store: &ChatStore, refresh: bool) -> Result<ModelMenu, String> {
        if refresh {
            if let Ok(_guard) = self.refreshing.try_lock() {
                let active = store.saved_model().await.ok().flatten();
                let updated = super::discover_catalog(active.as_ref()).await;
                *self.catalog.lock().expect("model catalog poisoned") = updated;
            } else {
                // Share the result of the discovery already in progress.
                drop(self.refreshing.lock().await);
            }
        }
        let mut catalog = self.catalog.lock().expect("model catalog poisoned").clone();
        let keys = Keys::read();
        catalog
            .options
            .retain(|item| keys.for_selection(&item.selection).is_ok());
        let saved_profiles = store.added_models().await?;
        for saved in &saved_profiles {
            if keys.for_selection(saved).is_ok() {
                include_model(&mut catalog, saved);
            }
        }
        let current = store.model_for_turn(None).await.and_then(|selection| {
            keys.for_selection(&selection)?;
            Ok(selection)
        });
        let selected = match current {
            Ok(selection) => {
                include_model(&mut catalog, &selection);
                Some(selection)
            }
            Err(reason) => {
                if !catalog.notices.contains(&reason) {
                    catalog.notices.push(reason);
                }
                None
            }
        };
        Ok(ModelMenu {
            providers: keys.providers(selected.as_ref()),
            default_profile: store.saved_model_default().await.unwrap_or_default(),
            selected,
            saved_profiles,
            catalog,
        })
    }

    pub async fn select(
        &self,
        store: &ChatStore,
        selection: ModelSelection,
    ) -> Result<ModelSelection, String> {
        self.require_known(store, &selection).await?;
        store.save_model(selection, false, None).await
    }

    pub async fn set_default(
        &self,
        store: &ChatStore,
        selection: ModelSelection,
    ) -> Result<ModelSelection, String> {
        self.require_known(store, &selection).await?;
        store.save_model_default(selection).await
    }

    pub(crate) async fn require_known(
        &self,
        store: &ChatStore,
        selection: &ModelSelection,
    ) -> Result<(), String> {
        super::validate_selection(selection)?;
        let known = self
            .catalog
            .lock()
            .expect("model catalog poisoned")
            .options
            .iter()
            .any(|option| &option.selection == selection);
        if !known
            && !store.added_models().await?.contains(selection)
            && store.saved_model().await?.as_ref() != Some(selection)
        {
            return Err("模型不在可选列表中，请刷新后重试。".into());
        }
        Ok(())
    }

    pub async fn add(
        &self,
        store: &ChatStore,
        selection: ModelSelection,
    ) -> Result<ModelSelection, String> {
        self.configure(store, selection, None).await
    }

    pub async fn configure(
        &self,
        store: &ChatStore,
        mut selection: ModelSelection,
        previous: Option<ModelSelection>,
    ) -> Result<ModelSelection, String> {
        if selection.provider == ModelProvider::Local {
            return Err("请为模型选择一个服务商。".into());
        }
        let keys = Keys::read();
        keys.for_selection(&selection)?;
        if selection.provider.base_env().is_some() {
            selection.base_url = Some(
                selection
                    .provider
                    .base_url(selection.base_url.as_deref())?
                    .to_string(),
            );
        }
        store.save_model(selection, true, previous).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{dispatcher::Dispatcher, service::DesktopAgent};
    use kagent_core::{agent::respond, monitor::FleetMonitor};

    fn cloud() -> ModelSelection {
        serde_json::from_value(serde_json::json!({"provider":"anthropic","model":"fixture-chat"}))
            .unwrap()
    }

    #[tokio::test]
    async fn manual_models_persist_independently_for_each_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let picker = ModelPicker::default();
        let at = |base: &str| ModelSelection {
            model: Some("research-model:v2".into()),
            provider: ModelProvider::Custom,
            base_url: Some(base.into()),
        };
        let first = picker
            .add(&store, at("https://alpha.example/v1"))
            .await
            .unwrap();
        assert_eq!(first.base_url.as_deref(), Some("https://alpha.example/v1/"));
        picker.add(&store, first.clone()).await.unwrap();
        let second = picker
            .add(&store, at("https://beta.example/v1"))
            .await
            .unwrap();
        assert!(store.model_for_turn(Some(&first)).await.is_err());
        assert!(picker
            .add(&store, at("https://user:password@example.org/v1"))
            .await
            .is_err());
        let reopened = ChatStore::new(dir.path().into());
        let picker = ModelPicker::default();
        let menu = picker.menu(&reopened, false).await.unwrap();
        assert_eq!(menu.selected, Some(second.clone()));
        assert_eq!(menu.saved_profiles, [first.clone(), second.clone()]);
        assert_eq!(
            menu.catalog
                .options
                .iter()
                .filter(|o| o.selection.provider == ModelProvider::Custom
                    && o.selection.model.as_deref() == Some("research-model:v2"))
                .count(),
            2
        );
        assert_eq!(
            picker.select(&reopened, first.clone()).await.unwrap(),
            first
        );
        let updated = picker
            .configure(
                &reopened,
                at("https://gamma.example/v1"),
                Some(first.clone()),
            )
            .await
            .unwrap();
        assert!(picker
            .configure(&reopened, first.clone(), Some(first))
            .await
            .is_err());
        let menu = picker.menu(&reopened, false).await.unwrap();
        assert_eq!(menu.selected, Some(updated.clone()));
        assert_eq!(menu.saved_profiles, [second, updated]);
    }

    #[tokio::test]
    async fn upgrades_a_v2_conversation_and_keeps_the_model_after_clear_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let (revision, mut chat) = store.load().await.unwrap();
        chat.record_job_report("任务状态", "示例回执".into());
        store.save(revision, chat).await.unwrap();
        store
            .run(|conn| {
                conn.execute_batch("DROP TABLE chat_model_preference; PRAGMA user_version=2")
                    .unwrap();
                Ok(())
            })
            .await
            .unwrap();
        let store = ChatStore::new(dir.path().into());
        assert!(store.saved_model().await.unwrap().is_none());
        assert_eq!(
            store.load().await.unwrap().1.history()[0].answer,
            "示例回执"
        );
        let picker = ModelPicker::default();
        picker
            .select(&store, ModelSelection::local())
            .await
            .unwrap();
        store.clear().await.unwrap();
        let reopened = ChatStore::new(dir.path().into());
        let menu = picker.menu(&reopened, false).await.unwrap();
        assert_eq!(menu.selected, Some(ModelSelection::local()));
        assert!(menu
            .catalog
            .options
            .iter()
            .any(|o| o.selection == ModelSelection::local()));
    }

    #[tokio::test]
    async fn invalid_stored_choice_can_be_repaired_and_unknown_ids_cannot_overwrite_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store
            .run(|conn| {
                conn.execute("INSERT INTO chat_model_preference VALUES(1,'invalid')", [])
                    .unwrap();
                Ok(())
            })
            .await
            .unwrap();
        let picker = ModelPicker::default();
        let menu = picker.menu(&store, false).await.unwrap();
        assert!(menu.selected.is_none() && !menu.catalog.notices.is_empty());
        picker
            .select(&store, ModelSelection::local())
            .await
            .unwrap();
        let invalid: ModelSelection =
            serde_json::from_value(serde_json::json!({"provider":"local","model":"unknown"}))
                .unwrap();
        assert!(picker.select(&store, invalid).await.is_err());
        assert_eq!(
            store.saved_model().await.unwrap(),
            Some(ModelSelection::local())
        );
    }

    #[tokio::test]
    async fn stale_composer_never_sends_to_a_different_model_and_local_tools_still_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store.save_model(cloud(), false, None).await.unwrap();
        let local = ModelSelection::local();
        let fleet = FleetMonitor::new();
        let routes = Dispatcher::default();
        let agent = DesktopAgent {
            max_iterations: None,
            projects: &crate::projects::ProjectStore::new(dir.path().into()),
            session_id: None,
            progress: None,
            store: &store,
            fleet: &fleet,
            routes: &routes,
            model_selection: Some(&local),
            console: crate::servers::local_console::Scope {
                console: &Default::default(),
                project: None,
            },
        };
        let error = respond(&agent, "解释一下负载均值的原理", None)
            .await
            .unwrap_err();
        assert!(error.contains("模型选择已变化"), "{error}");
        assert!(store.load().await.unwrap().1.history().is_empty());
        let turn = respond(&agent, "有哪些服务器？", None).await.unwrap();
        assert_eq!(turn.mode, "local");
        store.save_model(local.clone(), false, None).await.unwrap();
        assert_eq!(
            respond(&agent, "解释一下负载均值的原理", None)
                .await
                .unwrap()
                .mode,
            "local"
        );
    }
}
