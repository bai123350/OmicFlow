#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod snapshot;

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

fn main() {
    tauri::Builder::default()
        .manage(FleetMonitor::new())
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
            unwatch_resources
        ])
        .run(tauri::generate_context!())
        .expect("cannot start Kagent desktop");
}
