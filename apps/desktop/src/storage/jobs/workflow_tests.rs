use super::*;

async fn submit(store: &ChatStore, id: &str) -> ChatTurn {
    let (rev, mut c) = store.load().await.unwrap();
    let hosts = ["node-a".to_owned(), "node-b".to_owned()];
    let turn = c.record_assignment(
        id,
        "在两台主机先盘点实验文件，再汇总实验指标",
        "已接受".into(),
        &hosts,
        &BTreeMap::new(),
    );
    let bindings = hosts
        .into_iter()
        .map(|host| Binding {
            fingerprint: "0".repeat(64),
            host,
            helper: "helper".into(),
            reason: "test".into(),
        })
        .collect();
    store
        .reserve(
            rev,
            c,
            turn,
            "/project".into(),
            vec![JobKind::Directory, JobKind::MetricsSummary],
            bindings,
        )
        .await
        .unwrap()
}

async fn observe(store: &ChatStore, mut job: Job, state: &str, code: Option<i32>) {
    if job.state == "queued" {
        assert!(store.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
    }
    let output = (job.kind == JobKind::MetricsSummary && state == "succeeded")
        .then(|| "accuracy: n=2, mean=0.9, min=0.85, max=0.95".into());
    store
        .observed(job, state.into(), String::new(), output, code)
        .await
        .unwrap();
}

#[tokio::test]
async fn batch_waits_for_every_host_and_recovers_from_an_unknown_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    submit(&store, "r").await;
    submit(&store, "r").await;
    let jobs = store.jobs_for_request("r".into()).await.unwrap();
    assert_eq!(jobs.len(), 4);
    assert!(jobs
        .iter()
        .all(|j| j.step_count == 2 && j.request_id == "r"));
    assert_eq!(store.active_counts().await.unwrap()["node-a"], 1);
    let mut first = store.jobs(true).await.unwrap();
    assert!(first.iter().all(|j| j.step_index == 1));
    let peer = first.pop().unwrap();
    observe(&store, first.pop().unwrap(), "succeeded", Some(0)).await;
    observe(&store, peer, "unknown", None).await;
    let reopened = ChatStore::new(tmp.path().into());
    assert!(reopened
        .jobs(true)
        .await
        .unwrap()
        .iter()
        .all(|j| j.step_index == 1));
    let jobs = reopened.jobs_for_request("r".into()).await.unwrap();
    let peer = jobs.into_iter().find(|j| j.state == "unknown").unwrap();
    observe(&reopened, peer, "succeeded", Some(0)).await;
    let next = reopened.jobs(true).await.unwrap();
    assert_eq!(next.len(), 2);
    assert!(next
        .iter()
        .all(|j| j.step_index == 2 && j.state == "queued" && j.kind == JobKind::MetricsSummary));
    for job in next {
        observe(&reopened, job, "succeeded", Some(0)).await;
    }
    let report = crate::agent::dispatcher::report("任务结果", &reopened)
        .await
        .unwrap();
    assert!(
        report.answer.contains("任务已完成") && report.answer.contains("4/4"),
        "{}",
        report.answer
    );
    assert_eq!(report.answer.matches("accuracy: n=2, mean=0.9").count(), 2);
    assert!(reopened.jobs(true).await.unwrap().is_empty());
}

#[tokio::test]
async fn clear_preserves_dependencies_and_a_failed_peer_blocks_all_successors() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    submit(&store, "r").await;
    let mut first = store.jobs(true).await.unwrap();
    observe(&store, first.pop().unwrap(), "succeeded", Some(0)).await;
    store.clear().await.unwrap();
    assert_eq!(store.jobs(false).await.unwrap().len(), 4);
    observe(&store, first.pop().unwrap(), "failed", Some(3)).await;
    assert!(store.jobs(true).await.unwrap().is_empty());
    for job in store
        .jobs_for_request("r".into())
        .await
        .unwrap()
        .into_iter()
        .filter(|j| j.step_index == 2)
    {
        assert_eq!(job.state, "blocked");
        assert!(!store.claim(job.operation.clone()).await.unwrap());
        assert_eq!(
            store.job_evidence(job.operation).await.unwrap().status,
            "unavailable"
        );
    }
    store.clear().await.unwrap();
    assert!(store.jobs(false).await.unwrap().is_empty());
    assert!(store.contract("r".into()).await.unwrap().is_none());
}

#[tokio::test]
async fn upgrading_v1_preserves_operation_identity_and_pending_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    store.load().await.unwrap();
    store.run(|conn| {
        conn.execute_batch("DROP VIEW agent_jobs; DROP TABLE workflow_steps; DROP TABLE workflow_contracts;
          DROP TABLE project_preferences; PRAGMA user_version=1;
          INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state)
          VALUES ('legacy-op','legacy-task','node-a','helper','/project','\"disk\"','old-binding','reason','starting')").unwrap();
        Ok(())
    }).await.unwrap();
    let mut jobs = store.jobs(true).await.unwrap();
    let legacy = jobs.pop().unwrap();
    assert_eq!((legacy.step_index, legacy.step_count), (1, 1));
    assert_eq!(
        (&*legacy.request_id, &*legacy.operation, &*legacy.state),
        ("legacy-task", "legacy-op", "starting")
    );
    assert!(!store.claim(legacy.operation).await.unwrap());
}
