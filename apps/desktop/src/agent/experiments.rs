//! Run a versioned, project-registered scientific script on its enrolled Linux host.
pub(crate) mod archive;
pub(crate) mod branches;
mod catalog;
mod dialogue;
mod dispatch;
mod environment;
mod input_check;
mod matched;
pub(crate) mod methods;
pub(crate) mod multiplicity;
pub(crate) mod quality;
pub(crate) use dispatch::run_worker;
pub(crate) mod hypotheses;
pub(crate) mod hypothesis_run;
pub(crate) mod packages;
pub(crate) mod paired;
pub(crate) mod preregistration;
mod records;
pub(crate) mod replication;
pub(crate) use records::clear_finished;
#[cfg(test)]
mod tests;
mod transport;

use super::dispatcher::Dispatcher;
use crate::{projects::ProjectStore, storage::chat::ChatStore};
use catalog::Recipe;
pub(super) use dialogue::chat;
use records::Run;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use tauri::State;

/// All experiment gates use the same inclusive absolute tolerance. Subtracting
/// decimal inputs inherits rounding from both operands, not just their small
/// difference. Keep zero and sub-ULP checks strict and reject overflow.
fn within_tolerance(value: f64, target: f64, tolerance: f64) -> bool {
    let delta = (value - target).abs();
    if !delta.is_finite() || !tolerance.is_finite() || tolerance < 0.0 {
        return false;
    }
    let rounding = f64::EPSILON * value.abs().max(target.abs()).max(delta);
    delta <= tolerance || (tolerance >= rounding && delta - tolerance <= rounding)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    name: String,
    input: String,
    params: BTreeMap<String, String>,
    timeout_seconds: u32,
}

#[derive(PartialEq, Eq)]
struct SnapshotTarget {
    host: String,
    path: String,
    sha256: String,
}

async fn registered_target(
    store: &ChatStore,
    project: &str,
    session: i64,
    expected: &Recipe,
) -> Result<SnapshotTarget, String> {
    store.verify_session(Some(session)).await?;
    let project = catalog::project_key(project)?;
    let name = expected.name.clone();
    let recipe = store
        .run(move |conn| catalog::lookup(&conn, &project, &name))
        .await?;
    recipe.validate()?;
    if &recipe != expected {
        return Err("实验登记已变更，请重新打开并核对脚本。".into());
    }
    Ok(SnapshotTarget {
        host: recipe.host,
        path: format!("{}/{}", recipe.root, recipe.script),
        sha256: recipe.script_sha256,
    })
}

async fn snapshot_target(
    store: &ChatStore,
    project: &str,
    session: i64,
    id: &str,
) -> Result<SnapshotTarget, String> {
    store.verify_session(Some(session)).await?;
    let mut run = records::get(store, project, session, id).await?;
    if run.run_id != id || run.project != project || run.session_id != session {
        return Err("实验启动记录与当前项目、会话或运行编号不符。".into());
    }
    run.recipe.validate()?;
    let saved = run.receipt.take().ok_or("尚未取得运行回执。")?;
    let receipt = transport::validated_receipt(&run, saved)?;
    if receipt["script_sha256"] != run.recipe.script_sha256 {
        return Err("回执缺少与登记版本一致的脚本 SHA-256，无法核验快照。".into());
    }
    // Match remote/kagent_experiment.py::execute. Never resolve the current
    // catalog entry or fall back to the editable script in the project root.
    let program = if run.recipe.script.to_ascii_lowercase().ends_with(".py") {
        "program.py"
    } else {
        "program.R"
    };
    Ok(SnapshotTarget {
        host: run.recipe.host,
        path: format!("{}/.omicflow-runs/{id}/.inputs/{program}", run.recipe.root),
        sha256: run.recipe.script_sha256,
    })
}

fn helper(routes: &Dispatcher, host: &str) -> Result<String, String> {
    let configured = routes
        .helpers()
        .remove(host)
        .ok_or("请先在工作台添加实验使用的 Linux 服务器。")?;
    crate::servers::ssh::validate_helper(&configured)?;
    let directory = configured.rsplit_once('/').map(|(dir, _)| dir);
    Ok(match directory {
        Some(dir) => format!("{dir}/kagent_experiment.py"),
        None => "kagent_experiment.py".into(),
    })
}

async fn inspect(
    routes: &Dispatcher,
    host: &str,
    root: &str,
    script: &str,
) -> Result<String, String> {
    crate::servers::ssh::validate_host(host)?;
    catalog::validate_script(root, script)?;
    let packet = transport::call(
        host,
        &helper(routes, host)?,
        "inspect",
        json!({ "root":root,"script":script }),
    )
    .await?;
    packet["script_sha256"]
        .as_str()
        .filter(|s| transport::digest(s))
        .map(str::to_owned)
        .ok_or_else(|| "服务器没有返回有效的脚本 SHA-256，请检查远端辅助程序。".into())
}

#[tauri::command]
pub(crate) async fn inspect_experiment_script(
    project_path: String,
    host: String,
    root: String,
    script: String,
    projects: State<'_, ProjectStore>,
    routes: State<'_, Dispatcher>,
) -> Result<String, String> {
    projects.registered_name(project_path).await?;
    inspect(&routes, &host, &root, &script).await
}

#[tauri::command]
pub(crate) async fn experiment_recipes(
    project_path: String,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Recipe>, String> {
    projects.registered_name(project_path.clone()).await?;
    catalog::recipes(&store, &project_path).await
}

#[tauri::command]
pub(crate) async fn save_experiment_recipe(
    project_path: String,
    mut recipe: Recipe,
    lock_environment: Option<bool>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Recipe, String> {
    projects.registered_name(project_path.clone()).await?;
    recipe.validate_fields()?;
    if recipe.environment_lock.is_some() {
        return Err("环境锁须由服务器实测生成。".into());
    }
    if lock_environment.unwrap_or(false) {
        recipe.environment_lock = Some(environment::inspect(&routes, &recipe).await?);
    } else if inspect(&routes, &recipe.host, &recipe.root, &recipe.script).await?
        != recipe.script_sha256
    {
        return Err("脚本自预览后已更改，请重新读取并登记当前版本。".into());
    }
    catalog::save_recipe(&store, &project_path, recipe.clone()).await?;
    Ok(recipe)
}

fn request_packet(
    recipe: &Recipe,
    id: &str,
    input: &str,
    params: &BTreeMap<String, String>,
    seconds: u32,
) -> Result<serde_json::Value, String> {
    let source = recipe.inputs.get(input).ok_or("所选输入未登记。")?;
    let mut packet = json!({ "root":recipe.root,"run_id":id,
        "spec":{"script":recipe.script,"script_sha256":recipe.script_sha256,"input":source,
                "params":params,"timeout_seconds":seconds} });
    if let Some(output) = &recipe.dataset_output {
        packet["spec"]["dataset_output"] = json!(output);
    }
    if let Some(rules) = &recipe.input_check {
        packet["spec"]["input_check"] = json!(rules.encode()?);
    }
    environment::apply(&mut packet["spec"], recipe, input)?;
    Ok(packet)
}

fn run_packet(run: &Run) -> Result<serde_json::Value, String> {
    let mut packet = request_packet(
        &run.recipe,
        &run.run_id,
        &run.input,
        &run.params,
        run.timeout_seconds,
    )?;
    if let Some(hash) = &run.expected_input_sha256 {
        if run.recipe.environment_lock.is_some() && packet["spec"]["expected_input_sha256"] != *hash
        {
            return Err("预期输入与登记的环境锁不一致。".into());
        }
        packet["spec"]["expected_input_sha256"] = json!(hash);
    }
    Ok(packet)
}

// All read paths end here. An unknown receipt confers no authority to execute.
async fn observe(store: &ChatStore, run: Run) -> Result<Run, String> {
    let action = match &run.receipt {
        None => "lookup",
        Some(r) => match r["status"].as_str() {
            Some("running") => "status",
            Some("succeeded" | "failed" | "timed_out") => return Ok(run),
            _ => return Err("已保存的实验状态格式无效。".into()),
        },
    };
    let value = transport::call(&run.recipe.host, &run.helper, action, run_packet(&run)?)
        .await
        .map_err(|e| {
            format!(
                "实验 {} 尚未取得远端回执。可刷新同一运行以核对。\n{e}",
                run.run_id
            )
        })?;
    if action == "lookup" && value == json!({"run_id":run.run_id,"missing":true}) {
        // A separate worker may have saved a receipt during the remote read.
        return records::get(store, &run.project, run.session_id, &run.run_id).await;
    }
    let receipt = transport::validated_receipt(&run, value)?;
    records::update(store, &run, receipt).await
}

async fn start(
    store: &ChatStore,
    routes: &Dispatcher,
    project: &str,
    session: i64,
    id: &str,
    choice: &Choice,
    question: Option<&str>,
    baseline_id: Option<&str>,
    expected: Option<&Recipe>,
) -> Result<Run, String> {
    store.verify_session(Some(session)).await?;
    if let Some(existing) = records::find(store, project, session, id).await? {
        if existing.replication_id.is_some()
            || existing.recipe.name != choice.name
            || existing.input != choice.input
            || existing.params != choice.params
            || existing.timeout_seconds != choice.timeout_seconds
            || existing.question.as_deref() != question
            || existing.baseline_id.as_deref() != baseline_id
        {
            return Err("该请求编号已绑定其他实验参数。".into());
        }
        return dispatch::submit(store, existing).await;
    }
    let recipe = match expected {
        Some(recipe) if recipe.name == choice.name => recipe.clone(),
        Some(_) => return Err("所选实验与已登记的脚本不一致。".into()),
        None => catalog::recipes(store, project)
            .await?
            .into_iter()
            .find(|r| r.name == choice.name)
            .ok_or("本项目没有这个已登记的实验，请先登记脚本。")?,
    };
    let path = helper(routes, &recipe.host)?;
    let mut packet = request_packet(
        &recipe,
        id,
        &choice.input,
        &choice.params,
        choice.timeout_seconds,
    )?;
    if let Some(id) = baseline_id {
        let base = records::get(store, project, session, id).await?;
        let sha = base
            .receipt
            .as_ref()
            .and_then(|r| r["input_sha256"].as_str())
            .filter(|s| transport::digest(s))
            .ok_or("基线运行缺少已核验的输入哈希。")?;
        packet["spec"]["expected_input_sha256"] = json!(sha);
    }
    transport::command(&recipe.host, &path, "start", &packet)?;
    let run = records::reserve(
        store,
        project,
        session,
        id,
        &choice.name,
        &choice.input,
        &choice.params,
        choice.timeout_seconds,
        &path,
        question,
        baseline_id,
        &recipe,
    )
    .await?;
    dispatch::submit(store, run).await
}

#[tauri::command]
pub(crate) async fn start_matched_comparison(
    project_path: String,
    session_id: i64,
    study_id: i64,
    request_id: String,
    matrix_sha: String,
    samples_sha: String,
    voice_id: Option<String>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
    voices: State<'_, crate::voice::VoiceSessions>,
) -> Result<Run, String> {
    let _guard = store.session_gate.read().await;
    projects.registered_name(project_path.clone()).await?;
    records::check_id(&request_id)?;
    let spoken = voice_id.is_some();
    if let Some(voice) = voice_id {
        let text = voices.consume(&voice, &project_path, session_id, &request_id)?;
        if !matches!(
            text.trim(),
            "运行已锁定的两组比较" | "运行已锁定的两组比较。"
        ) {
            return Err("语音请求并未明确指定已锁定的两组比较。".into());
        }
        crate::project_permissions::ensure(
            &store,
            Some(&project_path),
            crate::project_permissions::Capability::PowerShell,
        )
        .await?;
    }
    let request = matched::Request {
        spoken,
        project: project_path,
        session: session_id,
        study: study_id,
        id: request_id,
        matrix: matrix_sha,
        samples: samples_sha,
    };
    request.submit(&store, &routes).await
}

#[tauri::command]
pub(crate) async fn start_registered_experiment(
    project_path: String,
    session_id: i64,
    request_id: String,
    name: String,
    input: String,
    params: BTreeMap<String, String>,
    timeout_seconds: u32,
    baseline_id: Option<String>,
    expected_recipe: Option<Recipe>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Run, String> {
    projects.registered_name(project_path.clone()).await?;
    let run = start(
        &store,
        &routes,
        &project_path,
        session_id,
        &request_id,
        &Choice {
            name,
            input,
            params,
            timeout_seconds,
        },
        None,
        baseline_id.as_deref(),
        expected_recipe.as_ref(),
    )
    .await?;
    preregistration::exposure::disclose(&store, std::slice::from_ref(&run)).await?;
    Ok(run)
}

#[tauri::command]
pub(crate) async fn registered_experiment_runs(
    project_path: String,
    session_id: i64,
    show_scores: Option<bool>,
    shown_ids: Option<Vec<String>>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Run>, String> {
    projects.registered_name(project_path.clone()).await?;
    store.verify_session(Some(session_id)).await?;
    if let Some(ids) = shown_ids {
        if show_scores != Some(true) || ids.len() > 128 {
            return Err("得分展示记录请求无效。".into());
        }
        preregistration::exposure::disclose_ids(&store, project_path, session_id, ids).await?;
        return Ok(vec![]);
    }
    let runs = records::list(&store, &project_path, session_id).await?;
    if show_scores == Some(true) {
        preregistration::exposure::disclose(&store, &runs).await?;
    }
    Ok(runs)
}

#[tauri::command]
pub(crate) async fn registered_experiment_script(
    project_path: String,
    session_id: i64,
    expected_recipe: Recipe,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<serde_json::Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let target = registered_target(&store, &project_path, session_id, &expected_recipe).await?;
    let source = crate::workspace_files::verified_remote_text(
        &routes,
        &target.host,
        &target.path,
        &target.sha256,
    )
    .await?;
    registered_target(&store, &project_path, session_id, &expected_recipe).await?;
    Ok(json!({"sha256":target.sha256,"source":source}))
}

#[tauri::command]
pub(crate) async fn experiment_script_snapshot(
    project_path: String,
    session_id: i64,
    request_id: String,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<serde_json::Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let target = snapshot_target(&store, &project_path, session_id, &request_id).await?;
    let source = crate::workspace_files::verified_remote_text(
        &routes,
        &target.host,
        &target.path,
        &target.sha256,
    )
    .await?;
    // A conversation switch or clear can invalidate the scope during SSH.
    if snapshot_target(&store, &project_path, session_id, &request_id).await? != target {
        return Err("实验记录已变化，请重新打开本次运行。".into());
    }
    Ok(json!({"run_id":request_id,"sha256":target.sha256,"source":source}))
}

#[tauri::command]
pub(crate) async fn refresh_registered_experiment(
    project_path: String,
    session_id: i64,
    request_id: String,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Run, String> {
    projects.registered_name(project_path.clone()).await?;
    store.verify_session(Some(session_id)).await?;
    let run = observe(
        &store,
        records::get(&store, &project_path, session_id, &request_id).await?,
    )
    .await?;
    preregistration::exposure::disclose(&store, std::slice::from_ref(&run)).await?;
    Ok(run)
}

/// A migrated local receipt must pass the same checks as a fresh SSH result
/// before its metrics can be included in a study brief.
pub(crate) fn checked_archive_receipt(
    spec: &str,
    value: serde_json::Value,
) -> Option<serde_json::Value> {
    let run: Run = serde_json::from_str(spec).ok()?;
    records::check_id(&run.run_id).ok()?;
    run.recipe.validate().ok()?;
    run.recipe
        .check_selection(&run.input, &run.params, run.timeout_seconds)
        .ok()?;
    transport::validated_receipt(&run, value).ok()
}
