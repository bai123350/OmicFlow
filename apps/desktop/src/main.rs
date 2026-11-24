#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod chat_model;
mod chat_store;
mod diagnosis;
mod dispatcher;
mod evidence_store;
mod job_store;
mod snapshot;

use chat_store::ChatStore;
use dispatcher::Dispatcher;
use kagent_core::chat::{validate_question, Action, ChatTurn};
use kagent_core::dispatch::parse_request;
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
async fn chat_send(
    question: String,
    request_id: Option<String>,
    store: State<'_, ChatStore>,
    fleet: State<'_, FleetMonitor>,
    routes: State<'_, Dispatcher>,
) -> Result<ChatTurn, String> {
    let question = validate_question(&question)?;
    if diagnosis::is_diagnosis(question) {
        return diagnosis::diagnose(question, &store).await;
    }
    if dispatcher::asks_job_report(question) {
        return dispatcher::report(question, &store).await;
    }
    let task = parse_request(question);
    if !matches!(task, Ok(None)) {
        let id = request_id
            .as_deref()
            .filter(|id| {
                id.len() == 36
                    && id.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    })
            })
            .ok_or("任务需要有效的请求编号，请刷新对话后重新发送。")?;
        return routes
            .submit(task.map(Option::unwrap), id, question, &store, &fleet)
            .await;
    }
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
        .manage(Dispatcher::default())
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
            resource_snapshot,
            unwatch_resources,
            chat_history,
            chat_send,
            chat_clear,
            chat_jobs,
            chat_job_evidence
        ])
        .run(tauri::generate_context!())
        .expect("cannot start Kagent desktop");
}
