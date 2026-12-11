use super::*;
use std::collections::BTreeMap;

const ID: &str = "research-1";
const TOPIC: &str = "graph models";
const PROJECT: &str = r"C:\science";

fn target(host: &str) -> (String, String, String) {
    (
        host.into(),
        format!("/data/{host}"),
        "remote/helper.py".into(),
    )
}

fn binding(host: &str) -> Binding {
    Binding {
        host: host.into(),
        helper: "remote/helper.py".into(),
        fingerprint: format!("directory-{host}"),
        reason: "已核对目录".into(),
    }
}

async fn reserve(store: &ChatStore, project: &str) -> Result<ChatTurn, String> {
    let (revision, mut conversation) = store.load().await?;
    let turn =
        conversation.record_assignment(ID, "跨节点研究", "已登记".into(), &[], &BTreeMap::new());
    store
        .reserve_mixed(
            revision,
            conversation,
            turn,
            TOPIC.into(),
            project.into(),
            vec![target("a"), target("b")],
        )
        .await
}

async fn snapshot(store: &ChatStore) -> Vec<MixedStep> {
    store.mixed_plan(ID.into()).await.unwrap().unwrap().steps
}

#[tokio::test]
async fn reserve_idempotently_and_join_independent_offline_branches_after_reopening() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store, PROJECT).await.unwrap();
    let (revision, _) = store.load().await.unwrap();
    reserve(&store, PROJECT).await.unwrap();
    assert_eq!(store.load().await.unwrap().0, revision);
    assert!(reserve(&store, r"C:\other").await.is_err());
    assert!(store.jobs(true).await.unwrap().is_empty());
    let due = store.mixed_pending().await.unwrap();
    assert_eq!(due.len(), 3);
    let steps = snapshot(&store).await;
    assert_eq!(steps[3].dependencies, vec![1, 2, 3]);
    assert_eq!(steps[0].workdir, PROJECT);
    assert!(steps[0].dependencies.is_empty());
    store
        .mixed_remote_wait(ID.into(), 3, "离线".into())
        .await
        .unwrap();
    assert_eq!(store.mixed_pending().await.unwrap().len(), 2);
    let (left, right) = tokio::join!(
        store.mixed_claim_local(ID.into(), 1),
        store.mixed_claim_local(ID.into(), 1)
    );
    let exclusive: Vec<_> = [left.unwrap(), right.unwrap()]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(exclusive.len(), 1);
    let reopened = ChatStore::new(tmp.path().into());
    // A read-only external query can be retried after a crash before its evidence was saved.
    reopened
        .run(|conn| {
            conn.execute("UPDATE mixed_steps SET next_poll=0 WHERE ordinal=1", [])
                .map(|_| ())
                .map_err(db_error)
        })
        .await
        .unwrap();
    let token = reopened
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .unwrap();
    assert!(!store
        .mixed_bibliography_page(
            ID.into(),
            1,
            exclusive[0].clone(),
            Database::Crossref,
            Err("stale".into()),
        )
        .await
        .unwrap());
    assert!(snapshot(&reopened).await[0].bibliography.is_none());
    let cite = "Graph networks · https://doi.org/10.1234/example";
    assert!(reopened
        .mixed_local_result(ID.into(), 1, token, Ok(cite.into()))
        .await
        .unwrap());
    assert!(reopened
        .mixed_claim_local(ID.into(), 1)
        .await
        .unwrap()
        .is_none());
    let steps = snapshot(&reopened).await;
    assert_eq!(steps[0].evidence, cite);
    assert_eq!(steps[2].reason, "离线");
    assert_eq!(steps[3].state, "waiting");
    assert!(store.jobs(true).await.unwrap().is_empty());

    // A broken submission must roll back even the operation identity and event.
    store.run(|conn|conn.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON jobs BEGIN SELECT RAISE(ABORT,'fault'); END;").map_err(db_error)).await.unwrap();
    assert!(store
        .mixed_remote_ready(ID.into(), 2, binding("a"))
        .await
        .is_err());
    assert!(snapshot(&store).await[1].operation.is_none());
    store
        .run(|conn| {
            conn.execute_batch("DROP TRIGGER fail_insert;")
                .map_err(db_error)
        })
        .await
        .unwrap();
    assert!(!store
        .mixed_remote_ready(ID.into(), 2, binding("b"))
        .await
        .unwrap());
    let (a, b) = tokio::join!(
        store.mixed_remote_ready(ID.into(), 2, binding("a")),
        reopened.mixed_remote_ready(ID.into(), 2, binding("a"))
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert!(store
        .mixed_remote_ready(ID.into(), 3, binding("b"))
        .await
        .unwrap());
    let jobs = store.jobs(true).await.unwrap();
    assert_eq!(jobs.len(), 2);
    for mut job in jobs {
        assert!(store.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        let text = format!("metrics.csv · {} · mean=0.7", job.host);
        store
            .observed(job, "succeeded".into(), String::new(), Some(text), Some(0))
            .await
            .unwrap();
    }
    let done = snapshot(&store).await;
    assert_eq!(done[3].state, "succeeded");
    assert_eq!(done[1].exit_code, Some(0));
    assert_ne!(done[1].operation, done[2].operation);
    assert!(done[1].evidence.contains("metrics.csv · a"));
    assert!(done[2].evidence.contains("metrics.csv · b"));
    let family = store.jobs_for_request(ID.into()).await.unwrap();
    assert_eq!(family.len(), 2);
    for (offset, job) in family.iter().enumerate() {
        assert_eq!(job.parent_plan_id.as_deref(), Some(ID));
        assert_eq!(job.parent_ordinal, Some(offset + 2));
        let child = store
            .jobs_for_request(job.request_id.clone())
            .await
            .unwrap();
        assert_eq!(child.len(), 1);
        assert_eq!(child[0].operation, job.operation);
    }
    assert_eq!(store.jobs(false).await.unwrap().len(), 2);
    store.clear().await.unwrap();
    assert!(store.load().await.unwrap().1.history().is_empty());
    assert_eq!(snapshot(&reopened).await, done);
    assert!(reopened.mixed_pending().await.unwrap().is_empty());
    let changed = done[1].operation.clone().unwrap();
    let missing = done[2].operation.clone().unwrap();
    reopened
        .run(move |conn| {
            conn.execute(
                "UPDATE jobs SET workdir='/other' WHERE operation=?1",
                [changed],
            )
            .map_err(db_error)?;
            conn.execute(
                "DELETE FROM workflow_events WHERE operation=?1 AND state='succeeded'",
                [missing],
            )
            .map_err(db_error)?;
            Ok(())
        })
        .await
        .unwrap();
    let uncertain = snapshot(&reopened).await;
    assert_eq!(uncertain[0].evidence, cite);
    for step in &uncertain[1..=2] {
        assert_eq!(step.state, "unknown");
        assert!(step.evidence.is_empty());
    }
    assert_eq!(uncertain[3].state, "waiting");
    assert!(reopened.mixed_pending().await.unwrap().is_empty());
}

#[tokio::test]
async fn claim_arbitrates_readers_and_writers_with_durable_directory_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    store.run(|conn|{
        for (op,host,path,fingerprint,kind) in [
            ("read1","node","/lab","same","disk"),
            ("read2","node","/alias","same","directory"),
            ("write1","node","/lab","same","future_writer"),
            ("write2","ssh-alias","/alias","same","future_writer"),
            ("other","node","/other","different","future_writer"),
        ] {
            conn.execute("INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason) VALUES (?1,?1,?2,'helper',?3,?4,?5,'test')",
                params![op,host,path,format!("\"{kind}\""),fingerprint]).map_err(db_error)?;
        }
        Ok(())
    }).await.unwrap();
    let (a, b) = tokio::join!(store.claim("read1".into()), store.claim("read2".into()));
    assert!(a.unwrap() && b.unwrap());
    assert!(!store.claim("write1".into()).await.unwrap());
    assert!(store.claim("other".into()).await.unwrap());
    store.run(|conn|conn.execute("UPDATE jobs SET state='succeeded',exit_code=0,version=version+1 WHERE operation IN ('read1','read2')",[]).map(|_|()).map_err(db_error)).await.unwrap();
    let (a, b) = tokio::join!(store.claim("write1".into()), store.claim("write2".into()));
    let first = a.unwrap();
    assert_ne!(first, b.unwrap());
    let (owner, waiting) = if first {
        ("write1", "write2")
    } else {
        ("write2", "write1")
    };
    let reopened = ChatStore::new(tmp.path().into());
    // A lost receipt still owns the directory after restart, including aliases.
    reopened
        .run(move |conn| {
            conn.execute(
                "UPDATE jobs SET state='unknown',version=version+1 WHERE operation=?1",
                [owner],
            )
            .map(|_| ())
            .map_err(db_error)
        })
        .await
        .unwrap();
    assert!(!reopened.claim(waiting.into()).await.unwrap());
    reopened.run(|conn| conn.execute("INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason) VALUES ('later','later','node','helper','/alias','\"disk\"','same','test')",[]).map(|_|()).map_err(db_error)).await.unwrap();
    assert!(!reopened.claim("later".into()).await.unwrap());
    reopened
        .reject(owner.into(), "明确未运行".into())
        .await
        .unwrap();
    assert!(!reopened.claim("later".into()).await.unwrap());
    assert!(reopened.claim(waiting.into()).await.unwrap());
    reopened
        .reject(waiting.into(), "已拒绝".into())
        .await
        .unwrap();
    assert!(reopened.claim("later".into()).await.unwrap());
}

#[tokio::test]
async fn a_full_page_of_conflicting_jobs_cannot_starve_an_independent_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    store.run(|conn| {
        conn.execute_batch(r#"
            INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state,next_poll)
            VALUES ('owner','owner','a','helper','/lab','"future_writer"','locked','test','unknown',unixepoch()+30);
            WITH RECURSIVE offsets(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM offsets WHERE i<40)
            INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason)
            SELECT 'blocked-'||i,'blocked-'||i,'a','helper','/lab','"disk"','locked','test' FROM offsets;
            INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason)
            VALUES ('independent','independent','a','helper','/independent','"disk"','free','test');
        "#).map_err(db_error)
    }).await.unwrap();
    let due = store.jobs(true).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].operation, "independent");
    assert!(store.claim(due[0].operation.clone()).await.unwrap());
    assert!(!store.claim("blocked-1".into()).await.unwrap());
}
