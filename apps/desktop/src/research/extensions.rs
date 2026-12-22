use super::{
    paper_skills::{self, BuiltinSkill},
    pubmed, sources,
};
use crate::storage::chat::ChatStore;
use serde::Serialize;
use std::collections::BTreeMap;

const SECTION: &str = "extensions";

fn builtin_ids() -> impl Iterator<Item = &'static str> {
    std::iter::once("pubmed")
        .chain(sources::all().map(|source| source.id))
        .chain(paper_skills::all().map(|skill| skill.name))
}

#[derive(Debug, Serialize)]
pub(crate) struct ExtensionPreferences {
    enabled: BTreeMap<&'static str, bool>,
    builtin_skills: Vec<&'static BuiltinSkill>,
    builtin_sources: Vec<&'static sources::Source>,
    pubmed_url: &'static str,
}

impl ExtensionPreferences {
    fn from_saved(saved: BTreeMap<String, bool>) -> Self {
        Self {
            enabled: builtin_ids()
                .map(|id| (id, saved.get(id).copied().unwrap_or(true)))
                .collect(),
            builtin_skills: paper_skills::all().collect(),
            builtin_sources: sources::all().collect(),
            pubmed_url: pubmed::ENDPOINT,
        }
    }

    pub(crate) async fn load(store: &ChatStore) -> Result<Self, String> {
        Ok(Self::from_saved(
            store.read_research_setting(SECTION).await?,
        ))
    }

    pub(crate) fn enabled(&self, id: &str) -> bool {
        self.enabled.get(id).copied().unwrap_or(false)
    }

    pub(crate) async fn set(store: &ChatStore, id: &str, enabled: bool) -> Result<Self, String> {
        Self::set_many(store, &[id.to_owned()], enabled).await
    }

    async fn set_many(store: &ChatStore, ids: &[String], enabled: bool) -> Result<Self, String> {
        if ids.is_empty() || ids.len() > builtin_ids().count() {
            return Err("请选择要修改的内置扩展。".into());
        }
        let ids: Vec<_> = ids
            .iter()
            .map(|id| {
                builtin_ids()
                    .find(|&known| known == id)
                    .ok_or("未知的内置扩展。")
            })
            .collect::<Result<_, _>>()?;
        let saved = store
            .update_research_setting(SECTION, move |saved: &mut BTreeMap<String, bool>| {
                for id in ids {
                    saved.insert(id.to_owned(), enabled);
                }
            })
            .await?;
        Ok(Self::from_saved(saved))
    }
}

#[tauri::command]
pub(crate) async fn read_extension_preferences(
    store: tauri::State<'_, ChatStore>,
) -> Result<ExtensionPreferences, String> {
    ExtensionPreferences::load(&store).await
}

#[tauri::command]
pub(crate) async fn set_extension_enabled(
    id: String,
    enabled: bool,
    store: tauri::State<'_, ChatStore>,
) -> Result<ExtensionPreferences, String> {
    ExtensionPreferences::set(&store, &id, enabled).await
}

#[tauri::command]
pub(crate) async fn set_extensions_enabled(
    ids: Vec<String>,
    enabled: bool,
    store: tauri::State<'_, ChatStore>,
) -> Result<ExtensionPreferences, String> {
    ExtensionPreferences::set_many(&store, &ids, enabled).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn batch_update_validates_all_ids_before_updating_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let valid = ["pubmed".into(), "crossref".into()];
        ExtensionPreferences::set_many(&store, &valid, false)
            .await
            .unwrap();
        let invalid = ["crossref".into(), "project-connector".into()];
        assert!(ExtensionPreferences::set_many(&store, &invalid, true)
            .await
            .is_err());
        let prefs = ExtensionPreferences::load(&store).await.unwrap();
        assert!(
            !prefs.enabled("pubmed") && !prefs.enabled("crossref") && prefs.enabled("openalex")
        );
    }

    #[tokio::test]
    async fn older_databases_default_to_the_complete_builtin_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        store
            .write_research_setting("literature", serde_json::json!({"rows":5}))
            .await
            .unwrap();
        let prefs = ExtensionPreferences::load(&store).await.unwrap();
        let wire = serde_json::to_value(&prefs).unwrap();
        assert_eq!(
            wire["enabled"].as_object().unwrap().len(),
            builtin_ids().count()
        );
        assert!(builtin_ids().all(|id| wire["enabled"][id] == true));
        assert_eq!(wire["builtin_sources"].as_array().unwrap().len(), 12);
        assert!(prefs.enabled("geo"));
        assert_eq!(
            wire["builtin_skills"],
            serde_json::to_value(paper_skills::all().collect::<Vec<_>>()).unwrap()
        );
        assert_eq!(wire["pubmed_url"], pubmed::ENDPOINT);
        assert!(!prefs.enabled("project-only"));
        assert!(ExtensionPreferences::set(&store, "project-only", false)
            .await
            .is_err());
        let saved: BTreeMap<String, bool> = store.read_research_setting(SECTION).await.unwrap();
        assert!(saved.is_empty());
    }

    #[tokio::test]
    async fn concurrent_single_switch_edits_survive_a_restart_and_chat_clear() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let second = ChatStore::new(dir.path().into());
        let (a, b) = tokio::join!(
            ExtensionPreferences::set(&store, "pubmed", false),
            ExtensionPreferences::set(&second, "paper-close-reading", false)
        );
        assert!(!a.unwrap().enabled("pubmed"));
        assert!(!b.unwrap().enabled("paper-close-reading"));
        store.clear().await.unwrap();
        let reopened = ChatStore::new(dir.path().into());
        let prefs = ExtensionPreferences::load(&reopened).await.unwrap();
        assert!(!prefs.enabled("pubmed") && !prefs.enabled("paper-close-reading"));
        assert!(prefs.enabled("paper-comparison") && prefs.enabled("paper-methods-review"));
        let prefs = ExtensionPreferences::set(&reopened, "pubmed", true)
            .await
            .unwrap();
        assert!(prefs.enabled("pubmed") && !prefs.enabled("paper-close-reading"));
        let prefs = ExtensionPreferences::set(&reopened, "datacite", false)
            .await
            .unwrap();
        assert!(!prefs.enabled("datacite") && prefs.enabled("zenodo"));
    }
}
