#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod snapshot;

#[tauri::command]
async fn terminal_snapshot(
    host: String,
    helper: String,
) -> Result<Vec<snapshot::Terminal>, String> {
    snapshot::read(&host, &helper).await
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![terminal_snapshot])
        .run(tauri::generate_context!())
        .expect("cannot start Kagent desktop");
}
