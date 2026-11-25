//! Confirm cancellation only after every bound operation has a definitive receipt.
use super::{append, db};
use crate::storage::{
    chat::ChatStore,
    jobs::{self, Job},
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

fn finish_if_settled(conn: &Connection, id: &str) -> Result<(), String> {
    let pending:bool=conn.query_row("SELECT EXISTS(
        SELECT 1 FROM mixed_branch_view WHERE plan_id=?1 AND
        (state NOT IN ('succeeded','failed','blocked') OR (state='succeeded' AND exit_code IS NOT 0 AND kind='metrics'))
    )",[id],|r|r.get(0)).map_err(db)?;
    if !pending {
        append(
            conn,
            id,
            "cancelled",
            "cancel_confirmed",
            "所有分支的取消或终态均已确认。",
            None,
        )?;
    }
    Ok(())
}

pub(super) fn request(conn: &Connection, id: &str) -> Result<(), String> {
    // No remote operation exists yet. Fence late preflight results and any local
    // bibliography response by closing the branch and invalidating its lease.
    conn.execute(
        "UPDATE mixed_steps SET state='blocked',lease=NULL,reason='用户取消了该步骤。'
        WHERE plan_id=?1 AND kind<>'join' AND operation IS NULL AND state IN ('waiting','running')",
        [id],
    )
    .map_err(db)?;
    // A queued job has never won the durable dispatch claim. A starting job
    // may already exist remotely, even if the client never received a receipt.
    conn.execute("UPDATE jobs SET state='blocked',detail='用户已取消，作业未启动。',version=version+1
        WHERE state IN ('queued','waiting') AND operation IN (SELECT operation FROM bound_research_jobs WHERE plan_id=?1)",[id]).map_err(db)?;
    conn.execute("UPDATE jobs SET next_poll=0,detail='已请求取消，等待原节点确认。',version=version+1
        WHERE state IN ('starting','running','unknown') AND operation IN (SELECT operation FROM bound_research_jobs WHERE plan_id=?1)",[id]).map_err(db)?;
    finish_if_settled(conn, id)
}

impl ChatStore {
    pub(crate) async fn pending_cancellations(&self) -> Result<Vec<Job>, String> {
        self.run(|mut conn| {
            const DUE: &str = "SELECT j.*,0 AS finding_count FROM parented_jobs j
                JOIN bound_research_jobs b ON b.operation=j.operation AND b.plan_id=j.parent_plan_id
                JOIN research_controls c ON c.plan_id=b.plan_id AND c.state='cancelling'
                WHERE j.state IN ('starting','running','unknown') AND j.next_poll<=unixepoch()
                ORDER BY j.next_poll,j.seq LIMIT 8";
            // Only competing workers with due operations need a write lock.
            if conn
                .query_row(DUE, [], |_| Ok(()))
                .optional()
                .map_err(db)?
                .is_none()
            {
                return Ok(vec![]);
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let mut stmt = tx.prepare(DUE).map_err(db)?;
            let due = stmt
                .query_map([], jobs::read_job)
                .map_err(db)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db)?;
            drop(stmt);
            for job in &due {
                tx.execute(
                    "UPDATE jobs SET next_poll=unixepoch()+30 WHERE operation=?1",
                    [&job.operation],
                )
                .map_err(db)?;
            }
            tx.commit().map_err(db)?;
            Ok(due)
        })
        .await
    }

    pub(crate) async fn cancel_observation(
        &self,
        job: Job,
        outcome: Result<kagent_core::agent::execution::CancelReceipt, String>,
    ) -> Result<(), String> {
        let id = job.parent_plan_id.clone().ok_or("取消回执缺少研究计划。")?;
        let (state, reason, code, output, experiment) = match outcome {
            Ok(receipt) => {
                let code = receipt.exit_code;
                let (state, reason) = match (receipt.state.as_str(), code) {
                    ("succeeded", Some(0)) => ("succeeded", "取消前作业已正常结束。"),
                    ("failed", Some(1..=255)) => ("failed", "取消前作业已失败。"),
                    ("cancelled", None) => (
                        "blocked",
                        "原节点已阻止此操作再次启动，并确认无活动会话。原进程退出码未知。",
                    ),
                    ("cancelled", Some(1..=255)) => ("blocked", "远端已确认该作业停止。"),
                    _ => return Err("取消回执状态与退出码不一致。".into()),
                };
                (
                    Some(state),
                    reason.to_owned(),
                    code,
                    (!receipt.output.is_empty()).then_some(receipt.output),
                    receipt.experiment,
                )
            }
            Err(reason) => (None, format!("取消待确认 · {reason}"), None, None, None),
        };
        let (output, capture) =
            super::super::artifacts::observation(&job, state, code, output, experiment);
        self.run(move |mut conn|{
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            let changed=tx.execute("UPDATE jobs SET state=coalesce(?1,state),detail=?2,exit_code=?3,
                output=coalesce(?4,output),next_poll=unixepoch()+5,version=version+1
                WHERE operation=?5 AND version=?6 AND state IN ('starting','running','unknown')
                  AND EXISTS (SELECT 1 FROM bound_research_jobs b JOIN research_controls c ON c.plan_id=b.plan_id
                    WHERE b.plan_id=?7 AND b.operation=?5 AND b.host=?8 AND b.helper=?9 AND b.workdir=?10 AND b.fingerprint=?11 AND c.state='cancelling')",
                params![state,reason,code,output,job.operation,job.version,id,job.host,job.helper,job.workdir,job.fingerprint]).map_err(db)?;
            if changed==1 && state.is_some() {
                if state==Some("succeeded") && output.is_some() { super::super::artifacts::save(&tx,&job,capture)?; }
                finish_if_settled(&tx,&id)?;
            }
            tx.commit().map_err(db)
        }).await
    }
}
