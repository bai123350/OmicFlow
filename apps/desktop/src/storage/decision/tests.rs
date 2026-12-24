use super::*;
use crate::storage::{jobs::Binding, mixed::ResearchPlanRegistration};
use kagent_core::agent::decision::Slot;

const ID: &str = "stage-three";
fn model(name: &str) -> ModelSelection {
    ModelSelection {
        provider: ModelProvider::Custom,
        model: Some(name.into()),
        base_url: Some("http://localhost:8080/v1".into()),
    }
}
async fn reserve(store: &ChatStore, config: Option<(ModelSelection, u32)>) {
    let (revision, mut conversation) = store.load().await.unwrap();
    let turn = conversation.record_research_plan(ID, "研究需求", "已记录".into());
    let required = if config.is_some() {
        vec!["accuracy".into()]
    } else {
        vec![]
    };
    store
        .reserve_mixed_with_decision(
            revision,
            conversation,
            turn,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: "public topic".into(),
                goal: "research goal".into(),
                project: "project A".into(),
                targets: vec![("node-a".into(), "/exp".into(), "remote/tool.py".into())],
                config,
                required_metrics: required,
            },
        )
        .await
        .unwrap();
}
fn binding() -> Binding {
    Binding {
        host: "node-a".into(),
        helper: "remote/tool.py".into(),
        reason: "预检已通过".into(),
        fingerprint: "remote-inode".into(),
    }
}

#[tokio::test]
async fn only_committed_proposals_release_work_and_model_switch_revokes_the_old_lease() {
    let dir = tempfile::tempdir().unwrap();
    let a = ChatStore::new(dir.path().into());
    let b = ChatStore::new(dir.path().into());
    reserve(&a, Some((model("first"), 4))).await;
    assert!(a.mixed_pending().await.unwrap().is_empty());
    assert!(a.mixed_claim_local(ID.into(), 1).await.unwrap().is_none());
    assert!(!a.mixed_remote_ready(ID.into(), 2, binding()).await.unwrap());
    let (one, two) = tokio::join!(a.decision_claim(), b.decision_claim());
    let claims: Vec<_> = [one.unwrap(), two.unwrap()].into_iter().flatten().collect();
    assert_eq!(claims.len(), 1);
    let claim = &claims[0];
    assert_eq!(
        (claim.goal.as_str(), claim.topic.as_str()),
        ("research goal", "public topic")
    );
    let view = b
        .decision_select_model(ID.into(), claim.revision, model("second"))
        .await
        .unwrap();
    assert_eq!((view.checkpoint.rounds, view.checkpoint.limit), (1, 4));
    assert_eq!(view.checkpoint.required_metrics, vec!["accuracy"]);
    assert!(!a
        .decision_apply(claim, Ok(Proposal::Plan { steps: vec![1, 2] }))
        .await
        .unwrap());
    assert!(b.mixed_pending().await.unwrap().is_empty());
    let claim = b.decision_claim().await.unwrap().unwrap();
    assert!(b
        .decision_apply(&claim, Ok(Proposal::Plan { steps: vec![1] }))
        .await
        .unwrap());
    let queued = a.mixed_pending().await.unwrap();
    assert_eq!(
        queued.iter().map(|s| s.ordinal).collect::<Vec<_>>(),
        vec![1]
    );
    assert!(!b.mixed_remote_ready(ID.into(), 2, binding()).await.unwrap());
    let tok = a.mixed_claim_local(ID.into(), 1).await.unwrap().unwrap();
    assert!(a.decision_claim().await.unwrap().is_none());
    assert!(a
        .mixed_local_result(ID.into(), 1, tok, Ok("fixed citation".into()))
        .await
        .unwrap());
    let again = ChatStore::new(dir.path().into());
    let claim = again.decision_claim().await.unwrap().unwrap();
    assert_eq!(claim.state.rounds, 3);
    assert_eq!(claim.steps[0].evidence, "fixed citation");
    assert!(again
        .decision_apply(&claim, Ok(Proposal::Finish {}))
        .await
        .unwrap());
    let claim = again.decision_claim().await.unwrap().unwrap();
    assert!(again
        .decision_apply(&claim, Ok(Proposal::Finish {}))
        .await
        .unwrap());
    let ended = again.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(ended.checkpoint.status, DecisionStatus::NoProgress);
    assert_eq!(ended.checkpoint.rounds, 4);
}

#[tokio::test]
async fn alternating_stalled_proposals_stop_after_reopening_the_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    reserve(&store, Some((model("scripted"), 10))).await;
    for (index, proposal) in [
        Proposal::Finish {},
        Proposal::Plan { steps: vec![3] },
        Proposal::Finish {},
        Proposal::Plan { steps: vec![3] },
    ]
    .into_iter()
    .enumerate()
    {
        let reopened = ChatStore::new(dir.path().into());
        let claim = reopened.decision_claim().await.unwrap().unwrap();
        assert_eq!(claim.state.rounds, index as u32 + 1);
        assert!(reopened.decision_apply(&claim, Ok(proposal)).await.unwrap());
        assert!(reopened.mixed_pending().await.unwrap().is_empty());
    }
    let view = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(view.checkpoint.status, DecisionStatus::NoProgress);
    assert_eq!(view.checkpoint.rounds, 4);
    assert!(store.decision_claim().await.unwrap().is_none());
}

#[tokio::test]
async fn local_model_runs_without_charging_and_switching_waits_for_the_already_authorized_branches()
{
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    reserve(&store, Some((ModelSelection::local(), 5))).await;
    assert!(store.decision_claim().await.unwrap().is_none());
    assert_eq!(store.mixed_pending().await.unwrap().len(), 2);
    let view = store
        .decision_select_model(ID.into(), 1, model("external"))
        .await
        .unwrap();
    assert_eq!(view.checkpoint.status, DecisionStatus::WaitingEvidence);
    assert_eq!(view.checkpoint.rounds, 0);
    assert_eq!(view.checkpoint.limit, 5);
    assert_eq!(view.checkpoint.required_metrics, vec!["accuracy"]);
    assert!(store.decision_claim().await.unwrap().is_none());
}

#[tokio::test]
async fn an_unsent_call_releases_only_its_live_round_when_evidence_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    reserve(&store, Some((model("first"), 1))).await;
    let first = store.decision_claim().await.unwrap().unwrap();
    store
        .run(|conn| {
            conn.execute(
                "UPDATE mixed_steps SET state='failed' WHERE kind='literature'",
                [],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    let denied = || {
        Err(DecisionError {
            attempted: false,
            message: "blocked by project permissions".into(),
        })
    };
    assert!(!store.decision_apply(&first, denied()).await.unwrap());
    let second = store.decision_claim().await.unwrap().unwrap();
    assert_eq!(second.state.rounds, 1);
    assert!(!store.decision_apply(&first, denied()).await.unwrap());
    let current = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert!(current.in_flight);
    assert_eq!(current.checkpoint.rounds, 1);
}

#[tokio::test]
async fn stale_evidence_consumes_only_the_claimed_turn_and_expired_calls_require_an_explicit_retry()
{
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    reserve(&store, Some((model("first"), 6))).await;
    let first = store.decision_claim().await.unwrap().unwrap();
    // An actual changed observation invalidates a pending model answer.
    store.run(|conn|{conn.execute("UPDATE mixed_steps SET state='failed',reason='evidence lost' WHERE kind='literature'",[]).map_err(db)?;Ok(())}).await.unwrap();
    assert!(!store
        .decision_apply(&first, Ok(Proposal::Plan { steps: vec![2] }))
        .await
        .unwrap());
    assert!(store.mixed_pending().await.unwrap().is_empty());
    let second = store.decision_claim().await.unwrap().unwrap();
    // An ordinary polling diagnostic is not a new research question.
    store
        .mixed_remote_wait(ID.into(), 2, "still offline".into())
        .await
        .unwrap();
    assert!(store
        .decision_apply(
            &second,
            Ok(Proposal::Clarify {
                slot: Slot::Unit,
                question: "用什么单位？".into()
            })
        )
        .await
        .unwrap());
    let view = store.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(view.checkpoint.status, DecisionStatus::NeedsClarification);
    let request = "clarification-request";
    // Check the session both before the first answer and on replay.
    for session in [2, 1, 1, 2] {
        let result = store
            .for_turn(Some(session))
            .decision_answer_chat(
                ID.into(),
                view.revision,
                "百分数".into(),
                "回答研究澄清 百分数".into(),
                request.into(),
            )
            .await;
        assert_eq!(result.is_ok(), session == 1);
    }
    assert_eq!(store.load().await.unwrap().1.history().len(), 2);
    assert!(store
        .decision_answer(ID.into(), view.revision, "other".into())
        .await
        .is_err());
    let third = store.decision_claim().await.unwrap().unwrap();
    assert_eq!(third.state.answers[&Slot::Unit], "百分数");
    store
        .run(|conn| {
            conn.execute("UPDATE research_decisions SET expires=0", [])
                .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    let reopened = ChatStore::new(dir.path().into());
    assert!(!reopened
        .decision_apply(&third, Ok(Proposal::Finish {}))
        .await
        .unwrap());
    assert!(reopened.decision_claim().await.unwrap().is_none());
    let failed = reopened.decision_view(ID.into()).await.unwrap().unwrap();
    assert_eq!(failed.checkpoint.status, DecisionStatus::ModelError);
    assert_eq!(failed.checkpoint.rounds, 3);
    reopened
        .decision_select_model(ID.into(), failed.revision, failed.model)
        .await
        .unwrap();
    let retried = reopened.decision_claim().await.unwrap().unwrap();
    assert_eq!((retried.state.rounds, retried.state.limit), (4, 6));
}

#[tokio::test]
async fn explicit_adoption_of_legacy_work_preserves_its_original_operation_and_goal() {
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    reserve(&store, None).await;
    assert!(store.decision_claim().await.unwrap().is_none());
    let original = store
        .mixed_remote_ready(ID.into(), 2, binding())
        .await
        .unwrap();
    assert!(original);
    let operation = store.jobs_for_request(ID.into()).await.unwrap()[0]
        .operation
        .clone();
    // Recreate the exact pre-0.3 schema surrounding the persisted 0.2 job.
    {
        let conn = Connection::open(dir.path().join("conversation.sqlite3")).unwrap();
        conn.execute_batch(
            "DROP TRIGGER decision_step_change;
             DROP TRIGGER decision_job_change;
             DROP TRIGGER decision_event_removed;
             DROP VIEW eligible_mixed_steps;
             DROP TABLE research_decisions;
             ALTER TABLE mixed_plans DROP COLUMN goal;",
        )
        .unwrap();
    }
    let next = ChatStore::new(dir.path().into());
    let (a, b) = tokio::join!(
        store.mixed_plan_with_decision(ID.into()),
        next.mixed_plan_with_decision(ID.into())
    );
    let (before, decision) = a.unwrap().unwrap();
    assert!(decision.is_none());
    assert_eq!(before.steps[1].operation.as_ref(), Some(&operation));
    assert_eq!(before.steps, b.unwrap().unwrap().0.steps);
    assert_eq!(before.goal, before.topic);
    store
        .set_project_agent_settings(
            before.project.clone(),
            Some(kagent_core::agent::research_loop::AgentSettings {
                max_iterations: 7,
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    let view = store
        .decision_select_model(ID.into(), 0, model("first"))
        .await
        .unwrap();
    assert_eq!(view.checkpoint.limit, 7);
    let (after, saved) = store
        .mixed_plan_with_decision(ID.into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.unwrap().revision, view.revision);
    assert_eq!(before.steps, after.steps);
    assert!(store.decision_claim().await.unwrap().is_none());
    assert!(!store
        .mixed_remote_ready(ID.into(), 2, binding())
        .await
        .unwrap());
}
