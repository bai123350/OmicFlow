use super::*;
use crate::{models::ModelSelection, storage::jobs::Binding};

const PROJECT: &str = "data-project";
const PARENT: &str = "10000000-0000-4000-8000-000000000001";
const CHILD: &str = "10000000-0000-4000-8000-000000000002";
const SIBLING: &str = "10000000-0000-4000-8000-000000000003";
const GRANDCHILD: &str = "10000000-0000-4000-8000-000000000004";

fn changes(dir: &str) -> VariantChanges {
    VariantChanges {
        variable: "随机种子".into(),
        baseline_value: "1".into(),
        variant_value: "2".into(),
        reason: "检查重复运行的稳定性".into(),
        targets: vec![VariantTarget {
            ordinal: 2,
            workdir: dir.into(),
        }],
    }
}

async fn reserve(store: &ChatStore) {
    let (rev, mut chat) = store.load().await.unwrap();
    let turn = chat.record_research_plan(PARENT, "基线", "登记基线任务".into());
    store
        .reserve_mixed_with_decision(
            rev,
            chat,
            turn,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: "graph".into(),
                goal: "比较准确率".into(),
                project: PROJECT.into(),
                targets: vec![("node-a".into(), "/baseline".into(), "helper.py".into())],
                config: Some((ModelSelection::local(), 6)),
                required_metrics: vec!["accuracy".into()],
            },
        )
        .await
        .unwrap();
}

async fn execute(store: &ChatStore, id: &str, success: bool) {
    let token = store
        .mixed_claim_local(id.into(), 1)
        .await
        .unwrap()
        .unwrap();
    store
        .mixed_local_result(id.into(), 1, token, Err("Crossref unavailable".into()))
        .await
        .unwrap();
    store
        .mixed_remote_ready(
            id.into(),
            2,
            Binding {
                host: "node-a".into(),
                helper: "helper.py".into(),
                fingerprint: "device:inode".into(),
                reason: "checked".into(),
            },
        )
        .await
        .unwrap();
    let mut job = store
        .jobs_for_request(id.into())
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(store.claim(job.operation.clone()).await.unwrap());
    job.version += 1;
    let (state, detail, output, code) = if success {
        (
            "succeeded",
            "",
            "metrics.csv · 2 行数据\naccuracy: n=2, mean=0.5, min=0, max=1",
            0,
        )
    } else {
        (
            "failed",
            "已核对实验目录并确认 metrics.csv 可读",
            "[stdout] starting\n[stderr] metrics.csv 缺失",
            1,
        )
    };
    store
        .observed(
            job,
            state.into(),
            detail.into(),
            Some(output.into()),
            Some(code),
        )
        .await
        .unwrap();
}

async fn derive(
    store: &ChatStore,
    parent: &str,
    child: &str,
    dir: &str,
) -> Result<ChatTurn, String> {
    store
        .derive_experiment(PROJECT.into(), 1, parent.into(), child.into(), changes(dir))
        .await
}

#[tokio::test]
async fn siblings_retries_failures_and_successful_grandchildren_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store).await;
    assert!(derive(&store, PARENT, CHILD, "/variant").await.is_err());
    execute(&store, PARENT, true).await;
    let baseline = store
        .mixed_plan(PARENT.into())
        .await
        .unwrap()
        .unwrap()
        .steps;
    let (a, b) = tokio::join!(
        derive(&store, PARENT, CHILD, "/variant"),
        derive(&store, PARENT, CHILD, "/variant")
    );
    assert_eq!(a.unwrap().request_id, b.unwrap().request_id);
    assert!(derive(&store, PARENT, CHILD, "/alias").await.is_err());
    let saved = store.decision_view(CHILD.into()).await.unwrap().unwrap();
    assert_eq!(saved.checkpoint.limit, 6);
    assert_eq!(saved.checkpoint.required_metrics, ["accuracy"]);
    assert_eq!(saved.checkpoint.rounds, 0);
    let new = store.mixed_plan(CHILD.into()).await.unwrap().unwrap();
    assert_eq!(
        (new.topic.as_str(), new.goal.as_str()),
        ("graph", "比较准确率")
    );
    assert_eq!(new.steps[1].workdir, "/variant");
    assert!(new
        .steps
        .iter()
        .all(|s| s.operation.is_none() && s.evidence.is_empty()));
    derive(&store, PARENT, SIBLING, "/failed").await.unwrap();
    execute(&store, SIBLING, false).await;
    assert!(derive(&store, SIBLING, GRANDCHILD, "/grand").await.is_err());
    execute(&store, CHILD, true).await;
    let store = ChatStore::new(tmp.path().into());
    derive(&store, CHILD, GRANDCHILD, "/grand").await.unwrap();
    let root = store
        .plan_report_snapshot(PARENT.into(), 1, PROJECT.into())
        .await
        .unwrap()
        .unwrap();
    assert!(root.family.can_derive && root.family.parent.is_none());
    assert_eq!(root.current.0.steps, baseline);
    assert_eq!(root.family.children.len(), 2);
    assert_eq!(root.family.children[0].state, "succeeded");
    assert_eq!(root.family.children[1].state, "failed");
    assert!(root.family.children[1]
        .failure
        .as_deref()
        .unwrap()
        .contains("metrics.csv 缺失"));
    let error = root.family.children[1].failure.as_deref().unwrap();
    assert!(
        error.contains("退出码 1")
            && !error.contains("确认 metrics.csv 可读")
            && !error.contains("starting")
    );
    let child = store
        .plan_report_snapshot(CHILD.into(), 1, PROJECT.into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(child.family.children[0].child_id, GRANDCHILD);
    assert_eq!(child.family.parent.unwrap().changes, changes("/variant"));
    assert_eq!(child.baseline.unwrap().0.steps, baseline);
}

#[tokio::test]
async fn derived_plan_and_link_roll_back_together_and_scope_is_checked_on_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store).await;
    execute(&store, PARENT, true).await;
    let rev = store.load().await.unwrap().0;
    store.run(|c| c.execute_batch("CREATE TRIGGER fail_link BEFORE INSERT ON experiment_variants BEGIN SELECT RAISE(ABORT,'fault'); END;")
        .map_err(db)).await.unwrap();
    assert!(derive(&store, PARENT, CHILD, "/variant").await.is_err());
    assert_eq!(rev, store.load().await.unwrap().0);
    assert!(store.mixed_plan(CHILD.into()).await.unwrap().is_none());
    store
        .run(|c| {
            c.execute_batch("DROP TRIGGER fail_link; DELETE FROM workspace_research_tasks;")
                .map_err(db)
        })
        .await
        .unwrap();
    for dir in ["/baseline", "/p/../variant", "relative", "//network"] {
        assert!(derive(&store, PARENT, CHILD, dir).await.is_err());
    }
    // The original session can adopt an older plan from its recorded transcript.
    derive(&store, PARENT, CHILD, "/variant").await.unwrap();
    assert!(store
        .derive_experiment(
            "wrong".into(),
            1,
            PARENT.into(),
            CHILD.into(),
            changes("/variant")
        )
        .await
        .is_err());
    store.run(|c| c.execute_batch("UPDATE desktop_chat_sessions SET snapshot=(SELECT body FROM conversation) WHERE id=1;
        INSERT INTO desktop_chat_sessions(id,title,snapshot) VALUES(2,'',NULL);").map_err(db)).await.unwrap();
    assert!(store
        .derive_experiment(
            PROJECT.into(),
            1,
            PARENT.into(),
            CHILD.into(),
            changes("/variant")
        )
        .await
        .is_err());
    assert!(store
        .derive_experiment(
            PROJECT.into(),
            2,
            PARENT.into(),
            CHILD.into(),
            changes("/variant")
        )
        .await
        .is_err());
    assert!(store
        .plan_report_snapshot(PARENT.into(), 2, PROJECT.into())
        .await
        .unwrap()
        .is_none());
    let legacy_export = store
        .report_snapshot_for_export(PARENT.into(), PROJECT.into(), Some(2))
        .await
        .unwrap()
        .unwrap();
    assert!(legacy_export.family.children.is_empty() && !legacy_export.family.can_derive);
}

#[tokio::test]
async fn completed_metrics_still_require_nonlocal_model_acceptance() {
    use kagent_core::agent::decision::DecisionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store).await;
    execute(&store, PARENT, true).await;
    let mut plan = store.mixed_plan(PARENT.into()).await.unwrap().unwrap();
    let mut decision = store.decision_view(PARENT.into()).await.unwrap().unwrap();
    decision.model.provider = crate::models::catalog::ModelProvider::Custom;
    plan.steps[0].state = "succeeded".into();
    plan.steps[0].evidence = "1. Report\nDOI：https://doi.org/10.1234/example".into();
    plan.steps[2].state = "succeeded".into();
    decision.checkpoint.approved = vec![1, 2];
    for (phase, expected) in [
        (DecisionStatus::Ready, "running"),
        (DecisionStatus::Thinking, "running"),
        (DecisionStatus::WaitingEvidence, "running"),
        (DecisionStatus::NeedsClarification, "blocked"),
        (DecisionStatus::ModelError, "failed"),
        (DecisionStatus::BudgetExhausted, "failed"),
        (DecisionStatus::NoProgress, "failed"),
        (DecisionStatus::Completed, "succeeded"),
    ] {
        decision.checkpoint.status = phase;
        assert_eq!(status(&plan, "active", Some(&decision)).0, expected);
    }
    decision.in_flight = true;
    assert_eq!(status(&plan, "active", Some(&decision)).0, "running");
    let mut broken = plan.steps[1].clone();
    broken.state = "failed".into();
    broken.exit_code = Some(2);
    broken.reason = "成功预检".into();
    broken.evidence = format!("[stderr] 缺少结果 {}", "x".repeat(2000));
    let detail = failure_detail(&broken).unwrap();
    assert!(
        detail.contains("退出码 2")
            && detail.contains("缺少结果")
            && detail.len() < 1000
            && !detail.contains("成功预检")
    );
    broken.state = "blocked".into();
    broken.exit_code = None;
    broken.reason = "等待节点权限".into();
    assert_eq!(failure_detail(&broken).as_deref(), Some("等待节点权限"));
}
