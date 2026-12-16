//! Same-process queue mutations wake all consumers. A bounded rescan also finds
//! commits by another desktop process, which cannot share our watch channel.
use super::chat::ChatStore;
use rusqlite::Connection;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::watch;

pub(super) fn observe(conn: &Connection) -> watch::Sender<()> {
    let (sender, _) = watch::channel(());
    let touched = Arc::new(AtomicBool::new(false));
    let changed = Arc::clone(&touched);
    conn.update_hook(Some(move |_, _: &str, table: &str, _| {
        if matches!(
            table,
            "jobs"
                | "job_log_progress"
                | "mixed_steps"
                | "research_decisions"
                | "research_controls"
                | "desktop_study_tasks"
                | "desktop_study_versions"
                | "desktop_study_monitor"
        ) {
            changed.store(true, Ordering::Relaxed);
        }
    }));
    let rolled_back = Arc::clone(&touched);
    conn.rollback_hook(Some(move || rolled_back.store(false, Ordering::Relaxed)));
    let notify = sender.clone();
    conn.commit_hook(Some(move || {
        // Workers read through the same connection mutex after the commit returns.
        if touched.swap(false, Ordering::Relaxed) {
            notify.send_replace(());
        }
        false
    }));
    sender
}

#[derive(Clone, Copy)]
pub(crate) enum Queue {
    Jobs,
    Evidence,
    Mixed,
    Decision,
}

impl Queue {
    async fn delay(self, store: &ChatStore) -> Result<Duration, String> {
        // An overdue row that could not advance gets a short retry. Future
        // retries and leases retain their stored deadlines across restarts.
        let sql = match self {
            Self::Jobs => {
                "SELECT min(next_poll)-unixepoch() FROM jobs j
                WHERE state IN ('starting','running','unknown') OR (state='queued'
                AND operation IN (SELECT operation FROM claimable_jobs)
                AND operation NOT IN (SELECT operation FROM inactive_control_jobs))"
            }
            Self::Evidence => {
                "SELECT min(p.next_poll)-unixepoch() FROM job_log_progress p
                JOIN jobs j ON j.operation=p.operation WHERE p.status<>'complete'
                AND (j.state IN ('running','unknown') OR j.exit_code IS NOT NULL)"
            }
            Self::Mixed => {
                "SELECT min(next_poll)-unixepoch() FROM mixed_steps
                WHERE kind<>'join' AND operation IS NULL AND state IN ('waiting','running')
                AND plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')
                AND (plan_id,ordinal) IN (SELECT plan_id,ordinal FROM eligible_mixed_steps)"
            }
            Self::Decision => {
                "SELECT min(expires)-unixepoch() FROM research_decisions
                WHERE lease IS NOT NULL AND plan_id NOT IN
                (SELECT plan_id FROM research_controls WHERE state<>'active')"
            }
        };
        let seconds: Option<i64> = store
            .run(move |conn| {
                conn.query_row(sql, [], |row| row.get(0))
                    .map_err(|e| e.to_string())
            })
            .await?;
        Ok(Duration::from_secs(
            seconds.unwrap_or(60).clamp(1, 60) as u64
        ))
    }

    pub(crate) async fn wait(self, store: &ChatStore, changes: &mut watch::Receiver<()>) {
        let delay = self.delay(store).await.unwrap_or(Duration::from_secs(2));
        tokio::select! {
            _ = changes.changed() => (),
            _ = tokio::time::sleep(delay) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_workers_wait_for_committed_queue_changes_and_respect_retry_deadlines() {
        let directory = tempfile::tempdir().unwrap();
        let store = ChatStore::new(directory.path().into());
        let mut changes = store.work_changed.subscribe();
        for queue in [Queue::Jobs, Queue::Evidence, Queue::Mixed, Queue::Decision] {
            assert_eq!(queue.delay(&store).await.unwrap(), Duration::from_secs(60));
        }
        store
            .run(|conn| {
                conn.execute_batch(
                    "BEGIN; INSERT INTO job_log_progress(operation) VALUES('temporary'); ROLLBACK;",
                )
                .unwrap();
                conn.execute("UPDATE conversation SET revision=revision+1", [])
                    .unwrap();
                Ok(())
            })
            .await
            .unwrap();
        assert!(!changes.has_changed().unwrap());
        store.run(|conn| {
            conn.execute("INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state,next_poll)
                VALUES('a','r','host','helper','/tmp','disk','f','reason','running',unixepoch()+15)", []).unwrap();
            Ok(())
        }).await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(1),
            Queue::Jobs.wait(&store, &mut changes),
        )
        .await
        .unwrap();
        assert!((1..=15).contains(&Queue::Jobs.delay(&store).await.unwrap().as_secs()));
    }
}
