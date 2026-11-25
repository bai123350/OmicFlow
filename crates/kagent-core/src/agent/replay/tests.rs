use super::*;
use crate::agent::execution::{next_action, NextAction};

fn event(seq: i64, host: &str, step: usize, state: &str, version: i64) -> WorkflowEvent {
    WorkflowEvent {
        seq,
        task_id: "study".into(),
        operation: format!("op-{host}-{step}"),
        step_index: step,
        host: host.into(),
        workdir: "/experiments".into(),
        state: state.into(),
        version,
        exit_code: match state {
            "succeeded" => Some(0),
            "failed" => Some(17),
            _ => None,
        },
        origin: if version == 0 {
            "created"
        } else {
            "transition"
        }
        .into(),
        timestamp: Some(1000 * seq),
    }
}

fn two_node_events() -> Vec<WorkflowEvent> {
    vec![
        event(1, "a", 1, "queued", 0),
        event(2, "b", 1, "queued", 0),
        event(3, "a", 2, "waiting", 0),
        event(4, "b", 2, "waiting", 0),
        event(5, "a", 1, "starting", 1),
        event(6, "b", 1, "starting", 1),
        event(7, "a", 1, "succeeded", 2),
        event(8, "b", 1, "unknown", 2),
        // Intervening global sequence numbers can belong to other tasks.
        // Polling unchanged states can advance the CAS version in between.
        event(13, "b", 1, "succeeded", 9),
        event(14, "a", 2, "queued", 1),
        event(15, "b", 2, "queued", 1),
        event(16, "a", 2, "starting", 2),
        event(17, "b", 2, "starting", 2),
        event(18, "b", 2, "succeeded", 3),
        event(19, "a", 2, "succeeded", 3),
    ]
}

#[test]
fn replay_after_each_boundary_reuses_operation_ids_and_never_reissues_uncertain_work() {
    let all = two_node_events();
    let replay = |events: &[WorkflowEvent]| replay_workflow("study", 2, &["a", "b"], events);
    // The first four creates commit together. Check every possible later checkpoint.
    for end in 4..=all.len() {
        let saved = &all[..end];
        let restored = replay(saved);
        assert!(restored.issue.is_none(), "{end}: {:?}", restored.issue);
        assert_eq!(restored.operations.len(), 4);
        // Re-delivery of overlapping pages, including older deliveries out of order.
        let mut repeated = saved.to_vec();
        repeated.extend(saved.iter().rev().cloned());
        assert_eq!(restored, replay(&repeated));
    }
    let interrupted = replay(&all[..8]);
    assert_eq!(interrupted.assessment.phase, WorkflowPhase::Unknown);
    assert_eq!(interrupted.assessment.succeeded, 1);
    assert_eq!(
        next_action(&interrupted.operations[0].state),
        NextAction::Idle
    );
    assert_eq!(
        next_action(&interrupted.operations[1].state),
        NextAction::Observe
    );
    let complete = replay(&all);
    assert_eq!(complete.assessment.phase, WorkflowPhase::Succeeded);
    assert_eq!(complete.assessment.succeeded, 4);
    let ids: Vec<_> = complete
        .operations
        .iter()
        .map(|e| e.operation.as_str())
        .collect();
    assert_eq!(ids, ["op-a-1", "op-b-1", "op-a-2", "op-b-2"]);
}

#[test]
fn competing_updates_identity_conflicts_and_impossible_barriers_stay_unverified() {
    let all = two_node_events();
    let check = |events: &[WorkflowEvent]| {
        let result = replay_workflow("study", 2, &["a", "b"], events);
        assert!(result.issue.is_some());
        assert_eq!(result.assessment.phase, WorkflowPhase::Unknown);
    };
    check(&all[1..]); // missing creation for host a
    check(&all[..3]); // missing final intent
    for alternative in [
        event(8, "b", 1, "failed", 2), // same event sequence, different outcome
        event(9, "b", 1, "failed", 2), // CAS version reused by a competing driver
        event(9, "a", 1, "running", 3), // a terminal observation cannot be revised
        event(9, "a", 2, "queued", 1), // attempted release before b succeeded
        event(9, "b", 2, "blocked", 1), // no upstream failure
        WorkflowEvent {
            workdir: "/other".into(),
            ..event(9, "b", 1, "running", 3)
        },
        WorkflowEvent {
            operation: "op-a-1".into(),
            ..event(9, "b", 1, "running", 3)
        },
        WorkflowEvent {
            task_id: "other".into(),
            ..event(9, "b", 1, "running", 3)
        },
        WorkflowEvent {
            exit_code: Some(0),
            ..event(9, "b", 1, "failed", 3)
        },
    ] {
        let mut events = all[..8].to_vec();
        events.push(alternative);
        events.extend_from_slice(&all[8..]); // later successful rows cannot conceal the gap
        check(&events);
    }
}

#[test]
fn legacy_snapshot_can_start_without_an_invented_timestamp_or_dispatch() {
    let mut old = event(4, "a", 1, "unknown", 7);
    old.origin = "legacy_snapshot".into();
    old.timestamp = None;
    let read = |events: &[WorkflowEvent]| replay_workflow("study", 1, &["a"], events);
    let restored = read(std::slice::from_ref(&old));
    assert!(restored.issue.is_none());
    assert_eq!(restored.operations, [old.clone()]);
    assert_eq!(
        next_action(&restored.operations[0].state),
        NextAction::Observe
    );
    let done = read(&[old, event(20, "a", 1, "succeeded", 9)]);
    assert!(done.issue.is_none());
    assert_eq!(done.assessment.phase, WorkflowPhase::Succeeded);
}

#[test]
fn failed_predecessor_can_block_the_rest_of_the_plan() {
    let events = [
        event(1, "a", 1, "queued", 0),
        event(2, "a", 2, "waiting", 0),
        event(3, "a", 1, "starting", 1),
        event(4, "a", 1, "failed", 2),
        event(5, "a", 2, "blocked", 1),
    ];
    let done = replay_workflow("study", 2, &["a"], &events);
    assert!(done.issue.is_none());
    assert_eq!(done.assessment.phase, WorkflowPhase::Failed);
}
