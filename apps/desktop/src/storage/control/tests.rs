use super::*;
use crate::models::catalog::ModelProvider;
use crate::storage::{jobs::Binding, mixed::ResearchPlanRegistration};
use kagent_core::agent::decision::Proposal;

const ID: &str = "phase-four";
fn binding(host: &str) -> Binding {
    Binding {
        host: host.into(),
        helper: "tmux.py".into(),
        reason: "已预检".into(),
        fingerprint: format!("{host}/lab"),
    }
}
async fn reserve(store: &ChatStore, model: Option<ModelSelection>) {
    let (version, mut chat) = store.load().await.unwrap();
    let turn = chat.record_research_plan(ID, "科研计划", "已登记".into());
    store
        .reserve_mixed_with_decision(
            version,
            chat,
            turn,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: "public query".into(),
                goal: "研究目标".into(),
                project: "project".into(),
                targets: vec![
                    ("node-a".into(), "/lab".into(), "tmux.py".into()),
                    ("node-b".into(), "/lab".into(), "tmux.py".into()),
                ],
                config: model.map(|m| (m, 8)),
                required_metrics: vec![],
            },
        )
        .await
        .unwrap();
}
fn model() -> ModelSelection {
    ModelSelection {
        provider: ModelProvider::Custom,
        model: Some("planner".into()),
        base_url: Some("http://localhost:9012/v1".into()),
    }
}

#[tokio::test]
async fn experiment_metadata_survives_natural_completion_during_cancel_and_stays_bound() {
    use kagent_core::agent::comparison::CapturedExperiment;
    use kagent_core::agent::execution::{CancelReceipt, MetricArtifactReceipt};
    let expected = "metrics.csv · 1 行数据\nscore: n=1, mean=0.8, min=0.8, max=0.8\naccuracy: n=1, mean=1, min=1, max=1";
    let capture = |host: &str| {
        MetricArtifactReceipt {
        workdir: "/lab".into(),
        binding: binding(host).fingerprint,
        summary: expected.into(),
        capture: CapturedExperiment {
            metrics_sha256: "a".repeat(64),
            manifest_sha256: (host == "node-a").then(|| "b".repeat(64)),
            manifest: (host == "node-a").then(|| serde_json::from_value(serde_json::json!({
                "schema_version": 4, "metrics_sha256": "A".repeat(64),
                "dataset":"study", "dataset_version":"v1", "split":"test",
                "split_file_sha256":"C".repeat(64),
                "predictions_sha256":"E".repeat(64),
                "metrics":{
                    "score":{"definition":"score", "unit":"fraction", "aggregation":"mean"},
                    "accuracy":{"definition":"correct label", "unit":"fraction", "aggregation":"mean"}
                }
            })).unwrap()),
            issue: (host == "node-b").then(|| "manifest_missing".into()),
            split_evidence: Some(kagent_core::agent::comparison::SplitEvidence {
                file_sha256: Some("c".repeat(64)), membership_sha256: Some("d".repeat(64)),
                sample_count: Some(1), issue: None,
            }),
            observed_samples: Some(std::collections::BTreeMap::from([(
                "accuracy".into(),
                kagent_core::agent::comparison::ObservedSamples {
                    membership_sha256: "d".repeat(64),
                    sample_count: 1,
                },
            )])),
            prediction_evidence: Some(kagent_core::agent::comparison::PredictionEvidence {
                file_sha256: Some("e".repeat(64)), checked_count: Some(1),
                mismatch_count: Some(0), issue: None,
            }),
        },
    }
    };
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, Some(ModelSelection::local())).await;
    for (ordinal, host) in [(2, "node-a"), (3, "node-b")] {
        store
            .mixed_remote_ready(ID.into(), ordinal, binding(host))
            .await
            .unwrap();
    }
    let mut a = String::new();
    for mut job in store.jobs(true).await.unwrap() {
        assert!(store.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        if job.host == "node-a" {
            a = job.operation.clone();
            store
                .record_observation(
                    job,
                    "succeeded".into(),
                    String::new(),
                    Some(expected.replace("0.8", "0.9")),
                    Some(0),
                    Some(capture("node-a")),
                )
                .await
                .unwrap();
        }
    }
    store
        .intervene(
            ID.into(),
            Some(0),
            ControlAction::Cancel,
            "".into(),
            "cancel".into(),
        )
        .await
        .unwrap();
    let job = store.pending_cancellations().await.unwrap().pop().unwrap();
    let b = job.operation.clone();
    store
        .cancel_observation(
            job,
            Ok(CancelReceipt {
                state: "succeeded".into(),
                exit_code: Some(0),
                output: "[stdout] … truncated tail".into(),
                experiment: Some(capture("node-b")),
            }),
        )
        .await
        .unwrap();
    let store = ChatStore::new(temp.path().into());
    for job in store.jobs(false).await.unwrap() {
        assert_eq!(job.output, expected);
    }
    let (_, _, control, _, captures) = store.research_snapshot(ID.into()).await.unwrap().unwrap();
    assert_eq!(control.state, "cancelled");
    assert_eq!(captures[&a].fingerprint, binding("node-a").fingerprint);
    assert_eq!(captures[&a].capture.metrics_sha256, "a".repeat(64));
    assert_eq!(
        captures[&a].capture.split_evidence,
        capture("node-a").capture.split_evidence
    );
    assert!(captures[&b].capture.split_evidence.is_none());
    assert_eq!(
        captures[&a].capture.observed_samples,
        capture("node-a").capture.observed_samples
    );
    assert!(captures[&b].capture.observed_samples.is_none());
    assert_eq!(
        captures[&a].capture.prediction_evidence,
        capture("node-a").capture.prediction_evidence
    );
    assert!(captures[&b].capture.prediction_evidence.is_none());
    assert_eq!(
        captures[&b].capture.issue.as_deref(),
        Some("manifest_missing")
    );
    store
        .run(|conn| {
            conn.execute("UPDATE jobs SET output='other' WHERE host='node-a'", [])
                .map_err(db)?;
            conn.execute(
                "UPDATE mixed_steps SET helper='other' WHERE host='node-b'",
                [],
            )
            .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(store
        .research_snapshot(ID.into())
        .await
        .unwrap()
        .unwrap()
        .4
        .is_empty());
}

#[tokio::test]
async fn pause_fences_queued_starts_local_claims_and_slow_preflights_until_resume() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, None).await;
    assert!(store
        .mixed_remote_ready(ID.into(), 2, binding("node-a"))
        .await
        .unwrap());
    let op = store.jobs(true).await.unwrap().pop().unwrap().operation;
    let paused = store
        .intervene(
            ID.into(),
            Some(0),
            ControlAction::Pause,
            String::new(),
            "pause".into(),
        )
        .await
        .unwrap();
    assert_eq!((paused.state.as_str(), paused.revision), ("paused", 1));
    assert!(store.mixed_pending().await.unwrap().is_empty());
    assert!(store.jobs(true).await.unwrap().is_empty());
    assert!(store
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .is_none());
    assert!(!store
        .mixed_remote_ready(ID.into(), 3, binding("node-b"))
        .await
        .unwrap());
    assert!(!store.claim(op.clone()).await.unwrap());
    let store = ChatStore::new(temp.path().into());
    assert!(store
        .intervene(
            ID.into(),
            Some(0),
            ControlAction::Resume,
            String::new(),
            "resume".into()
        )
        .await
        .is_err());
    let applied = store
        .intervene(
            ID.into(),
            Some(1),
            ControlAction::Resume,
            String::new(),
            "resume".into(),
        )
        .await
        .unwrap();
    assert_eq!(applied.events.len(), 2);
    assert!(store.claim(op).await.unwrap());
    assert!(store
        .mixed_remote_ready(ID.into(), 3, binding("node-b"))
        .await
        .unwrap());
    assert!(store
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .is_some());
    assert_eq!(store.jobs(false).await.unwrap().len(), 2);
}

#[tokio::test]
async fn chat_supplement_is_atomic_and_late_model_responses_cannot_approve_steps() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, Some(model())).await;
    let original = store.decision_claim().await.unwrap().unwrap();
    let q = "补充要求 phase-four 0：指标：accuracy,F1";
    // A stale turn may neither make a change nor retrieve its cached reply.
    for session in [2, 1, 1, 2] {
        let result = store
            .for_turn(Some(session))
            .intervene_chat(
                ID.into(),
                Some(0),
                ControlAction::Supplement,
                "指标：accuracy,F1".into(),
                q.into(),
                "chat-id".into(),
            )
            .await;
        if session == 1 {
            assert!(result.unwrap().answer.contains("控制修订 1"));
        } else {
            assert!(result.is_err());
        }
    }
    assert_eq!(store.load().await.unwrap().1.history().len(), 2);
    assert!(!store
        .decision_apply(&original, Ok(Proposal::Plan { steps: vec![1] }))
        .await
        .unwrap());
    assert!(store.mixed_pending().await.unwrap().is_empty());
    let new = store.decision_claim().await.unwrap().unwrap();
    assert_eq!(new.requirements, ["指标：accuracy,F1"]);
    assert_eq!(new.state.required_metrics, ["accuracy", "F1"]);
    assert_eq!(new.state.rounds, 2);
    store
        .intervene(
            ID.into(),
            Some(1),
            ControlAction::Pause,
            String::new(),
            "pause".into(),
        )
        .await
        .unwrap();
    assert!(!store
        .decision_apply(&new, Ok(Proposal::Plan { steps: vec![1] }))
        .await
        .unwrap());
    assert!(store.decision_claim().await.unwrap().is_none());
    let view = store.research_snapshot(ID.into()).await.unwrap().unwrap().2;
    assert_eq!(view.revision, 2);
    assert!(view.events[0].at_ms > 1_000_000_000_000);
    assert!(store
        .intervene(
            ID.into(),
            None,
            ControlAction::Supplement,
            "指标：F1,,".into(),
            "bad".into()
        )
        .await
        .is_err());
    assert_eq!(
        store
            .research_snapshot(ID.into())
            .await
            .unwrap()
            .unwrap()
            .2
            .events
            .len(),
        2
    );
}

#[tokio::test]
async fn offline_cancellation_survives_restart_and_only_a_bound_remote_receipt_can_finish_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, Some(ModelSelection::local())).await;
    let literature = store
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .unwrap();
    assert!(store
        .mixed_local_result(ID.into(), 1, literature, Ok("来源一".into()))
        .await
        .unwrap());
    for (ordinal, host) in [(2, "node-a"), (3, "node-b")] {
        assert!(store
            .mixed_remote_ready(ID.into(), ordinal, binding(host))
            .await
            .unwrap());
    }
    let a = store.jobs(true).await.unwrap().remove(0);
    let op = a.operation;
    assert!(store.claim(op.clone()).await.unwrap());
    let stale = store
        .jobs(false)
        .await
        .unwrap()
        .into_iter()
        .find(|j| j.operation == op)
        .unwrap();
    let single = || {
        store.intervene(
            ID.into(),
            Some(0),
            ControlAction::Cancel,
            String::new(),
            "cancel-same".into(),
        )
    };
    let (first, retry) = tokio::join!(single(), single());
    assert_eq!(first.unwrap().state, "cancelling");
    assert_eq!(retry.unwrap().revision, 1);
    assert!(store.jobs(true).await.unwrap().is_empty());
    let mut work = store.pending_cancellations().await.unwrap();
    assert_eq!(work.len(), 1);
    store
        .cancel_observation(work.pop().unwrap(), Err("节点离线".into()))
        .await
        .unwrap();
    assert!(store.pending_cancellations().await.unwrap().is_empty());
    store
        .observed(stale, "succeeded".into(), "迟到回复".into(), None, Some(0))
        .await
        .unwrap();
    let store = ChatStore::new(temp.path().into());
    let (plan, _, control, _, _) = store.research_snapshot(ID.into()).await.unwrap().unwrap();
    assert_eq!(control.state, "cancelling");
    assert_eq!(plan.steps[0].evidence, "来源一");
    assert!(plan
        .steps
        .iter()
        .any(|s| s.operation.as_deref() == Some(&op) && s.reason.contains("节点离线")));
    store
        .run(|c| {
            c.execute("UPDATE jobs SET next_poll=0", []).map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    let work = store.pending_cancellations().await.unwrap().pop().unwrap();
    store
        .cancel_observation(
            work,
            Ok(kagent_core::agent::execution::CancelReceipt {
                state: "cancelled".into(),
                exit_code: Some(143),
                output: "partial output".into(),
                experiment: None,
            }),
        )
        .await
        .unwrap();
    let (plan, _, view, logs, _) = store.research_snapshot(ID.into()).await.unwrap().unwrap();
    assert_eq!((view.state.as_str(), view.revision), ("cancelled", 2));
    assert_eq!(view.events[1].action, "cancel_confirmed");
    assert!(plan
        .steps
        .iter()
        .any(|s| s.exit_code == Some(143) && s.evidence == "partial output"));
    assert_eq!(logs[&op].status, "pending");
    assert_eq!(
        store.job_evidence(op.clone()).await.unwrap().status,
        "pending"
    );
    assert!(store
        .intervene(
            ID.into(),
            None,
            ControlAction::Resume,
            String::new(),
            "resume".into()
        )
        .await
        .is_err());
    assert!(store.pending_cancellations().await.unwrap().is_empty());
}

#[tokio::test]
async fn accepted_local_run_is_sealed_and_stale_logs_cannot_enter_another_steps_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, Some(ModelSelection::local())).await;
    let token = store
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .unwrap();
    store.mixed_local_result(ID.into(),1,token,Ok("Crossref 书目检索 · 1 条结果\n\n1. Graph study\nDOI：https://doi.org/10.1234/graph".into())).await.unwrap();
    for (ordinal, host) in [(2, "node-a"), (3, "node-b")] {
        store
            .mixed_remote_ready(ID.into(), ordinal, binding(host))
            .await
            .unwrap();
    }
    for job in store.jobs(true).await.unwrap() {
        assert!(store.claim(job.operation.clone()).await.unwrap());
        let mut claimed = job;
        claimed.version += 1;
        store
            .observed(
                claimed,
                "succeeded".into(),
                String::new(),
                Some("metrics.csv · 2 行数据\naccuracy: n=2, mean=0.6, min=0.4, max=0.8".into()),
                Some(0),
            )
            .await
            .unwrap();
    }
    let snapshot = store.research_snapshot(ID.into()).await.unwrap().unwrap();
    assert!(snapshot.2.sealed);
    for action in [
        ControlAction::Supplement,
        ControlAction::Pause,
        ControlAction::Cancel,
    ] {
        assert!(store
            .intervene(ID.into(), None, action, "".into(), "invalid".into())
            .await
            .is_err());
    }
    assert!(store
        .decision_select_model(ID.into(), 1, model())
        .await
        .is_err());
    let op = snapshot.0.steps[1].operation.clone().unwrap();
    store
        .run(|conn| {
            conn.execute("UPDATE mixed_steps SET helper='wrong' WHERE ordinal=2", [])
                .map_err(db)?;
            Ok(())
        })
        .await
        .unwrap();
    let (plan, _, control, logs, _) = store.research_snapshot(ID.into()).await.unwrap().unwrap();
    assert!(!control.sealed);
    assert_eq!(plan.steps[1].state, "unknown");
    assert!(!logs.contains_key(&op));
}

#[tokio::test]
async fn pre_stage_four_database_upgrades_with_original_operations_and_no_fabricated_interventions()
{
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    reserve(&store, Some(ModelSelection::local())).await;
    store
        .mixed_remote_ready(ID.into(), 2, binding("node-a"))
        .await
        .unwrap();
    let expected = store.jobs(false).await.unwrap().pop().unwrap().operation;
    Connection::open(temp.path().join("conversation.sqlite3")).unwrap().execute_batch(
       "DROP VIEW bound_research_jobs;DROP VIEW inactive_control_jobs;DROP TABLE research_control_events;DROP TABLE research_controls;"
    ).unwrap();
    let second = ChatStore::new(temp.path().into());
    let (a, b) = tokio::join!(
        store.research_snapshot(ID.into()),
        second.research_snapshot(ID.into())
    );
    for snapshot in [a, b] {
        let (plan, _, control, _, artifacts) = snapshot.unwrap().unwrap();
        assert!(artifacts.is_empty());
        assert_eq!(
            (
                control.state.as_str(),
                control.revision,
                control.events.len()
            ),
            ("active", 0, 0)
        );
        assert_eq!(plan.steps[1].operation.as_deref(), Some(expected.as_str()));
    }
}
