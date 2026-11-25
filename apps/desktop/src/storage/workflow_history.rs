use super::{
    chat::ChatStore,
    jobs::{self, Job},
};
use kagent_core::agent::replay::{replay_workflow, WorkflowEvent, WorkflowReplay};
use kagent_core::agent::workflow::WorkflowPhase;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

pub(crate) struct WorkflowHistory {
    pub steps: usize,
    pub hosts: Vec<String>,
    pub events: Vec<WorkflowEvent>,
    jobs: Vec<JobState>,
}

struct JobState {
    operation: String,
    step: usize,
    host: String,
    workdir: String,
    state: String,
    version: i64,
    exit_code: Option<i32>,
}

impl WorkflowHistory {
    pub(crate) fn replay(&self, task_id: &str) -> WorkflowReplay {
        let hosts: Vec<_> = self.hosts.iter().map(String::as_str).collect();
        let mut replay = replay_workflow(task_id, self.steps, &hosts, &self.events);
        if replay.issue.is_none() {
            replay.issue = self.compare_jobs(&replay.operations);
            if replay.issue.is_some() {
                replay.assessment.phase = WorkflowPhase::Unknown;
            }
        }
        replay
    }

    fn compare_jobs(&self, operations: &[WorkflowEvent]) -> Option<String> {
        if operations.len() != self.jobs.len() {
            return Some("事件回放的操作数与当前作业账本不一致。".into());
        }
        // Both snapshots are ordered by (step, host).
        for (event, job) in operations.iter().zip(&self.jobs) {
            if event.operation != job.operation
                || event.step_index != job.step
                || event.host != job.host
                || event.workdir != job.workdir
            {
                return Some(format!(
                    "操作 {} 的步骤、主机或目录绑定与作业账本不一致。",
                    event.operation
                ));
            }
            if event.state != job.state || event.exit_code != job.exit_code {
                return Some(format!(
                    "操作 {} 的最后事件与作业账本的状态或退出码不一致。",
                    event.operation
                ));
            }
            if event.version > job.version {
                return Some(format!(
                    "操作 {} 的作业版本早于最后事件的版本。",
                    event.operation
                ));
            }
        }
        None
    }
}

fn db_error(e: rusqlite::Error) -> String {
    format!("访问任务回放失败：{e}")
}

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    fn installed(conn: &Connection) -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workflow_events')",
            [],
            |r| r.get(0),
        )
    }
    if installed(conn).map_err(db_error)? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    if !installed(&tx).map_err(db_error)? {
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        if version != 5 {
            return Err(format!(
                "数据库版本已变更为 {version}，请重新打开桌面工作台。"
            ));
        }
        tx.execute_batch(include_str!("sql/workflow_events.sql"))
            .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}

fn read_history(conn: &Connection, id: &str) -> Result<Option<WorkflowHistory>, String> {
    let contract: Option<(usize, String)> = conn
        .query_row(
            "SELECT step_count,hosts FROM workflow_contracts WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT seq,operation,step_index,host,workdir,version,state,exit_code,origin,timestamp
                 FROM workflow_events WHERE task_id=?1 ORDER BY seq",
        )
        .map_err(db_error)?;
    let events = stmt
        .query_map([id], |r| {
            Ok(WorkflowEvent {
                seq: r.get(0)?,
                task_id: id.to_owned(),
                operation: r.get(1)?,
                step_index: r.get(2)?,
                host: r.get(3)?,
                workdir: r.get(4)?,
                version: r.get(5)?,
                state: r.get(6)?,
                exit_code: r.get(7)?,
                origin: r.get(8)?,
                timestamp: r.get(9)?,
            })
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    let mut stmt = conn
        .prepare(
            "SELECT operation,step_index,host,workdir,state,version,exit_code
         FROM agent_jobs WHERE task_id=?1 ORDER BY step_index,host",
        )
        .map_err(db_error)?;
    let jobs = stmt
        .query_map([id], |r| {
            Ok(JobState {
                operation: r.get(0)?,
                step: r.get(1)?,
                host: r.get(2)?,
                workdir: r.get(3)?,
                state: r.get(4)?,
                version: r.get(5)?,
                exit_code: r.get(6)?,
            })
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    let (steps, hosts) = match contract {
        Some((steps, json)) => (
            steps,
            serde_json::from_str(&json).map_err(|_| "任务合同中的主机列表无效。".to_string())?,
        ),
        None => {
            // Pre-contract jobs were a single step with one operation per host.
            if jobs.is_empty() && events.is_empty() {
                return Ok(None);
            }
            (1, jobs.iter().map(|job| job.host.clone()).collect())
        }
    };
    Ok(Some(WorkflowHistory {
        steps,
        hosts,
        events,
        jobs,
    }))
}

impl ChatStore {
    pub(crate) async fn workflow_history(
        &self,
        id: String,
    ) -> Result<Option<WorkflowHistory>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db_error)?;
            read_history(&tx, &id)
        })
        .await
    }

    pub(crate) async fn workflow_receipts(
        &self,
        id: String,
    ) -> Result<Option<(WorkflowHistory, Vec<Job>)>, String> {
        self.run(move |mut conn| {
            // The latest receipt may change while its stdout and event history are being read.
            let tx = conn.transaction().map_err(db_error)?;
            let Some(history) = read_history(&tx, &id)? else {
                return Ok(None);
            };
            Ok(Some((history, jobs::jobs_for_request(&tx, &id)?)))
        })
        .await
    }
}
