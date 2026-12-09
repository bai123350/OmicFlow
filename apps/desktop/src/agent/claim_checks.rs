use crate::{
    network, project_permissions,
    research::claim_check::{self, CheckBudget},
    storage::{
        chat::ChatStore,
        claim_checks::{BeginCheck, CheckRecord, ClaimKey},
    },
    token_usage,
};
use kagent_core::agent::research_loop::AgentSettings;
use std::time::Duration;

const CHECK_DEADLINE: Duration = Duration::from_secs(120);

fn check_budget(settings: AgentSettings) -> CheckBudget {
    let papers = settings.max_context_sources.unwrap_or(10).clamp(1, 10);
    let searches = settings
        .max_search_pages
        .unwrap_or(2)
        .min(settings.max_iterations)
        .min(papers)
        .clamp(1, 2);
    CheckBudget {
        searches: searches as usize,
        papers_per_search: (papers / searches).min(5) as usize,
        model_calls: settings.max_iterations.min(2) as usize,
    }
}

#[tauri::command]
pub(crate) async fn claim_check_history(
    target: ClaimKey,
    store: tauri::State<'_, ChatStore>,
) -> Result<Vec<CheckRecord>, String> {
    store.claim_check_history(target).await
}

#[tauri::command]
pub(crate) async fn run_claim_check(
    target: ClaimKey,
    request_id: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<CheckRecord, String> {
    run(&store, target, request_id).await
}

pub(crate) async fn run(
    store: &ChatStore,
    target: ClaimKey,
    request_id: String,
) -> Result<CheckRecord, String> {
    let (claim, original_urls, original_sources, lease) = match store
        .begin_claim_check(target.clone(), request_id.clone())
        .await?
    {
        BeginCheck::Existing(record) => return Ok(record),
        BeginCheck::Start {
            claim,
            original_urls,
            original_sources,
            lease,
        } => (claim, original_urls, original_sources, lease),
    };

    // Pin the model, routes and usage to the originating project and conversation.
    // A different conversation may be open by the time either service replies.
    let scope = Some(target.project.as_str());
    let session = Some(target.session_id);
    let work = async {
        let model = store.model_for_session(session, None).await?;
        let budget = check_budget(store.agent_settings(scope).await?.0);
        let routes = network::load(store).await?;
        let check = claim_check::run(
            store,
            &claim,
            &original_urls,
            &original_sources,
            &model,
            budget,
        );
        let check = project_permissions::scope(store, scope, check);
        let check = token_usage::scope(store, scope, session, token_usage::Origin::Desktop, check);
        network::scoped(routes, check).await
    };
    let outcome = tokio::time::timeout(CHECK_DEADLINE, work)
        .await
        .unwrap_or_else(|_| Err("本次补查超时，可从原结论重试。".into()));
    store
        .finish_claim_check(target, request_id, lease, outcome)
        .await
}
