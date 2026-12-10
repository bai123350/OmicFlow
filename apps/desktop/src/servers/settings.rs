use super::ssh;
use crate::storage::{chat::ChatStore, research_settings};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use tauri::{State, WebviewWindow};

const SECTION: &str = "fleet_hosts";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Host {
    host: String,
    helper: String,
}

#[tauri::command]
pub(crate) async fn load_fleet_hosts(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
    legacy: Vec<Host>,
) -> Result<Vec<Host>, String> {
    if window.label() != "main" {
        return Err("请从主窗口读取服务器配置。".into());
    }
    load(&store, legacy).await
}

async fn load(store: &ChatStore, legacy: Vec<Host>) -> Result<Vec<Host>, String> {
    if legacy.is_empty() {
        return store.read_research_setting(SECTION).await;
    }
    store
        .run(move |mut conn| {
            if let Some(saved) = research_settings::read::<Option<Vec<Host>>>(&conn, SECTION)? {
                return Ok(saved);
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            if let Some(saved) = research_settings::read::<Option<Vec<Host>>>(&tx, SECTION)? {
                return Ok(saved);
            }
            let mut hosts = Vec::<Host>::new();
            for entry in legacy {
                if ssh::validate_host(&entry.host).is_ok()
                    && ssh::validate_helper(&entry.helper).is_ok()
                    && !hosts.iter().any(|item| item.host == entry.host)
                {
                    hosts.push(entry);
                }
            }
            research_settings::write(&tx, SECTION, &hosts)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(hosts)
        })
        .await
}

#[tauri::command]
pub(crate) async fn update_fleet_host(
    window: WebviewWindow,
    store: State<'_, ChatStore>,
    host: String,
    helper: Option<String>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请从主窗口更新服务器配置。".into());
    }
    update(&store, host, helper).await
}

async fn update(store: &ChatStore, host: String, helper: Option<String>) -> Result<(), String> {
    ssh::validate_host(&host)?;
    if let Some(path) = &helper {
        ssh::validate_helper(path)?;
    }
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let mut saved: Vec<Host> = research_settings::read(&tx, SECTION)?;
            if let Some(helper) = helper {
                if saved.iter().any(|entry| entry.host == host) {
                    return Err("这台服务器已经登记。".into());
                }
                saved.push(Host { host, helper });
            } else {
                saved.retain(|entry| entry.host != host);
            }
            research_settings::write(&tx, SECTION, &saved)?;
            tx.commit().map_err(|e| e.to_string())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_hosts_import_once_and_deletions_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let host = Host {
            host: "lab".into(),
            helper: "/opt/probe.py".into(),
        };
        let invalid = Host {
            host: "-bad".into(),
            ..host.clone()
        };
        let legacy = vec![host.clone(), invalid, host.clone()];
        let saved = load(&store, legacy.clone()).await.unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].helper, host.helper);
        assert!(
            update(&store, host.host.clone(), Some("different.py".into()))
                .await
                .is_err()
        );
        update(&store, host.host, None).await.unwrap();
        drop(store);
        let reopened = ChatStore::new(dir.path().into());
        let other = ChatStore::new(dir.path().join("second-profile"));
        assert_eq!(load(&other, legacy.clone()).await.unwrap()[0].host, "lab");
        assert!(load(&reopened, legacy).await.unwrap().is_empty());
        update(&reopened, "new".into(), Some("other.py".into()))
            .await
            .unwrap();
        assert_eq!(load(&reopened, vec![]).await.unwrap()[0].host, "new");
    }
}
