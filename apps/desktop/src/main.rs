#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod chat_model;
mod chat_store;
mod snapshot;

use chat_store::ChatStore;
use kagent_core::chat::{validate_question, Action, ChatTurn};
use kagent_core::monitor::{FleetMonitor, HostStatus};
use tauri::{Manager, State};

#[tauri::command]
async fn terminal_snapshot(
    host: String,
    helper: String,
) -> Result<Vec<snapshot::Terminal>, String> {
    snapshot::read(&host, &helper).await
}

#[tauri::command]
async fn watch_resources(host: String, fleet: State<'_, FleetMonitor>) -> Result<u64, String> {
    snapshot::validate_host(&host)?;
    Ok(fleet.subscribe(
        host,
        |host| async move { snapshot::read_counters(&host).await },
    ))
}

#[tauri::command]
fn resource_snapshot(id: u64, fleet: State<'_, FleetMonitor>) -> Option<HostStatus> {
    fleet.snapshot(id)
}

#[tauri::command]
fn unwatch_resources(id: u64, fleet: State<'_, FleetMonitor>) {
    fleet.unsubscribe(id);
}

#[tauri::command]
async fn chat_history(store: State<'_, ChatStore>) -> Result<Vec<ChatTurn>, String> {
    Ok(store.load().await?.1.history().to_vec())
}

#[tauri::command]
async fn chat_clear(store: State<'_, ChatStore>) -> Result<(), String> {
    store.clear().await
}

#[tauri::command]
async fn chat_send(
    question: String,
    store: State<'_, ChatStore>,
    fleet: State<'_, FleetMonitor>,
) -> Result<ChatTurn, String> {
    let question = validate_question(&question)?;
    let (revision, mut conversation) = store.load().await?;
    let sources = fleet.all_snapshots();
    let local = conversation.local_plan(question, &sources);
    let (plan, mode, sources) = match local.action {
        Action::Discuss | Action::Clarify => {
            let context = conversation.model_context(&sources);
            match chat_model::propose(question, context).await? {
                // A host can disappear or its sample expire during inference.
                Some(plan) => (plan, "model", fleet.all_snapshots()),
                None => (local, "local", sources),
            }
        }
        _ => (local, "local", sources),
    };
    let turn = conversation.apply(plan, question, &sources, mode)?;
    store.save(revision, conversation).await?;
    Ok(turn)
}

fn main() {
    tauri::Builder::default()
        .manage(FleetMonitor::new())
        .setup(|app| {
            let directory = match std::env::var_os("KAGENT_DATA_DIR") {
                Some(path) => {
                    let path = std::path::PathBuf::from(path);
                    if !path.is_absolute() {
                        return Err("KAGENT_DATA_DIR 需要使用绝对路径".into());
                    }
                    path
                }
                None => app.path().app_local_data_dir()?,
            };
            app.manage(ChatStore::new(directory));
            Ok(())
        })
        .on_page_load(|webview, payload| {
            // A reload replaces the single dashboard and its subscription handles.
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                webview.state::<FleetMonitor>().clear();
            }
        })
        .invoke_handler(tauri::generate_handler![
            terminal_snapshot,
            watch_resources,
            resource_snapshot,
            unwatch_resources,
            chat_history,
            chat_send,
            chat_clear
        ])
        .run(tauri::generate_context!())
        .expect("cannot start Kagent desktop");
}
