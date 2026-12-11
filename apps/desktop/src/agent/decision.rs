//! Schedule model calls only for durably claimed research decisions.
use crate::storage::workers::Queue;
use crate::{
    models::{self, ModelSelection},
    project_permissions,
    storage::{chat::ChatStore, decision::DecisionClaim},
    token_usage,
};
use kagent_core::agent::{
    decision::{missing_metrics, Proposal},
    mixed::{has_evidence, source_urls},
    research_loop::DecisionError,
};
use serde_json::{json, Value};
use std::future::Future;
use tokio::task::JoinSet;

pub(super) trait DecisionProvider: Sync {
    fn propose(
        &self,
        goal: &str,
        context: Value,
        selected: &ModelSelection,
    ) -> impl Future<Output = Result<Proposal, DecisionError>> + Send;
}

struct DesktopProvider<'a> {
    store: &'a ChatStore,
}

impl DecisionProvider for DesktopProvider<'_> {
    async fn propose(
        &self,
        goal: &str,
        context: Value,
        selected: &ModelSelection,
    ) -> Result<Proposal, DecisionError> {
        let routes = crate::network::load(self.store)
            .await
            .map_err(|message| DecisionError {
                attempted: false,
                message,
            })?;
        crate::network::scoped(routes, models::decision::propose(goal, context, selected)).await
    }
}

fn evidence_context(claim: &DecisionClaim) -> Value {
    // Hosts, directories, raw receipts, provider secrets and terminal output stay in the workbench.
    let missing = missing_metrics(&claim.steps, &claim.state.required_metrics);
    let comparisons = kagent_core::agent::comparison::compare(
        &claim.steps,
        &claim.state.required_metrics,
        &claim.captures,
    )
    .into_iter()
    .map(|c| {
        let mut verdict = json!({"metric": c.metric, "status": c.status, "split_verification": c.split_verification});
        if let Some(observed) = c.observation_verification {
            verdict["observation_verification"] = json!(observed);
        }
        if let Some(predictions) = c.prediction_verification {
            verdict["prediction_verification"] = json!(predictions);
        }
        verdict
    })
    .collect::<Vec<_>>();
    let steps = claim
        .steps
        .iter()
        .map(|step| {
            let missing_fields: Vec<_> = missing
                .iter()
                .filter(|(ordinal, _)| *ordinal == step.ordinal)
                .map(|(_, field)| field.as_str())
                .collect();
            let artifact = has_evidence(step);
            let verified_fields: Vec<_> = claim
                .state
                .required_metrics
                .iter()
                .filter(|field| {
                    step.kind == "metrics" && artifact && !missing_fields.contains(&field.as_str())
                })
                .collect();
            json!({
                "ordinal":step.ordinal,
                "kind":step.kind,
                "state":step.state,
                "dependencies":step.dependencies,
                "exit_code":step.exit_code,
                "artifact_verified":artifact && missing_fields.is_empty(),
                "verified_fields":verified_fields,
                "missing_fields":missing_fields,
            })
        })
        .collect::<Vec<_>>();
    let mut context = json!({
        "topic":claim.topic,
        "steps":steps,
        "required_metrics":claim.state.required_metrics,
        "comparisons":comparisons,
        "citation_count":source_urls(&claim.steps).len(),
        "approved":claim.state.approved,
        "answers":claim.state.answers,
        "requirements":claim.requirements,
        "round":claim.state.rounds,
        "limit":claim.state.limit,
        "feedback":claim.state.detail,
    });
    if let Some(change) = &claim.experiment_change {
        // Only send the declared conditions. Directory bindings stay on the desktop.
        context["declared_experiment_change"] = json!({
            "variable":change.variable,
            "baseline_value":change.baseline_value,
            "variant_value":change.variant_value,
            "reason":change.reason,
        });
    }
    context
}

pub(super) async fn evaluate(
    store: &ChatStore,
    claim: DecisionClaim,
    provider: &impl DecisionProvider,
) -> Result<bool, String> {
    let project = (!claim.project.is_empty()).then_some(claim.project.as_str());
    let call = provider.propose(&claim.goal, evidence_context(&claim), &claim.selection);
    let call = project_permissions::scope(store, project, call);
    let result = token_usage::scope(
        store,
        project,
        claim.session,
        token_usage::Origin::Desktop,
        call,
    )
    .await;
    store.decision_apply(&claim, result).await
}

pub(crate) async fn run_worker(store: ChatStore) {
    let mut running = JoinSet::new();
    let mut changed = store.work_changed.subscribe();
    loop {
        changed.borrow_and_update();
        while running.len() < 4 {
            match store.decision_claim().await {
                Ok(Some(claim)) => {
                    let store = store.clone();
                    running.spawn(async move {
                        evaluate(&store, claim, &DesktopProvider { store: &store }).await
                    });
                }
                Ok(None) => break,
                Err(err) => {
                    eprintln!("读取科研决策失败：{err}");
                    break;
                }
            }
        }
        tokio::select! {
            Some(result) = running.join_next(), if !running.is_empty() => match result {
                Ok(Ok(_)) => (),
                Ok(Err(err)) => eprintln!("保存科研决策失败：{err}"),
                Err(err) => eprintln!("科研决策已中断：{err}"),
            },
            _ = Queue::Decision.wait(&store, &mut changed) => (),
        }
    }
}

#[cfg(test)]
mod tests;
