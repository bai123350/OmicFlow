use super::ssh;
use crate::storage::{chat::ChatStore, research_settings};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tauri::{State, WebviewWindow};

const SECTION: &str = "fleet_hosts";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Host {
    host: String,
    helper: String,
    #[serde(default)]
    generation: String,
}

fn new_generation(conn: &Connection) -> Result<String, String> {
    conn.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
        .map_err(|e| e.to_string())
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
    store
        .run(move |mut conn| {
            match research_settings::read::<Option<Vec<Host>>>(&conn, SECTION)? {
                Some(saved) if saved.iter().all(|host| !host.generation.is_empty()) => {
                    return Ok(saved)
                }
                None if legacy.is_empty() => return Ok(Vec::new()),
                _ => (),
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let mut hosts = match research_settings::read::<Option<Vec<Host>>>(&tx, SECTION)? {
                Some(saved) => saved,
                None => {
                    let mut hosts = Vec::<Host>::new();
                    for mut entry in legacy {
                        if ssh::validate_host(&entry.host).is_ok()
                            && ssh::validate_helper(&entry.helper).is_ok()
                            && !hosts.iter().any(|item| item.host == entry.host)
                        {
                            entry.generation.clear();
                            hosts.push(entry);
                        }
                    }
                    hosts
                }
            };
            for host in &mut hosts {
                if host.generation.is_empty() {
                    host.generation = new_generation(&tx)?;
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
    expected_generation: Option<String>,
) -> Result<Option<String>, String> {
    if window.label() != "main" {
        return Err("请从主窗口更新服务器配置。".into());
    }
    update(&store, host, helper, expected_generation).await
}

async fn update(
    store: &ChatStore,
    host: String,
    helper: Option<String>,
    expected_generation: Option<String>,
) -> Result<Option<String>, String> {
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
            let generation = if let Some(helper) = helper {
                if saved.iter().any(|entry| entry.host == host) {
                    return Err("这台服务器已经登记。".into());
                }
                let generation = new_generation(&tx)?;
                saved.push(Host {
                    host,
                    helper,
                    generation: generation.clone(),
                });
                Some(generation)
            } else {
                let expected = expected_generation
                    .filter(|id| !id.is_empty())
                    .ok_or("缺少服务器登记版本，请重新加载主机列表。")?;
                let Some(index) = saved.iter().position(|entry| entry.host == host) else {
                    return Ok(None);
                };
                if saved[index].generation != expected {
                    return Err("这台服务器已重新登记，请重新打开应用以加载最新配置。".into());
                }
                saved.remove(index);
                None
            };
            research_settings::write(&tx, SECTION, &saved)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(generation)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn existing_sqlite_hosts_receive_a_stable_registration_generation() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let legacy = serde_json::json!([{"host":"lab","helper":"probe.py"}]);
        store.write_research_setting(SECTION, legacy).await.unwrap();

        let first = serde_json::to_value(load(&store, vec![]).await.unwrap()).unwrap();
        assert!(first[0]["generation"]
            .as_str()
            .is_some_and(|id| !id.is_empty()));
        let reopened = ChatStore::new(dir.path().into());
        let next = serde_json::to_value(load(&reopened, vec![]).await.unwrap()).unwrap();
        assert_eq!(first, next);
    }

    #[tokio::test]
    async fn legacy_hosts_import_once_and_deletions_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let host = Host {
            host: "lab".into(),
            helper: "/opt/probe.py".into(),
            generation: String::new(),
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
            update(&store, host.host.clone(), Some("different.py".into()), None)
                .await
                .is_err()
        );
        update(&store, host.host, None, Some(saved[0].generation.clone()))
            .await
            .unwrap();
        drop(store);
        let reopened = ChatStore::new(dir.path().into());
        let other = ChatStore::new(dir.path().join("second-profile"));
        assert_eq!(load(&other, legacy.clone()).await.unwrap()[0].host, "lab");
        assert!(load(&reopened, legacy).await.unwrap().is_empty());
        update(&reopened, "new".into(), Some("other.py".into()), None)
            .await
            .unwrap();
        assert_eq!(load(&reopened, vec![]).await.unwrap()[0].host, "new");
    }

    #[tokio::test]
    async fn delayed_delete_cannot_remove_a_new_registration_even_for_the_same_helper() {
        let dir = tempfile::tempdir().unwrap();
        let first = ChatStore::new(dir.path().into());
        let second = ChatStore::new(dir.path().into());
        let add = || Some("same-helper.py".to_string());
        let old = update(&first, "lab".into(), add(), None)
            .await
            .unwrap()
            .unwrap();
        update(&second, "lab".into(), None, Some(old.clone()))
            .await
            .unwrap();
        let new = update(&second, "lab".into(), add(), None)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(old, new);
        assert!(update(&first, "lab".into(), None, Some(old)).await.is_err());
        assert!(update(&first, "lab".into(), None, None).await.is_err());
        assert_eq!(load(&first, vec![]).await.unwrap()[0].generation, new);
    }
}
