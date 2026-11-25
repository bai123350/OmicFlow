use super::*;

#[tokio::test]
async fn terminal_operations_are_bounded_and_bound_to_host_and_helper() {
    let temp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(temp.path().into());
    store.run(|conn| {
        for n in 0..13 {
            let (host, helper, state) = match n {
                10 => ("other", "helper", "running"),
                11 => ("node-a", "other", "running"),
                12 => ("node-a", "helper", "waiting"),
                _ => ("node-a", "helper", "starting"),
            };
            conn.execute(
                "INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state)
                 VALUES (?1,?1,?2,?3,'/lab','\"directory\"','binding','test',?4)",
                params![format!("op{n}"), host, helper, state],
            ).map_err(db_error)?;
        }
        Ok(())
    }).await.unwrap();
    let recent = store
        .terminal_operations("node-a".into(), "helper".into())
        .await
        .unwrap();
    assert_eq!(
        recent,
        (2..10).rev().map(|n| format!("op{n}")).collect::<Vec<_>>()
    );
}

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
async fn recent_tasks_page_logical_workflows_and_preserve_legacy_bindings() {
    let directory = tempfile::tempdir().unwrap();
    let store = ChatStore::new(directory.path().into());
    store.run(|conn| {
        conn.execute_batch(
            r#"INSERT INTO job_requests(id,turn) VALUES ('no-jobs',NULL);
               INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state,exit_code)
               VALUES ('old-a','legacy','node-a','helper','/first','"disk"','binding','test','succeeded',0);"#,
        ).map_err(db_error)
    }).await.unwrap();
    submit(&store, "two-steps").await;
    store.run(|conn| {
        // A later legacy member must not make its older task the newest task.
        conn.execute_batch(
            r#"INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state,exit_code)
               VALUES ('old-b','legacy','node-b','helper','/second','"disk"','binding','test','blocked',NULL),
                      ('old-c','legacy','node-c','helper','/second','"disk"','binding','test','unknown',NULL),
                      ('old-d','legacy','node-d','helper','/second','"disk"','binding','test','failed',3),
                      ('old-e','legacy','node-e','helper','/second','"disk"','binding','test','succeeded',3);
               UPDATE jobs SET state='succeeded',exit_code=0 WHERE request_id IN ('two-steps','two-steps/2');"#,
        ).map_err(db_error)
    }).await.unwrap();

    let reopened = ChatStore::new(directory.path().into());
    let page = reopened.recent_tasks(1, 0).await.unwrap();
    assert_eq!(page.len(), 1);
    let first = &page[0];
    assert_eq!(first.id, "two-steps");
    assert_eq!(
        (first.host_count, first.step_count, first.operation_count),
        (2, 2, 4)
    );
    assert_eq!(first.workdir.as_deref(), Some("/project"));
    assert_eq!((first.succeeded, first.failed, first.uncertain), (4, 0, 0));

    let page = reopened.recent_tasks(10, 1).await.unwrap();
    assert_eq!(page.len(), 1);
    let legacy = &page[0];
    assert_eq!(legacy.id, "legacy");
    assert_eq!(
        (legacy.host_count, legacy.step_count, legacy.operation_count),
        (5, 1, 5)
    );
    assert_eq!(legacy.workdir, None);
    assert_eq!(
        (legacy.succeeded, legacy.failed, legacy.uncertain),
        (1, 2, 2)
    );
    assert!(reopened
        .recent_tasks(10, usize::MAX)
        .await
        .unwrap()
        .is_empty());

    reopened.clear().await.unwrap();
    let remaining = reopened.recent_tasks(10, 0).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "legacy");
    assert_eq!(remaining[0].operation_count, 5);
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
