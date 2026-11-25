use super::{ModelCatalog, ModelSelection};
use crate::storage::chat::ChatStore;
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::sync::Mutex;

/// Catalog discovery is independent of choosing a model. A slow provider must
/// not hold the catalog lock while the user switches to an already known model.
pub struct ModelPicker {
    catalog: Mutex<ModelCatalog>,
    refreshing: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
pub struct ModelMenu {
    pub selected: Option<ModelSelection>,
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
    async fn saved_model(&self) -> Result<Option<ModelSelection>, String> {
        self.run(|conn| {
            let value: Option<String> = conn
                .query_row(
                    "SELECT selection FROM chat_model_preference WHERE id=1",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("读取模型选择失败：{e}"))?;
            value
                .map(|s| {
                    serde_json::from_str(&s)
                        .map_err(|_| "已保存的模型选择格式无效，请重新选择。".to_owned())
                })
                .transpose()
        })
        .await
    }

    async fn save_model(&self, selection: ModelSelection) -> Result<ModelSelection, String> {
        self.run(move |conn| {
            let value = serde_json::to_string(&selection).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO chat_model_preference(id,selection) VALUES(1,?1)
                ON CONFLICT(id) DO UPDATE SET selection=excluded.selection",
                [value],
            )
            .map_err(|e| format!("保存模型选择失败：{e}"))?;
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
        let selected = match self.saved_model().await? {
            Some(saved) => saved,
            None => super::default_selection()?,
        };
        if expected.is_some_and(|expected| expected != &selected) {
            return Err("模型选择已变化，请打开模型菜单并点「刷新列表」，确认后再发送。".into());
        }
        Ok(selected)
    }
}

impl ModelPicker {
    pub async fn menu(&self, store: &ChatStore, refresh: bool) -> Result<ModelMenu, String> {
        if refresh {
            if let Ok(_guard) = self.refreshing.try_lock() {
                let updated = super::discover_catalog().await;
                *self.catalog.lock().expect("model catalog poisoned") = updated;
            } else {
                // Share the result of the discovery already in progress.
                drop(self.refreshing.lock().await);
            }
        }
        let mut catalog = self.catalog.lock().expect("model catalog poisoned").clone();
        let current = store.model_for_turn(None).await.and_then(|selection| {
            super::validate_selection(&selection)?;
            Ok(selection)
        });
        let selected = match current {
            Ok(selection) => Some(selection),
            Err(reason) => {
                if !catalog.notices.contains(&reason) {
                    catalog.notices.push(reason);
                }
                None
            }
        };
        Ok(ModelMenu { selected, catalog })
    }

    pub async fn select(
        &self,
        store: &ChatStore,
        selection: ModelSelection,
    ) -> Result<ModelSelection, String> {
        super::validate_selection(&selection)?;
        let known = self
            .catalog
            .lock()
            .expect("model catalog poisoned")
            .options
            .iter()
            .any(|option| option.selection == selection);
        if !known {
            return Err("模型不在可选列表中，请刷新后重试。".into());
        }
        store.save_model(selection).await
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
        store.save_model(cloud()).await.unwrap();
        let local = ModelSelection::local();
        let fleet = FleetMonitor::new();
        let routes = Dispatcher::default();
        let agent = DesktopAgent {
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
        store.save_model(local.clone()).await.unwrap();
        assert_eq!(
            respond(&agent, "解释一下负载均值的原理", None)
                .await
                .unwrap()
                .mode,
            "local"
        );
    }
}
