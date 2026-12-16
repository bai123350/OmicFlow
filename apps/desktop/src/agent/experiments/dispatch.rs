//! A lease belongs to a committed launch intent, never to a view or status read.
use super::{catalog::db, observe, records, run_packet, transport, ChatStore, Run};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use std::time::Duration;

#[cfg(test)]
mod tests;

struct Lease {
    run: Run,
    token: String,
    attempted: bool,
    explicit: bool,
}

// An explicit request and the recovery loop share one SQLite arbitration point.
// No SQL transaction is held across a network call.
async fn claim(store: &ChatStore, requested: Option<Run>) -> Result<Option<Lease>, String> {
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let explicit = requested.is_some();
            let (project, session, id) =
                if let Some(run) = requested {
                    // A user can explicitly retry an older reservation. Its remote
                    // status must be reconciled before considering a launch.
                    tx.execute(
                        "INSERT OR IGNORE INTO desktop_experiment_dispatch(run_id,attempted)
                 SELECT run_id,1 FROM desktop_experiment_runs WHERE run_id=?1
                 AND project=?2 AND session_id=?3 AND receipt IS NULL",
                        params![run.run_id, run.project, run.session_id],
                    )
                    .map_err(db)?;
                    (run.project, run.session_id, run.run_id)
                } else {
                    let due = tx.query_row(
                "SELECT r.project,r.session_id,r.run_id FROM desktop_experiment_dispatch d
                 JOIN desktop_experiment_runs r USING(run_id)
                 WHERE d.due<=unixepoch() AND d.lease_until<=unixepoch()
                 ORDER BY d.due,d.rowid LIMIT 1", [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional().map_err(db)?;
                    let Some(key) = due else { return Ok(None) };
                    key
                };
            let token = uuid::Uuid::new_v4().to_string();
            let attempted = tx
                .query_row(
                    "UPDATE desktop_experiment_dispatch SET lease=?2,lease_until=unixepoch()+60
             WHERE run_id=?1 AND lease_until<=unixepoch() RETURNING attempted",
                    params![id, token],
                    |r| r.get::<_, bool>(0),
                )
                .optional()
                .map_err(db)?;
            let Some(attempted) = attempted else {
                return Ok(None);
            };
            let run = records::lookup(&tx, &project, session, &id)?.ok_or("实验登记不存在。")?;
            if run.run_id != id || run.project != project || run.session_id != session {
                return Err("实验登记与任务范围不匹配。".into());
            }
            tx.commit().map_err(db)?;
            Ok(Some(Lease {
                run,
                token,
                attempted,
                explicit,
            }))
        })
        .await
}

async fn deliver(store: &ChatStore, lease: &Lease) -> Result<Run, String> {
    let run = &lease.run;
    if run.receipt.is_some() || lease.attempted || run.replication_id.is_some() || !lease.explicit {
        let observed = observe(store, run.clone()).await?;
        // After an ambiguous handoff the automatic worker only observes the
        // original ID. Missing results do not prove the script never started.
        if observed.receipt.is_some() || (lease.attempted && !lease.explicit) {
            return Ok(observed);
        }
    }
    let packet = run_packet(run)?;
    let id = run.run_id.clone();
    let token = lease.token.clone();
    let authorized = store
        .run(move |conn| {
            conn.execute(
                "UPDATE desktop_experiment_dispatch SET attempted=1
             WHERE run_id=?1 AND lease=?2 AND lease_until>unixepoch()
             AND EXISTS(SELECT 1 FROM desktop_experiment_runs WHERE run_id=?1 AND receipt IS NULL)",
                params![id, token],
            )
            .map_err(db)
        })
        .await?;
    if authorized == 0 {
        return records::get(store, &run.project, run.session_id, &run.run_id).await;
    }
    let value = transport::call(&run.recipe.host, &run.helper, "start", packet)
        .await
        .map_err(|e| {
            format!(
                "实验 {} 尚未取得远端回执。可刷新同一运行以核对。\n{e}",
                run.run_id
            )
        })?;
    let receipt = transport::validated_receipt(run, value)?;
    records::update(store, run, receipt).await
}

async fn execute(store: &ChatStore, lease: Lease) -> Result<Run, String> {
    let result = deliver(store, &lease).await;
    let delay = if result.as_ref().is_ok_and(|run| run.receipt.is_some()) {
        10
    } else {
        60
    };
    store
        .run(move |conn| {
            conn.execute(
                "UPDATE desktop_experiment_dispatch SET lease=NULL,lease_until=0,due=unixepoch()+?3
             WHERE run_id=?1 AND lease=?2",
                params![lease.run.run_id, lease.token, delay],
            )
            .map_err(db)?;
            Ok(())
        })
        .await?;
    result
}

pub(super) async fn submit(store: &ChatStore, run: Run) -> Result<Run, String> {
    if run.receipt.is_some() {
        return observe(store, run).await;
    }
    match claim(store, Some(run.clone())).await? {
        Some(lease) => execute(store, lease).await,
        None => observe(store, run).await,
    }
}

pub(crate) async fn run_worker(store: ChatStore) {
    if let Err(e) = store.run(|conn| records::initialize(&conn)).await {
        eprintln!("初始化实验同步失败：{e}");
        return;
    }
    loop {
        match claim(&store, None).await {
            Ok(Some(lease)) => {
                // A failed remote read is retried on the same ID after backoff.
                let _ = execute(&store, lease).await;
                continue;
            }
            Err(e) => eprintln!("读取实验队列失败：{e}"),
            Ok(None) => {}
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
