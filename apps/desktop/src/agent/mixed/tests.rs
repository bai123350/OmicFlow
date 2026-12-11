use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Barrier;
mod databases;

const PLAN: &str = "research-01";
const DOI: &str = "https://doi.org/10.1234/graphs";

struct TestIo {
    searches: AtomicUsize,
    checks: AtomicUsize,
    online: bool,
    rendezvous: Option<Barrier>,
}

impl TestIo {
    fn new(online: bool, rendezvous: Option<Barrier>) -> Arc<Self> {
        Arc::new(Self {
            searches: 0.into(),
            checks: 0.into(),
            online,
            rendezvous,
        })
    }
}

impl ResearchIo for TestIo {
    async fn bibliography(
        &self,
        work: &MixedWork,
        _: &ChatStore,
        database: Database,
    ) -> Result<Vec<Record>, String> {
        assert_eq!(database, Database::Crossref);
        assert_eq!(work.topic, "graph benchmarks");
        self.searches.fetch_add(1, Ordering::SeqCst);
        if let Some(barrier) = &self.rendezvous {
            barrier.wait().await;
        }
        Ok(vec![Record::new(
            "Graph benchmarks".into(),
            String::new(),
            vec![DOI.into()],
        )])
    }

    async fn preflight(&self, work: &MixedWork) -> Result<Binding, String> {
        assert!(matches!(work.host.as_str(), "node-a" | "node-b"));
        self.checks.fetch_add(1, Ordering::SeqCst);
        if let Some(barrier) = &self.rendezvous {
            barrier.wait().await;
        }
        if !self.online {
            return Err("主机离线".into());
        }
        Ok(Binding {
            host: work.host.clone(),
            helper: work.helper.clone(),
            fingerprint: "a".repeat(64),
            reason: "已预检".into(),
        })
    }
}

async fn reserve(store: &ChatStore) {
    let (rev, mut conversation) = store.load().await.unwrap();
    let turn =
        conversation.record_assignment(PLAN, "跨节点研究", "已登记".into(), &[], &BTreeMap::new());
    let targets = ["a", "b"]
        .iter()
        .map(|name| {
            (
                format!("node-{name}"),
                format!("/data/{name}"),
                "remote/kagent_tmux.py".into(),
            )
        })
        .collect();
    store
        .reserve_mixed(
            rev,
            conversation,
            turn,
            "graph benchmarks".into(),
            "project".into(),
            targets,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn offline_nodes_do_not_block_bibliography_and_restart_reuses_every_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ChatStore::new(tmp.path().into());
    reserve(&store).await;
    // All three branches must start before any finishes.
    let offline = TestIo::new(false, Some(Barrier::new(3)));
    tokio::time::timeout(Duration::from_secs(8), tick(&store, &offline))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(offline.searches.load(Ordering::SeqCst), 1);
    assert_eq!(offline.checks.load(Ordering::SeqCst), 2);
    assert!(store.jobs(false).await.unwrap().is_empty());
    let plan = store.mixed_plan(PLAN.into()).await.unwrap().unwrap();
    assert_eq!(kagent_core::agent::mixed::source_urls(&plan.steps), [DOI]);
    assert!(plan.steps[0].evidence.contains("Graph benchmarks"));
    assert!(plan
        .steps
        .iter()
        .filter(|s| s.kind == "metrics")
        .all(|s| s.reason.contains("离线")));

    let reopened = ChatStore::new(tmp.path().into());
    // Advance the scheduler's retry clock without making the test sleep.
    reopened
        .run(|conn| {
            conn.execute(
                "UPDATE mixed_steps SET next_poll=0 WHERE kind='metrics'",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
    let online = TestIo::new(true, None);
    let (first, other) = tokio::join!(tick(&reopened, &online), tick(&reopened, &online));
    first.unwrap();
    other.unwrap();
    assert_eq!(online.searches.load(Ordering::SeqCst), 0);
    let jobs = reopened.jobs(false).await.unwrap();
    assert_eq!(jobs.len(), 2);
    let mut identities = BTreeMap::new();
    for mut job in jobs {
        assert_eq!(job.kind, JobKind::MetricsSummary);
        assert_eq!(
            job.workdir,
            format!("/data/{}", job.host.strip_prefix("node-").unwrap())
        );
        assert!(identities
            .insert(job.host.clone(), job.operation.clone())
            .is_none());
        assert!(reopened.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        let mean = if job.host == "node-a" { "0.8" } else { "0.9" };
        let evidence = format!(
            "[stdout] metrics.csv · 1 行数据\naccuracy: n=1, mean={mean}, min={mean}, max={mean}\n"
        );
        reopened
            .observed(
                job,
                "succeeded".into(),
                String::new(),
                Some(evidence),
                Some(0),
            )
            .await
            .unwrap();
    }
    let final_store = ChatStore::new(tmp.path().into());
    let after = TestIo::new(true, None);
    tick(&final_store, &after).await.unwrap();
    assert_eq!(after.checks.load(Ordering::SeqCst), 0);
    assert_eq!(after.searches.load(Ordering::SeqCst), 0);
    let plan = final_store.mixed_plan(PLAN.into()).await.unwrap().unwrap();
    let joined = plan
        .steps
        .iter()
        .find(|s| !s.dependencies.is_empty())
        .unwrap();
    assert_eq!(joined.dependencies.len(), 3);
    assert_eq!(joined.state, "succeeded");
    assert_eq!(kagent_core::agent::mixed::phase(&plan.steps), "已完成");
    for step in plan.steps.iter().filter(|s| s.kind == "metrics") {
        assert_eq!(step.state, "succeeded");
        assert_eq!(step.operation.as_ref(), identities.get(&step.host));
        assert_eq!(step.exit_code, Some(0));
        let expected = if step.host == "node-a" {
            "mean=0.8"
        } else {
            "mean=0.9"
        };
        assert!(step.evidence.contains(expected));
    }
}
