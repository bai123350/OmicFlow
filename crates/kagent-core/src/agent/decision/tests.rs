use super::*;

fn steps(state: &str) -> Vec<MixedStep> {
    ["literature", "metrics", "join"]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| MixedStep {
            bibliography: None,
            ordinal: i + 1,
            kind: kind.into(),
            state: state.into(),
            host: if i == 1 { "node-a" } else { "" }.into(),
            helper: String::new(),
            workdir: "/lab".into(),
            reason: String::new(),
            evidence: String::new(),
            operation: None,
            dependencies: if i == 2 { vec![1, 2] } else { vec![] },
            exit_code: None,
        })
        .collect()
}

fn apply(cp: &mut Checkpoint, proposal: Proposal, steps: &[MixedStep]) {
    cp.apply(proposal, steps, &evidence_key(steps, &BTreeMap::new()));
}

#[test]
fn a_batch_can_wait_without_spending_rounds_and_all_artifacts_gate_completion() {
    let mut cp = Checkpoint::new(3).unwrap();
    let mut rows = steps("waiting");
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Plan { steps: vec![1] }, &rows);
    assert_eq!(cp.approved, [1]);
    for state in ["waiting", "running", "running"] {
        rows[0].state = state.into();
        cp.reconcile(&rows);
        assert!(!cp.needs_decision(&rows));
        assert_eq!(cp.rounds, 1);
    }
    rows[0].state = "succeeded".into();
    rows[0].evidence = "1. Paper\nDOI：https://doi.org/10.1234/paper".into();
    cp.reconcile(&rows);
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Plan { steps: vec![2] }, &rows);
    rows[1].state = "succeeded".into();
    rows[1].operation = Some("op-2".into());
    rows[1].evidence = "metrics.csv · 2 行数据\nx: n=2, mean=2, min=1, max=3".into();
    rows[1].exit_code = Some(0);
    rows[2].state = "succeeded".into();
    cp.reconcile(&rows);
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Finish {}, &rows);
    assert_eq!(cp.status, DecisionStatus::Completed);
    rows[1].evidence.clear();
    cp.reconcile(&rows);
    assert_ne!(cp.status, DecisionStatus::Completed);
}

#[test]
fn same_proposal_without_evidence_cannot_loop_or_complete() {
    let mut cp = Checkpoint::new(10).unwrap();
    let rows = steps("succeeded"); // terminal receipt without evidence
    for _ in 0..2 {
        cp.begin_round().unwrap();
        apply(&mut cp, Proposal::Finish {}, &rows);
    }
    assert_eq!(cp.status, DecisionStatus::NoProgress);
    assert!(!cp.needs_decision(&rows));
    assert_eq!(cp.rounds, 2);
}

#[test]
fn a_legacy_checkpoint_retains_its_last_stalled_proposal() {
    let rows = steps("waiting");
    let mut cp = Checkpoint::new(10).unwrap();
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Finish {}, &rows);
    let mut json = serde_json::to_value(&cp).unwrap();
    json.as_object_mut().unwrap().remove("stalled_proposals");
    let mut reopened: Checkpoint = serde_json::from_value(json).unwrap();
    reopened.begin_round().unwrap();
    apply(&mut reopened, Proposal::Finish {}, &rows);
    assert_eq!(reopened.status, DecisionStatus::NoProgress);
    assert_eq!(reopened.rounds, 2);
}

#[test]
fn new_evidence_and_user_requirements_start_a_fresh_cycle_window() {
    let mut rows = steps("waiting");
    let mut cp = Checkpoint::new(10).unwrap();
    for proposal in [Proposal::Finish {}, Proposal::Plan { steps: vec![3] }] {
        cp.begin_round().unwrap();
        apply(&mut cp, proposal, &rows);
    }
    rows[0].state = "succeeded".into();
    rows[0].evidence = "1. Paper\nDOI：https://doi.org/10.1234/paper".into();
    for proposal in [Proposal::Finish {}, Proposal::Plan { steps: vec![3] }] {
        cp.begin_round().unwrap();
        apply(&mut cp, proposal, &rows);
    }
    assert_eq!(cp.status, DecisionStatus::Ready);
    cp.supplement();
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Plan { steps: vec![3] }, &rows);
    assert_eq!(cp.status, DecisionStatus::Ready);
    assert_eq!(cp.rounds, 5);
}

#[test]
fn a_clarification_is_bound_to_one_slot_and_survives_a_model_change() {
    let rows = steps("waiting");
    let mut cp = Checkpoint::new(9).unwrap();
    let clarification = |question: &str| Proposal::Clarify {
        slot: Slot::Unit,
        question: question.into(),
    };
    cp.begin_round().unwrap();
    apply(&mut cp, clarification("准确率是百分数吗？"), &rows);
    cp.retry_model();
    assert_eq!(cp.status, DecisionStatus::NeedsClarification);
    assert!(cp.answer("   ").is_err());
    assert!(!cp.needs_decision(&rows));
    assert_eq!(cp.rounds, 1);
    cp.answer("是百分数。").unwrap();
    assert_eq!(cp.answers.get(&Slot::Unit).unwrap(), "是百分数。");
    assert!(cp.answer("重复提交").is_err());
    for question in ["单位是什么？", "请确认单位。"] {
        cp.begin_round().unwrap();
        apply(&mut cp, clarification(question), &rows);
    }
    assert_eq!(cp.status, DecisionStatus::NoProgress);
    assert!(cp.question.is_none());
}

#[test]
fn only_bound_steps_can_be_approved_and_equivalent_requests_are_canonical() {
    let rows = steps("waiting");
    let mut cp = Checkpoint::new(6).unwrap();
    for request in [vec![3, 99], vec![99, 3, 3]] {
        cp.begin_round().unwrap();
        apply(&mut cp, Proposal::Plan { steps: request }, &rows);
    }
    assert!(cp.approved.is_empty());
    assert_eq!(cp.status, DecisionStatus::NoProgress);
    for json in [
        r#"{"action":"plan","steps":[2],"command":"any"}"#,
        r#"{"action":"clarify","slot":"password","question":"?"}"#,
        r#"{"action":"finish","artifact":"present"}"#,
        r#"{"action":"run","host":"new"}"#,
    ] {
        assert!(serde_json::from_str::<Proposal>(json).is_err(), "{json}");
    }
}

#[test]
fn budget_is_durable_and_permits_the_final_authorized_batch_to_finish() {
    let mut rows = steps("waiting");
    assert!(Checkpoint::new(0).is_err());
    let mut cp = Checkpoint::new(1).unwrap();
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Plan { steps: vec![1, 2] }, &rows);
    assert_eq!(cp.status, DecisionStatus::WaitingEvidence);
    assert_eq!(cp.approved, [1, 2]);
    let saved = serde_json::to_string(&cp).unwrap();
    let mut reopened: Checkpoint = serde_json::from_str(&saved).unwrap();
    reopened.retry_model();
    assert!(!reopened.needs_decision(&rows));
    for s in &mut rows {
        s.state = "succeeded".into();
    }
    reopened.reconcile(&rows);
    assert_eq!(reopened.status, DecisionStatus::BudgetExhausted);
    assert!(reopened.begin_round().is_err());
    assert_eq!(reopened.approved, [1, 2]);
    assert_eq!(reopened.rounds, 1);
}

#[test]
fn stale_replies_and_transport_errors_cannot_dispatch_or_restore_spent_rounds() {
    let rows = steps("waiting");
    let mut cp = Checkpoint::new(3).unwrap();
    cp.begin_round().unwrap();
    cp.discard_stale();
    apply(&mut cp, Proposal::Plan { steps: vec![1, 2] }, &rows);
    assert!(cp.approved.is_empty());
    cp.begin_round().unwrap();
    cp.model_error("模型请求中断".into());
    assert!(!cp.needs_decision(&rows));
    cp.retry_model();
    assert_eq!(cp.rounds, 2);
    cp.begin_round().unwrap();
    cp.discard_stale();
    assert_eq!(cp.status, DecisionStatus::BudgetExhausted);
}

#[test]
fn decision_identity_ignores_poll_chatter_and_includes_receipts_and_bound_artifacts() {
    let mut rows = steps("waiting");
    let no_captures = BTreeMap::new();
    let before = evidence_key(&rows, &no_captures);
    rows[1].state = "running".into();
    rows[1].evidence = "training...".into();
    rows[1].reason = "latest sample".into();
    assert_eq!(evidence_key(&rows, &no_captures), before);
    rows.reverse();
    assert_eq!(evidence_key(&rows, &no_captures), before);
    rows[1].state = "succeeded".into();
    rows[1].operation = Some("one".into());
    let after = evidence_key(&rows, &no_captures);
    assert_ne!(after, before);
    rows[1].operation = Some("two".into());
    let without_capture = evidence_key(&rows, &no_captures);
    assert_ne!(without_capture, after);
    let mut captures = BTreeMap::from([(
        "two".into(),
        BoundExperiment {
            fingerprint: "recorded-workdir".into(),
            capture: super::super::comparison::CapturedExperiment {
                metrics_sha256: "a".repeat(64),
                manifest_sha256: None,
                manifest: None,
                issue: Some("manifest_missing".into()),
                split_evidence: None,
                observed_samples: None,
                prediction_evidence: None,
            },
        },
    )]);
    let with_capture = evidence_key(&rows, &captures);
    assert_ne!(with_capture, without_capture);
    captures.get_mut("two").unwrap().capture.metrics_sha256 = "b".repeat(64);
    assert_ne!(evidence_key(&rows, &captures), with_capture);
}

#[test]
fn a_required_metric_must_be_numeric_on_each_bound_node_even_after_reopening() {
    let mut rows = steps("succeeded");
    rows[0].evidence = "1. Example\nDOI：https://doi.org/10.1234/study".into();
    rows[1].exit_code = Some(0);
    rows[1].operation = Some("op-a".into());
    rows[1].evidence = "metrics.csv · 4 行数据\naccuracy: n=4, mean=0.8, min=0.7, max=0.9\nF1: n=3, mean=0.6, min=0.3, max=0.8".into();
    let mut peer = rows[1].clone();
    peer.host = "node-b".into();
    peer.ordinal = 3;
    peer.operation = Some("op-b".into());
    rows[2].ordinal = 4;
    rows[2].dependencies.push(3);
    rows.insert(2, peer);
    let mut cp = Checkpoint::adopt(5, &rows).unwrap();
    cp.required_metrics = vec!["accuracy".into(), "F1".into()];
    cp.begin_round().unwrap();
    apply(&mut cp, Proposal::Finish {}, &rows);
    assert_eq!(cp.status, DecisionStatus::Completed);
    let mut cp: Checkpoint = serde_json::from_str(&serde_json::to_string(&cp).unwrap()).unwrap();
    for wrong_column in [
        "f1: n=4, mean=1, min=0, max=1",
        "F1: 跳过（文本、非有限值或全为空值）",
    ] {
        rows[2].evidence =
            format!("metrics.csv · 4 行数据\naccuracy: n=4, mean=1, min=1, max=1\n{wrong_column}");
        assert_eq!(
            missing_metrics(&rows, &cp.required_metrics),
            [(3, "F1".into())]
        );
        assert!(mixed::verified_complete(&rows));
        assert!(!cp.verified(&rows));
    }
    cp.reconcile(&rows);
    assert_eq!(cp.status, DecisionStatus::Ready);
    assert!(cp.detail.contains("步骤 3 · F1"));
    cp.begin_round().unwrap();
    assert!(cp.detail.contains("步骤 3 · F1"));
    apply(&mut cp, Proposal::Finish {}, &rows);
    assert_ne!(cp.status, DecisionStatus::Completed);
    assert!(cp.detail.contains("F1"));
    // Pre-field checkpoint JSON retains the original collect-all-numeric-columns contract.
    let mut old = serde_json::to_value(cp).unwrap();
    old.as_object_mut().unwrap().remove("required_metrics");
    let old: Checkpoint = serde_json::from_value(old).unwrap();
    assert!(old.verified(&rows));
}
