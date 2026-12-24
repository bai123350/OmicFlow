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
    submit_scoped(store, id, None).await
}

async fn submit_scoped(store: &ChatStore, id: &str, project: Option<String>) -> ChatTurn {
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
        .reserve_scoped(
            rev,
            c,
            turn,
            "/project".into(),
            (vec![JobKind::Directory, JobKind::MetricsSummary], bindings),
            project,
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
async fn workflow_history_ignores_retries_stale_observers_and_same_state_polls() {
    let tmp = tempfile::tempdir().unwrap();
    let first = ChatStore::new(tmp.path().into());
    let second = ChatStore::new(tmp.path().into());
    submit(&first, "r").await;
    submit(&second, "r").await;
    let operation = first.jobs(true).await.unwrap().pop().unwrap().operation;
    let (a, b) = tokio::join!(
        first.claim(operation.clone()),
        second.claim(operation.clone())
    );
    assert_ne!(a.unwrap(), b.unwrap());
    async fn lookup(store: &ChatStore, operation: &str) -> Job {
        store
            .jobs_for_request("r".into())
            .await
            .unwrap()
            .into_iter()
            .find(|job| job.operation == operation)
            .unwrap()
    }
    let job = lookup(&first, &operation).await;
    let stale = lookup(&second, &operation).await;
    observe(&first, job, "running", None).await;
    observe(&second, stale, "failed", Some(1)).await;
    observe(&first, lookup(&first, &operation).await, "running", None).await;
    let polled = first.workflow_history("r".into()).await.unwrap().unwrap();
    assert!(polled.replay("r").issue.is_none());
    assert_eq!(lookup(&first, &operation).await.version, 3);
    assert_eq!(polled.events.last().unwrap().version, 2);
    observe(&first, lookup(&first, &operation).await, "unknown", None).await;
    let reopened = ChatStore::new(tmp.path().into());
    let history = reopened
        .workflow_history("r".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(history.events.len(), 7); // Four intentions and three distinct transitions.
    assert!(history.events.iter().all(|e| e.timestamp.is_some()));
    assert!(history.events.windows(2).all(|p| p[0].seq < p[1].seq));
    let trace: Vec<_> = history
        .events
        .iter()
        .filter(|e| e.operation == operation)
        .map(|e| (e.state.as_str(), e.version))
        .collect();
    assert_eq!(
        trace,
        [
            ("queued", 0),
            ("starting", 1),
            ("running", 2),
            ("unknown", 4)
        ]
    );
    assert!(!reopened.claim(operation).await.unwrap());
}

#[tokio::test]
async fn replay_compares_the_last_event_with_the_job_without_repairing_or_dispatching() {
    use kagent_core::agent::workflow::WorkflowPhase;
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    submit(&store, "truncated").await;
    let job = store.jobs(true).await.unwrap().pop().unwrap();
    let operation = job.operation.clone();
    observe(&store, job, "succeeded", Some(0)).await;
    let valid = store
        .workflow_history("truncated".into())
        .await
        .unwrap()
        .unwrap();
    assert!(valid.replay("truncated").issue.is_none());
    let seq = valid.events.last().unwrap().seq;
    store
        .run(|db| {
            db.execute("UPDATE jobs SET version=0 WHERE state='succeeded'", [])
                .map(|_| ())
                .map_err(db_error)
        })
        .await
        .unwrap();
    let regressed = store
        .workflow_history("truncated".into())
        .await
        .unwrap()
        .unwrap()
        .replay("truncated");
    assert_eq!(regressed.assessment.phase, WorkflowPhase::Unknown);
    assert!(regressed.issue.unwrap().contains("版本"));
    let version = valid.events.last().unwrap().version;
    store
        .run(move |db| {
            db.execute(
                "UPDATE jobs SET version=?1 WHERE state='succeeded'",
                [version],
            )
            .map_err(db_error)?;
            db.execute("DELETE FROM workflow_events WHERE seq=?1", [seq])
                .map(|_| ())
                .map_err(db_error)
        })
        .await
        .unwrap();
    let reopened = ChatStore::new(tmp.path().into());
    let (history, jobs) = reopened
        .workflow_receipts("truncated".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(history.events.len() + 1, valid.events.len());
    let replay = history.replay("truncated");
    assert_eq!(replay.assessment.phase, WorkflowPhase::Unknown);
    let message = replay.issue.unwrap();
    assert!(message.contains(&operation) && message.contains("最后事件"));
    let job = jobs.iter().find(|job| job.operation == operation).unwrap();
    assert_eq!((job.state.as_str(), job.exit_code), ("succeeded", Some(0)));
    assert_eq!(
        reopened
            .workflow_history("truncated".into())
            .await
            .unwrap()
            .unwrap()
            .events,
        history.events
    );
    assert!(!reopened.claim(operation).await.unwrap());
}

#[tokio::test]
async fn event_write_failure_rolls_back_intent_and_conversation_for_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    let (rev, mut convo) = store.load().await.unwrap();
    let turn =
        convo.record_assignment("atomic", "目录盘点", "已接受".into(), &[], &BTreeMap::new());
    store
        .run(|db| {
            db.execute_batch(
                "CREATE TRIGGER fail_event BEFORE INSERT ON workflow_events WHEN NEW.host='node-b'
         BEGIN SELECT RAISE(ABORT,'fixture interrupted'); END;",
            )
            .map_err(db_error)
        })
        .await
        .unwrap();
    let try_submit = || {
        store.reserve(
            rev,
            convo.clone(),
            turn.clone(),
            "/lab".into(),
            vec![JobKind::Directory],
            ["node-a", "node-b"]
                .into_iter()
                .map(|host| Binding {
                    fingerprint: "f".repeat(64),
                    host: host.into(),
                    helper: "helper".into(),
                    reason: "test".into(),
                })
                .collect(),
        )
    };
    assert!(try_submit().await.is_err());
    let reopened = ChatStore::new(tmp.path().into());
    assert_eq!(reopened.load().await.unwrap().0, rev);
    assert!(reopened
        .workflow_history("atomic".into())
        .await
        .unwrap()
        .is_none());
    assert!(reopened.jobs(false).await.unwrap().is_empty());
    reopened
        .run(|db| {
            db.execute_batch("DROP TRIGGER fail_event")
                .map_err(db_error)
        })
        .await
        .unwrap();
    try_submit().await.unwrap();
    assert_eq!(
        reopened
            .workflow_history("atomic".into())
            .await
            .unwrap()
            .unwrap()
            .events
            .len(),
        2
    );
}

#[tokio::test]
async fn existing_v5_workflow_is_snapshotted_once_and_continues_with_original_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let first = ChatStore::new(tmp.path().into());
    submit(&first, "migrate").await;
    let job = first.jobs(true).await.unwrap().pop().unwrap();
    let id = job.operation.clone();
    observe(&first, job, "unknown", None).await;
    first
        .run(|db| {
            db.execute_batch(
                "DROP TRIGGER workflow_record_intent; DROP TRIGGER workflow_record_transition;
         DROP TRIGGER workflow_forget_events; DROP TABLE workflow_events;",
            )
            .map_err(db_error)
        })
        .await
        .unwrap();
    let second = ChatStore::new(tmp.path().into());
    let (a, b) = tokio::join!(
        first.workflow_history("migrate".into()),
        second.workflow_history("migrate".into())
    );
    let history = a.unwrap().unwrap();
    assert_eq!(history.steps, 2);
    assert_eq!(history.hosts, ["node-a", "node-b"]);
    assert_eq!(history.events, b.unwrap().unwrap().events);
    assert_eq!(history.events.len(), 4);
    assert!(history
        .events
        .iter()
        .all(|e| e.origin == "legacy_snapshot" && e.timestamp.is_none()));
    let pending = second
        .jobs_for_request("migrate".into())
        .await
        .unwrap()
        .into_iter()
        .find(|j| j.operation == id)
        .unwrap();
    observe(&second, pending, "succeeded", Some(0)).await;
    let events = first
        .workflow_history("migrate".into())
        .await
        .unwrap()
        .unwrap()
        .events;
    assert_eq!(events.len(), 5);
    assert_eq!(
        (
            &*events[4].operation,
            &*events[4].origin,
            events[4].exit_code
        ),
        (&*id, "transition", Some(0))
    );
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
               UPDATE jobs SET state='succeeded',exit_code=0,version=version+1 WHERE request_id IN ('two-steps','two-steps/2');"#,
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
    assert!(store.workflow_history("r".into()).await.unwrap().is_some());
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
    assert!(store.workflow_history("r".into()).await.unwrap().is_none());
}

#[tokio::test]
async fn upgrading_v1_preserves_operation_identity_and_pending_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    store.load().await.unwrap();
    store.run(|conn| {
        conn.execute_batch("DROP TRIGGER workflow_record_intent; DROP TRIGGER workflow_record_transition;
          DROP TRIGGER workflow_forget_events; DROP TABLE workflow_events;
          DROP VIEW agent_jobs; DROP TABLE workflow_steps; DROP TABLE workflow_contracts;
          DROP TABLE project_preferences; PRAGMA user_version=1;
          INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state)
          VALUES ('legacy-op','legacy-task','node-a','helper','/project','\"disk\"','old-binding','reason','starting')").unwrap();
        Ok(())
    }).await.unwrap();
    let store = ChatStore::new(tmp.path().into());
    let mut jobs = store.jobs(true).await.unwrap();
    let legacy = jobs.pop().unwrap();
    assert_eq!((legacy.step_index, legacy.step_count), (1, 1));
    assert_eq!(
        (&*legacy.request_id, &*legacy.operation, &*legacy.state),
        ("legacy-task", "legacy-op", "starting")
    );
    assert!(!store.claim(legacy.operation).await.unwrap());
    let imported = store
        .workflow_history("legacy-task".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(imported.steps, 1);
    assert_eq!(imported.hosts, ["node-a"]);
    assert_eq!(imported.events.len(), 1);
    assert_eq!(imported.events[0].origin, "legacy_snapshot");
    assert_eq!(imported.events[0].timestamp, None);
}

#[tokio::test]
async fn second_step_metric_artifacts_reopen_under_their_task_with_each_hosts_batch_binding() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    submit_scoped(&store, "r", Some("A".into())).await;
    for job in store.jobs(true).await.unwrap() {
        observe(&store, job, "succeeded", Some(0)).await;
    }
    for mut job in store.jobs(true).await.unwrap() {
        assert_eq!(job.step_index, 2);
        assert!(store.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        let experiment = serde_json::json!({
            "workdir": job.workdir,
            "binding": job.fingerprint,
            "summary": "metrics.csv · 1 行数据\naccuracy: n=1, mean=1, min=1, max=1",
            "capture": {"metrics_sha256": "a".repeat(64)}
        });
        // A mismatched task must roll back the successful observation so
        // the correctly bound receipt can still be recorded.
        let mut mismatched = store
            .jobs_for_request("r".into())
            .await
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.operation == job.operation)
            .unwrap();
        mismatched.request_id = "another-task".into();
        assert!(store
            .record_observation(
                mismatched,
                "succeeded".into(),
                String::new(),
                None,
                Some(0),
                Some(serde_json::from_value(experiment.clone()).unwrap()),
            )
            .await
            .is_err());
        store
            .record_observation(
                job,
                "succeeded".into(),
                String::new(),
                None,
                Some(0),
                Some(serde_json::from_value(experiment).unwrap()),
            )
            .await
            .unwrap();
    }
    let reopened = ChatStore::new(tmp.path().into());
    let hosts = reopened
        .run(|db| {
            let mut stmt = db.prepare(
                "SELECT a.host FROM metric_artifacts a
                 JOIN agent_jobs j USING (operation,request_id,host,helper,workdir,fingerprint,output)
                 WHERE j.task_id='r' AND j.step_index=2 AND j.state='succeeded' AND j.exit_code=0
                 ORDER BY a.host"
            ).map_err(db_error)?;
            let rows = stmt.query_map([], |r| r.get::<_,String>(0)).map_err(db_error)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
        })
        .await
        .unwrap();
    assert_eq!(hosts, ["node-a", "node-b"]);
}
