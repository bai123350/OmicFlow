#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod agent_memory;
mod agent_service;
mod chat_model;
mod chat_store;
mod diagnosis;
mod dispatcher;
mod doi;
mod evidence_store;
mod job_store;
mod literature_search;
mod local_research;
mod model_picker;
mod snapshot;
mod windows_monitor;

use chat_model::ModelSelection;
use chat_store::ChatStore;
use dispatcher::Dispatcher;
use kagent_core::agent::respond;
use kagent_core::chat::ChatTurn;
use kagent_core::monitor::{FleetMonitor, HostStatus};
use model_picker::{ModelMenu, ModelPicker};
use tauri::{Manager, State};

#[tauri::command]
async fn terminal_snapshot(
    host: String,
    helper: String,
) -> Result<Vec<snapshot::Terminal>, String> {
    snapshot::read(&host, &helper).await
}

#[tauri::command]
async fn watch_resources(
    host: String,
    helper: Option<String>,
    fleet: State<'_, FleetMonitor>,
    routes: State<'_, Dispatcher>,
) -> Result<u64, String> {
    snapshot::validate_host(&host)?;
    let helper = helper.unwrap_or_else(|| "remote/kagent_tmux.py".into());
    snapshot::validate_helper(&helper)?;
    let mut paths = routes.subscriptions.lock().expect("subscriptions poisoned");
    if paths
        .values()
        .any(|(name, path)| name == &host && path != &helper)
    {
        return Err("同一主机已绑定其他辅助程序，请先移除原配置。".into());
    }
    let id = fleet.subscribe(host.clone(), |host| async move {
        snapshot::read_counters(&host).await
    });
    paths.insert(id, (host, helper));
    Ok(id)
}

#[tauri::command]
async fn watch_local_resources(fleet: State<'_, FleetMonitor>) -> Result<u64, String> {
    if !cfg!(target_os = "windows") {
        return Err("本机资源监测目前支持 Windows。".into());
    }
    Ok(
        fleet.subscribe(kagent_core::agent::node::LOCAL_WINDOWS.into(), |_| {
            windows_monitor::read_counters()
        }),
    )
}

#[tauri::command]
fn resource_snapshot(id: u64, fleet: State<'_, FleetMonitor>) -> Option<HostStatus> {
    fleet.snapshot(id)
}

#[tauri::command]
fn unwatch_resources(id: u64, fleet: State<'_, FleetMonitor>, routes: State<'_, Dispatcher>) {
    let mut paths = routes.subscriptions.lock().expect("subscriptions poisoned");
    paths.remove(&id);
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
async fn chat_jobs(store: State<'_, ChatStore>) -> Result<Vec<job_store::Job>, String> {
    store.jobs(false).await
}

#[tauri::command]
async fn chat_job_evidence(
    operation: String,
    store: State<'_, ChatStore>,
) -> Result<evidence_store::JobEvidence, String> {
    store.job_evidence(operation).await
}

#[tauri::command]
async fn chat_model_catalog(
    refresh: bool,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelMenu, String> {
    picker.menu(&store, refresh).await
}

#[tauri::command]
async fn chat_set_model(
    selection: ModelSelection,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelSelection, String> {
    picker.select(&store, selection).await
}

#[tauri::command]
async fn chat_send(
    question: String,
    request_id: Option<String>,
    model_selection: Option<ModelSelection>,
    store: State<'_, ChatStore>,
    fleet: State<'_, FleetMonitor>,
    routes: State<'_, Dispatcher>,
) -> Result<ChatTurn, String> {
    let agent = agent_service::DesktopAgent {
        store: &store,
        fleet: &fleet,
        routes: &routes,
        model_selection: model_selection.as_ref(),
    };
    respond(&agent, &question, request_id.as_deref()).await
}

fn main() {
    tauri::Builder::default()
        .manage(FleetMonitor::new())
        .manage(Dispatcher::default())
        .manage(ModelPicker::default())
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
            let store = ChatStore::new(directory);
            tauri::async_runtime::spawn(dispatcher::run_worker(store.clone()));
            tauri::async_runtime::spawn(evidence_store::run(store.clone()));
            app.manage(store);
            Ok(())
        })
        .on_page_load(|webview, payload| {
            // A reload replaces the single dashboard and its subscription handles.
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                let routes = webview.state::<Dispatcher>();
                let mut paths = routes.subscriptions.lock().expect("subscriptions poisoned");
                paths.clear();
                webview.state::<FleetMonitor>().clear();
            }
        })
        .invoke_handler(tauri::generate_handler![
            terminal_snapshot,
            watch_resources,
            watch_local_resources,
            resource_snapshot,
            unwatch_resources,
            chat_history,
            chat_model_catalog,
            chat_set_model,
            chat_send,
            chat_clear,
            chat_jobs,
            chat_job_evidence,
            doi::open_literature_doi
        ])
        .run(tauri::generate_context!())
        .expect("cannot start Kagent desktop");
}
