use super::{hypotheses, records::Run, start, Choice};
use crate::{agent::dispatcher::Dispatcher, projects::ProjectStore, storage::chat::ChatStore};
use tauri::State;

/// A plan authorizes one immutable selection. Reopening or retrying confirmation
/// uses the same run ID, including after a lost remote acknowledgement.
pub(super) async fn confirm(
    store: &ChatStore,
    routes: &Dispatcher,
    project: &str,
    session: i64,
    plan_id: &str,
) -> Result<Run, String> {
    store.verify_session(Some(session)).await?;
    let plan = hypotheses::get(store, project, session, plan_id).await?;
    let selected = plan.selected.ok_or("方案仍缺少区分两种解释的观测。")?;
    let question = format!("竞争假设方案 {}", plan.plan_id);
    let choice = Choice {
        name: selected.recipe.name.clone(),
        input: selected.input,
        params: selected.params,
        timeout_seconds: selected.timeout_seconds,
    };
    start(
        store,
        routes,
        project,
        session,
        plan_id,
        &choice,
        Some(&question),
        selected.baseline_id.as_deref(),
        Some(&selected.recipe),
    )
    .await
}

#[tauri::command]
pub(crate) async fn start_hypothesis_experiment(
    project_path: String,
    session_id: i64,
    plan_id: String,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Run, String> {
    projects.registered_name(project_path.clone()).await?;
    confirm(&store, &routes, &project_path, session_id, &plan_id).await
}
