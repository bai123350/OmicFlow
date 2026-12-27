#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod agent;
mod agent_hooks;
mod chat_receipt;
mod general_notice;
mod local_environment;
mod model_credentials;
mod models;
mod network;
mod notebook;
mod pet;
mod project_context;
mod project_permissions;
mod projects;
mod remote_access;
mod research;
mod servers;
mod session_context;
mod storage;
mod storage_settings;
mod token_usage;
mod updates;
mod user_habits;
mod voice;
mod workspace_files;

use agent::{
    dispatcher::{self, Dispatcher},
    service::DesktopAgent,
};
use chat_receipt::ChatReceipt;
use kagent_core::agent::respond;
use kagent_core::chat::ChatTurn;
use kagent_core::monitor::{FleetMonitor, HostStatus};
use models::{
    picker::{ModelMenu, ModelPicker},
    ModelSelection,
};
use servers::{local_console, ssh, windows};
use storage::{chat::ChatStore, evidence, jobs::Job};
use tauri::{Emitter, Manager, State};

#[tauri::command]
async fn terminal_snapshot(
    host: String,
    helper: String,
    store: State<'_, ChatStore>,
) -> Result<Vec<ssh::Terminal>, String> {
    // Live tmux panes are still readable if the local task history is unavailable.
    let recent = store
        .terminal_operations(host.clone(), helper.clone())
        .await
        .unwrap_or_default();
    ssh::read(&host, &helper, &recent).await
}

#[tauri::command]
async fn watch_resources(
    host: String,
    helper: Option<String>,
    fleet: State<'_, FleetMonitor>,
    routes: State<'_, Dispatcher>,
) -> Result<u64, String> {
    ssh::validate_host(&host)?;
    let helper = helper.unwrap_or_else(|| "remote/kagent_tmux.py".into());
    ssh::validate_helper(&helper)?;
    let mut paths = routes.subscriptions.lock().expect("subscriptions poisoned");
    if paths
        .values()
        .any(|(name, path)| name == &host && path != &helper)
    {
        return Err("同一主机已绑定其他辅助程序，请先移除原配置。".into());
    }
    let id = fleet.subscribe(host.clone(), |host| async move {
        ssh::read_counters(&host).await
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
            windows::read_counters()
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
async fn chat_history(
    request_id: Option<String>,
    project_path: Option<String>,
    session_id: Option<i64>,
    store: State<'_, ChatStore>,
) -> Result<Vec<ChatReceipt>, String> {
    let chat = store.active_transcript(session_id).await?;
    let project = project_path.as_deref();
    let project_turn = |turn: &ChatTurn| ChatReceipt::from_history(turn, &chat, project);
    if let Some(id) = request_id {
        let receipt = chat
            .history()
            .iter()
            .chain(chat.latest_task())
            .find(|turn| turn.request_id.as_deref() == Some(id.as_str()));
        return Ok(receipt.into_iter().map(project_turn).collect());
    }
    Ok(chat.history().iter().map(project_turn).collect())
}

#[tauri::command]
async fn chat_clear(
    session_id: i64,
    clear_journal: Option<bool>,
    store: State<'_, ChatStore>,
) -> Result<(), String> {
    let _session = store.session_gate.read().await;
    if clear_journal == Some(true) {
        store.clear_session_and_journal(session_id).await
    } else {
        store.clear_session(session_id).await
    }
}

#[tauri::command]
async fn chat_jobs(store: State<'_, ChatStore>) -> Result<Vec<Job>, String> {
    store.jobs(false).await
}

#[derive(serde::Serialize)]
struct TaskListPage {
    tasks: Vec<storage::jobs::TaskSummary>,
    has_more: bool,
}

#[tauri::command]
async fn list_task_runs(page: u32, store: State<'_, ChatStore>) -> Result<TaskListPage, String> {
    use kagent_core::agent::reports::PAGE_SIZE;
    let offset = (page as usize)
        .checked_sub(1)
        .and_then(|index| index.checked_mul(PAGE_SIZE))
        .ok_or("任务列表页码无效。")?;
    let mut tasks = store.recent_tasks(PAGE_SIZE + 1, offset).await?;
    let has_more = tasks.len() > PAGE_SIZE;
    tasks.truncate(PAGE_SIZE);
    Ok(TaskListPage { tasks, has_more })
}

#[tauri::command]
async fn chat_job_evidence(
    operation: String,
    store: State<'_, ChatStore>,
) -> Result<evidence::JobEvidence, String> {
    store.job_evidence(operation).await
}

#[tauri::command]
async fn chat_model_catalog(
    refresh: bool,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelMenu, String> {
    let routes = network::load(&store).await?;
    network::scoped(routes, picker.menu(&store, refresh)).await
}

#[tauri::command]
async fn chat_set_model(
    selection: ModelSelection,
    session_id: Option<i64>,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelSelection, String> {
    let _session = store.session_gate.read().await;
    store.verify_session(session_id).await?;
    picker.select(&store, selection).await
}

#[tauri::command]
async fn chat_set_default_model(
    selection: ModelSelection,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelSelection, String> {
    picker.set_default(&store, selection).await
}

#[tauri::command]
async fn chat_add_model(
    selection: ModelSelection,
    previous: Option<ModelSelection>,
    session_id: Option<i64>,
    picker: State<'_, ModelPicker>,
    store: State<'_, ChatStore>,
) -> Result<ModelSelection, String> {
    let _session = store.session_gate.read().await;
    store.verify_session(session_id).await?;
    match previous {
        Some(original) => picker.configure(&store, selection, Some(original)).await,
        None => picker.add(&store, selection).await,
    }
}

#[tauri::command]
fn stop_automatic_research(request_id: String, store: State<'_, ChatStore>) -> bool {
    store.stop_research(&request_id)
}

#[tauri::command]
async fn chat_send(
    question: String,
    voice_id: Option<String>,
    spoken_source: Option<usize>,
    specialist_id: Option<String>,
    workflow_id: Option<String>,
    acp_id: Option<String>,
    request_id: Option<String>,
    continue_from: Option<String>,
    read_from: Option<String>,
    model_selection: Option<ModelSelection>,
    project_path: Option<String>,
    session_id: Option<i64>,
    max_iterations: Option<u32>,
    app: tauri::AppHandle,
) -> Result<ChatReceipt, String> {
    let store = app.state::<ChatStore>();
    let _session = store.session_gate.read().await;
    store.verify_session(session_id).await?;
    if let Some(voice) = voice_id.as_deref() {
        let (Some(project), Some(session), Some(id)) =
            (project_path.as_deref(), session_id, request_id.as_deref())
        else {
            return Err("语音输入缺少会话绑定。".into());
        };
        if specialist_id.is_some()
            || acp_id.is_some()
            || workflow_id.is_some()
            || read_from.is_some() != spoken_source.is_some()
            || max_iterations.is_some()
        {
            return Err("语音输入不支持这项工具操作。".into());
        }
        let final_text = app
            .state::<voice::VoiceSessions>()
            .consume(voice, project, session, id)?;
        if final_text != question {
            return Err("语音转写与原始请求不符。".into());
        }
        if let Some(origin) = read_from.as_deref().or(continue_from.as_deref()) {
            storage::studies::verify_literature_origin(&store, project, session, origin).await?;
        }
        project_permissions::ensure(
            &store,
            Some(project),
            project_permissions::Capability::PowerShell,
        )
        .await?;
    }
    // Explicit assistants bypass the ordinary model planner.
    if acp_id.is_some() || specialist_id.is_some() || workflow_id.is_some() {
        agent::service::require_online(&question)?;
    }
    let routes = network::load(&store).await?;
    // A microphone turn may not launch external command hooks.
    let hooks = if voice_id.is_none() {
        Some(
            agent_hooks::TurnHooks::begin(
                &store,
                project_path.as_deref(),
                session_id,
                request_id.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let pet_turn = pet::Turn::start(&app);
    let announced_control = std::sync::atomic::AtomicBool::new(false);
    let progress = |_: &kagent_core::agent::research_loop::AgentRun,
                    phase: kagent_core::agent::research_loop::Phase,
                    tool: Option<&str>| {
        if let Some(id) = request_id.as_deref().filter(|id| id.len() <= 64) {
            if store.can_stop_research(id)
                && !announced_control.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                let _ = app.emit(
                    "agent-run-control",
                    serde_json::json!({"request_id":id, "can_stop":true}),
                );
            }
            let _ = app.emit(
                "agent-run-progress",
                serde_json::json!({
                    "request_id": id, "phase": phase, "tool": tool
                }),
            );
        }
    };
    let turn_store = store.for_turn(session_id);
    let agent = DesktopAgent {
        max_iterations,
        progress: Some(&progress),
        store: &turn_store,
        projects: &app.state::<projects::ProjectStore>(),
        session_id,
        fleet: &app.state::<FleetMonitor>(),
        routes: &app.state::<Dispatcher>(),
        model_selection: model_selection.as_ref(),
        console: local_console::Scope {
            console: &app.state::<local_console::LocalConsole>(),
            project: project_path.as_deref(),
        },
    };
    let event_app = app.clone();
    let event_id = request_id.clone().filter(|id| id.len() <= 64);
    let database_app = app.clone();
    let database_id = event_id.clone();
    let recorder = local_console::trace::Recorder::with_database_updates(
        agent.console.console.clone(),
        project_path.clone(),
        move |trace| {
            if let Some(id) = event_id.as_deref() {
                let _ = event_app.emit(
                    "agent-run-trace",
                    serde_json::json!({
                        "request_id": id,
                        "steps": trace.steps,
                        "elapsed_ms": trace.elapsed_ms,
                        "omitted_steps": trace.omitted_steps,
                    }),
                );
            }
        },
        move |snapshot| {
            if let Some(id) = database_id.as_deref() {
                let _ = database_app.emit("agent-run-database-searches", serde_json::json!({
                    "request_id": id, "revision": snapshot.revision,
                    "database_searches": snapshot.database_searches, "active_search": snapshot.active_search,
                }));
            }
        },
    );
    // Keep the routed turn on the heap as it passes through several scoped futures.
    let work = Box::pin(recorder.clone().run(async {
        if acp_id.is_none()
            && specialist_id.is_none()
            && workflow_id.is_none()
            && read_from.is_none()
            && continue_from.is_none()
            && max_iterations.is_none()
        {
            if let Some(query) = storage::studies::worker::public_topic(&question) {
                agent::service::require_online(&question)?;
                let project = project_path.as_deref().ok_or("请先打开课题所在项目。")?;
                agent.projects.registered_name(project.to_owned()).await?;
                return storage::studies::worker::submit(
                    &store,
                    project,
                    session_id,
                    request_id.as_deref(),
                    &question,
                    query,
                )
                .await;
            }
        }
        if let Some(voice) = voice_id.as_deref() {
            return Box::pin(agent.spoken_turn(
                &question,
                request_id.as_deref().ok_or("缺少语音请求编号")?,
                voice,
                read_from.as_deref().zip(spoken_source),
                continue_from.as_deref(),
            ))
            .await;
        }
        if let Some(id) = acp_id.as_deref() {
            if continue_from.is_some()
                || read_from.is_some()
                || specialist_id.is_some()
                || workflow_id.is_some()
            {
                return Err("请选择单一外部 Agent、工作流、专家或文献回执操作。".into());
            }
            return Box::pin(agent::acp::consult(
                &agent,
                id,
                &question,
                request_id.as_deref(),
            ))
            .await;
        }
        if let Some(id) = workflow_id.as_deref() {
            if continue_from.is_some() || read_from.is_some() || specialist_id.is_some() {
                return Err("请选择单一工作流、专家或文献回执操作。".into());
            }
            return Box::pin(agent::templates::execute(
                &agent,
                id,
                &question,
                request_id.as_deref(),
            ))
            .await;
        }
        if let Some(id) = specialist_id.as_deref() {
            if continue_from.is_some() || read_from.is_some() {
                return Err("专家咨询与文献回执操作请分别发送。".into());
            }
            return Box::pin(agent::specialists::consult(
                &agent,
                id,
                &question,
                request_id.as_deref(),
            ))
            .await;
        }
        match (continue_from.as_deref(), read_from.as_deref()) {
            (Some(_), Some(_)) => Err("请选择一项文献操作。".into()),
            (Some(source), None) => {
                Box::pin(agent.continue_from_receipt(&question, request_id.as_deref(), source))
                    .await
            }
            (None, Some(source)) => {
                Box::pin(agent.read_from_bibliography(&question, request_id.as_deref(), source))
                    .await
            }
            (None, None) => respond(&agent, &question, request_id.as_deref()).await,
        }
    }));
    let work = project_context::scope(&store, project_path.as_deref(), session_id, work);
    let work = project_permissions::scope(&store, project_path.as_deref(), work);
    let work = session_context::scope(&store, work);
    let work = user_habits::scope(&store, work);
    let result = network::scoped(
        routes,
        token_usage::scope(
            &store,
            project_path.as_deref(),
            session_id,
            token_usage::Origin::Desktop,
            work,
        ),
    )
    .await;
    if let Ok(turn) = &result {
        if let Err(error) = projects::literature_summary::capture(
            &store,
            &app.state::<projects::ProjectStore>(),
            project_path.as_deref(),
            session_id,
            turn,
        )
        .await
        {
            eprintln!("保存文献调研总结失败：{error}");
        }
    }
    if let Some(hooks) = hooks {
        hooks
            .finish(&store, result.is_ok(), recorder.snapshot().as_ref())
            .await;
    }
    pet_turn.finish(result.is_ok());
    general_notice::turn_finished(&app, &store, &result).await;
    if announced_control.load(std::sync::atomic::Ordering::Relaxed) {
        let _ = app.emit(
            "agent-run-control",
            serde_json::json!({"request_id":request_id, "can_stop":false}),
        );
    }
    Ok(ChatReceipt::sent(result?, &store, project_path.as_deref()).await)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some(std::ffi::OsStr::new("--study-worker")) {
        if let Err(message) = storage::studies::worker::headless(args) {
            eprintln!("{message}");
            std::process::exit(1);
        }
        return;
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--mcp-source")) {
        let status = match (
            args.next().and_then(|arg| arg.into_string().ok()),
            args.next(),
        ) {
            (Some(profile), None) => research::sources::serve(&profile).map_or(1, |()| 0),
            _ => 2,
        };
        std::process::exit(status);
    }
    tauri::Builder::default()
        .manage(FleetMonitor::new())
        .manage(Dispatcher::default())
        .manage(voice::VoiceSessions::default())
        .manage(ModelPicker::default())
        .manage(notebook::Kernels::default())
        .manage(pet::PetHost::default())
        .manage(remote_access::RemoteAccess::default())
        .manage(local_console::LocalConsole::default())
        .setup(|app| {
            updates::initialize(app);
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
            app.manage(projects::ProjectStore::open(directory.clone())?);
            research::cooldown::configure(&directory);
            let store = ChatStore::open(directory)?;
            let registered = app.state::<projects::ProjectStore>().inner().clone();
            tauri::async_runtime::spawn(agent::experiments::branches::tree::run_worker(
                app.handle().clone(),
                store.clone(),
                registered.clone(),
            ));
            let subscriptions = storage::studies::subscriptions::run_worker;
            tauri::async_runtime::spawn(subscriptions(store.clone(), registered.clone()));
            let monitor = store.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) =
                    storage::studies::worker::run(monitor, registered, false, false).await
                {
                    eprintln!("课题后台任务已停止。{error}");
                }
            });
            tauri::async_runtime::spawn(dispatcher::run_worker(store.clone()));
            tauri::async_runtime::spawn(agent::experiments::run_worker(store.clone()));
            tauri::async_runtime::spawn(agent::decision::run_worker(store.clone()));
            tauri::async_runtime::spawn(agent::mixed::run_worker(
                app.handle().clone(),
                store.clone(),
            ));
            tauri::async_runtime::spawn(evidence::run(store.clone()));
            app.manage(store);
            pet::restore(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::Destroyed | tauri::WindowEvent::Focused(false)
                )
            {
                window.state::<voice::VoiceSessions>().close();
            }
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                pet::main_closed(window.app_handle());
            }
        })
        .on_page_load(|webview, payload| {
            // A reload replaces the single dashboard and its subscription handles.
            if webview.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Started)
            {
                webview.state::<voice::VoiceSessions>().close();
                let routes = webview.state::<Dispatcher>();
                let mut paths = routes.subscriptions.lock().expect("subscriptions poisoned");
                paths.clear();
                webview.state::<FleetMonitor>().clear();
            }
        })
        .invoke_handler(tauri::generate_handler![
            voice::voice_start,
            voice::voice_stop,
            voice::voice_play,
            voice::voice_pause,
            voice::voice_resume,
            agent::quick_actions::quick_action_list,
            general_notice::get_general_notice_settings,
            general_notice::save_general_notice_settings,
            agent_hooks::get_hook_settings,
            agent_hooks::save_hook_settings,
            agent_hooks::preview_project_hooks,
            agent_hooks::trust_project_hooks,
            agent::acp::list_acp_agents,
            agent::acp::save_acp_agent,
            agent::acp::delete_acp_agent,
            agent::acp::test_acp_agent,
            agent::templates::list_workflow_templates,
            agent::templates::skill::workflow_skill,
            agent::templates::save_workflow_template,
            agent::templates::delete_workflow_template,
            agent::quick_actions::quick_action_save,
            updates::get_app_update_status,
            updates::check_app_update,
            updates::download_app_update,
            updates::install_app_update,
            projects::project_create,
            projects::defaults::get_project_directory_default,
            projects::defaults::save_project_directory_default,
            projects::project_open,
            projects::project_list,
            workspace_files::workspace_list_files,
            workspace_files::workspace_preview_file,
            storage::workspace_research::workspace_research_overview,
            storage::research_journal::research_journal,
            storage::studies::study_archive,
            storage::passages::research_passages,
            storage::studies::joint::joint_search_receipts,
            storage::studies::screening::study_screening,
            storage::studies::matrix::evidence_matrix,
            agent::experiments::quality::research_quality,
            storage::studies::panel::review_panel,
            storage::studies::graph::research_graph,
            agent::experiments::methods::method_template,
            agent::experiments::branches::research_branches,
            agent::experiments::branches::tree::experiment_tree,
            notebook::interactive_notebook,
            storage::studies::manuscripts::manuscript_workspace,
            storage::studies::subscriptions::research_subscriptions,
            storage::studies::subscriptions::manage_research_subscription,
            storage::studies::subscriptions::check_research_subscription,
            storage::studies::transfer::project_transfer,
            storage::research_journal::append_research_entry,
            projects::extensions::project_extensions,
            projects::extensions::packages::list_skill_packages,
            projects::extensions::packages::preview_skill_package,
            projects::extensions::packages::install_skill_package,
            projects::extensions::packages::set_skill_package_enabled,
            projects::extensions::packages::promote_skill_package,
            projects::extensions::packages::remove_skill_package,
            research::extensions::read_extension_preferences,
            research::pdf_ocr::pdf_ocr_languages,
            research::pdf_ocr::pdf_recognize_page,
            research::extensions::set_extension_enabled,
            research::extensions::set_extensions_enabled,
            research::custom_mcp::list_custom_mcp,
            research::custom_mcp::save_custom_mcp,
            research::custom_mcp::test_custom_mcp,
            research::custom_mcp::set_custom_mcp_tools,
            research::custom_mcp::set_custom_mcp_token,
            research::custom_mcp::remove_custom_mcp,
            research::custom_mcp::imports::preview_mcp_import,
            research::custom_mcp::imports::apply_mcp_import,
            projects::picker::select_project_folder,
            projects::picker::select_composer_files,
            terminal_snapshot,
            servers::settings::load_fleet_hosts,
            servers::settings::update_fleet_host,
            local_console::local_console_snapshot,
            local_console::local_console_run,
            watch_resources,
            watch_local_resources,
            servers::environment::detect_local_environment,
            local_environment::list_local_tools,
            local_environment::save_local_tool_path,
            local_environment::check_local_tool_version,
            network::network_settings,
            network::save_network_route,
            network::save_package_mirrors,
            network::get_model_api_route,
            network::save_model_api_route,
            pet::get_pet_settings,
            pet::save_pet_settings,
            pet::atlas::import_pet_atlas,
            pet::atlas::read_pet_atlas,
            project_context::get_project_context,
            project_context::save_project_context,
            project_context::preview_project_context_file,
            project_context::reload_project_context,
            project_permissions::get_project_permissions,
            project_permissions::save_project_permissions,
            research::doi::browser::get_browser_settings,
            research::doi::browser::save_browser_settings,
            research::doi::browser::open_preferred_research_source,
            token_usage::read_token_usage,
            storage_settings::read_storage_overview,
            storage_settings::preview_storage_cleanup,
            storage_settings::apply_storage_cleanup,
            storage_settings::compact_conversation_database,
            remote_access::remote_access_status,
            remote_access::remote_access_start,
            remote_access::remote_access_rotate,
            remote_access::remote_access_stop,
            resource_snapshot,
            unwatch_resources,
            chat_history,
            agent::specialists::list_specialists,
            agent::specialists::save_specialist,
            agent::specialists::delete_specialist,
            agent::settings::get_agent_settings,
            session_context::get_session_context,
            session_context::save_session_context,
            agent::settings::save_agent_settings,
            agent::settings::get_project_agent_settings,
            agent::settings::save_project_agent_settings,
            agent::settings::reset_project_agent_settings,
            research::preferences::get_literature_settings,
            research::preferences::save_literature_settings,
            projects::report::get_report_settings,
            projects::report::save_report_settings,
            projects::report::export_session_report,
            projects::literature_summary::read_literature_summary,
            projects::literature_summary::read_literature_evidence_archive,
            storage::research_settings::reset_research_settings,
            agent::memory::settings::project_named_memories,
            agent::memory::settings::project_forget_named_memory,
            user_habits::get_user_habits,
            user_habits::edit_user_habits,
            storage::sessions::chat_sessions,
            storage::sessions::chat_select_session,
            chat_model_catalog,
            chat_set_model,
            chat_set_default_model,
            chat_add_model,
            model_credentials::model_key_status,
            model_credentials::model_save_key,
            model_credentials::model_remove_key,
            model_credentials::services::list_service_credentials,
            model_credentials::services::save_service_credential,
            model_credentials::services::remove_service_credential,
            chat_send,
            stop_automatic_research,
            chat_clear,
            chat_jobs,
            list_task_runs,
            agent::plans::research_plan,
            agent::plans::export_research_report,
            agent::plans::derive_research_experiment,
            agent::plans::research_experiment_family,
            agent::claim_checks::claim_check_history,
            agent::experiments::experiment_recipes,
            agent::experiments::archive::experiment_artifact,
            agent::experiments::packages::experiment_packages,
            agent::experiments::preregistration::register_research_protocol,
            agent::experiments::preregistration::research_protocols,
            agent::experiments::preregistration::research_sample_overlap,
            agent::experiments::hypotheses::generate_hypothesis_plan,
            agent::experiments::hypotheses::hypothesis_plan_history,
            agent::experiments::inspect_experiment_script,
            agent::experiments::save_experiment_recipe,
            agent::experiments::start_registered_experiment,
            agent::experiments::start_matched_comparison,
            agent::experiments::replication::start_experiment_repetitions,
            agent::experiments::hypothesis_run::start_hypothesis_experiment,
            agent::experiments::paired::research_paired_predictions,
            agent::templates::checkpoint::workflow_checkpoints,
            token_usage::budget::project_model_budget,
            agent::experiments::multiplicity::research_multiplicity,
            storage::sessions::fork::fork_session,
            agent::experiments::registered_experiment_runs,
            agent::experiments::registered_experiment_script,
            agent::experiments::experiment_script_snapshot,
            agent::experiments::refresh_registered_experiment,
            agent::claim_checks::run_claim_check,
            agent::plans::control_research_plan,
            agent::plans::select_research_model,
            agent::plans::answer_research_question,
            agent::dispatcher::reports::task_replay,
            chat_job_evidence,
            research::doi::open_literature_doi,
            research::doi::open_pubmed_record,
            research::doi::open_research_source,
            research::citation_evidence::open_wisp_study_source
        ])
        .run(tauri::generate_context!())
        .expect("cannot start OmicFlow desktop");
}
