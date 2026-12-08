use super::chat::ChatStore;
use kagent_core::chat::{ChatTurn, Conversation};
use kagent_core::dispatch::JobKind;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::Serialize;
use std::collections::BTreeMap;

pub struct Binding {
    pub fingerprint: String,
    pub host: String,
    pub helper: String,
    pub reason: String,
}

#[derive(Serialize)]
pub struct TaskSummary {
    pub id: String,
    pub topic: Option<String>,
    pub host_count: usize,
    pub step_count: usize,
    pub operation_count: usize,
    pub workdir: Option<String>,
    pub succeeded: usize,
    pub failed: usize,
    pub uncertain: usize,
}

#[derive(Serialize, Debug)]
pub struct Job {
    #[serde(skip)]
    pub fingerprint: String,
    pub operation: String,
    pub request_id: String,
    pub parent_plan_id: Option<String>,
    pub parent_ordinal: Option<usize>,
    pub step_index: usize,
    pub step_count: usize,
    pub host: String,
    #[serde(skip)]
    pub helper: String,
    pub workdir: String,
    #[serde(serialize_with = "serialize_kind")]
    pub kind: JobKind,
    pub state: String,
    pub reason: String,
    pub detail: String,
    pub output: String,
    pub finding_count: u64,
    pub exit_code: Option<i32>,
    #[serde(skip)]
    pub version: i64,
}

fn serialize_kind<S: serde::Serializer>(kind: &JobKind, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(kind.label())
}

fn db_error(e: rusqlite::Error) -> String {
    format!("访问作业记录失败：{e}")
}

pub(super) fn previous(
    conn: &Connection,
    id: &str,
    question: &str,
) -> Result<Option<ChatTurn>, String> {
    let body: Option<Option<String>> = conn
        .query_row("SELECT turn FROM job_requests WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db_error)?;
    match body {
        None => Ok(None),
        Some(None) => Err("这次请求的对话已清空，如需新任务请重新输入。".into()),
        Some(Some(body)) => {
            let turn: ChatTurn = serde_json::from_str(&body).map_err(|e| e.to_string())?;
            if turn.user != question {
                return Err("同一请求编号不能更改任务内容。".into());
            }
            Ok(Some(turn))
        }
    }
}

pub(super) fn insert_turn(
    conn: &Connection,
    revision: i64,
    conversation: &mut Conversation,
    turn: &ChatTurn,
    id: &str,
) -> Result<(), String> {
    crate::servers::local_console::trace::attach(conversation);
    let saved_turn = conversation.history().last().unwrap_or(turn);
    if conn
        .execute(
            "UPDATE conversation SET revision=revision+1,body=?1 WHERE id=1 AND revision=?2",
            params![
                serde_json::to_string(conversation).map_err(|e| e.to_string())?,
                revision
            ],
        )
        .map_err(db_error)?
        != 1
    {
        return Err("对话已更新，请重新读取后发送。".into());
    }
    conn.execute(
        "INSERT INTO job_requests(id,turn) VALUES (?1,?2)",
        params![
            id,
            serde_json::to_string(saved_turn).map_err(|e| e.to_string())?
        ],
    )
    .map_err(db_error)?;
    Ok(())
}

pub(super) fn read_job(row: &Row<'_>) -> rusqlite::Result<Job> {
    let kind = serde_json::from_str(&row.get::<_, String>("kind")?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Job {
        fingerprint: row.get("fingerprint")?,
        operation: row.get("operation")?,
        request_id: row.get("task_id")?,
        parent_plan_id: row.get("parent_plan_id")?,
        parent_ordinal: row.get("parent_ordinal")?,
        step_index: row.get("step_index")?,
        step_count: row.get("step_count")?,
        host: row.get("host")?,
        helper: row.get("helper")?,
        workdir: row.get("workdir")?,
        kind,
        state: row.get("state")?,
        reason: row.get("reason")?,
        detail: row.get("detail")?,
        output: row.get("output")?,
        finding_count: row.get("finding_count")?,
        exit_code: row.get("exit_code")?,
        version: row.get("version")?,
    })
}

pub(super) fn jobs_for_request(conn: &Connection, id: &str) -> Result<Vec<Job>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT *,0 AS finding_count FROM parented_jobs WHERE task_id=?1 OR parent_plan_id=?1
             ORDER BY coalesce(parent_ordinal,step_index),host",
        )
        .map_err(db_error)?;
    let rows = stmt.query_map([id], read_job).map_err(db_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(db_error)
}

impl ChatStore {
    pub async fn terminal_operations(
        &self,
        host: String,
        helper: String,
    ) -> Result<Vec<String>, String> {
        self.run(move |conn| {
            // Index the retained v5 jobs on first use, including pre-existing installations.
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS jobs_terminal_host ON jobs(host,helper)
                WHERE state IN ('starting','running','unknown') OR exit_code IS NOT NULL",
            )
            .map_err(db_error)?;
            let mut stmt = conn
                .prepare(
                    "SELECT operation FROM jobs WHERE host=?1 AND helper=?2
                 AND (state IN ('starting','running','unknown') OR exit_code IS NOT NULL)
                 ORDER BY rowid DESC LIMIT 8",
                )
                .map_err(db_error)?;
            let rows = stmt
                .query_map(params![host, helper], |r| r.get(0))
                .map_err(db_error)?;
            rows.collect::<rusqlite::Result<_>>().map_err(db_error)
        })
        .await
    }

    pub async fn reject(&self, operation: String, reason: String) -> Result<(), String> {
        self.run(move |conn| {
            // A second observer may have seen no receipt while dispatch was in flight.
            conn.execute(
                "UPDATE jobs SET state='failed', detail=?1, version=version+1
                WHERE operation=?2 AND state IN ('starting','unknown')
                AND operation NOT IN (SELECT operation FROM inactive_control_jobs WHERE state='cancelling')",
                params![reason, operation],
            )
            .map_err(db_error)?;
            Ok(())
        })
        .await
    }
    pub async fn jobs_for_request(&self, id: String) -> Result<Vec<Job>, String> {
        self.run(move |conn| jobs_for_request(&conn, &id)).await
    }
    pub async fn recent_tasks(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<TaskSummary>, String> {
        self.run(move |conn| {
            let mut stmt = conn
                .prepare(include_str!("sql/recent_tasks.sql"))
                .map_err(db_error)?;
            let rows = stmt
                .query_map(
                    params![limit.min(100), i64::try_from(offset).unwrap_or(i64::MAX)],
                    |row| {
                        Ok(TaskSummary {
                            id: row.get("task_id")?,
                            topic: row.get("topic")?,
                            host_count: row.get("host_count")?,
                            step_count: row.get("step_count")?,
                            operation_count: row.get("operation_count")?,
                            workdir: row.get("workdir")?,
                            succeeded: row.get("succeeded")?,
                            failed: row.get("failed")?,
                            uncertain: row.get("uncertain")?,
                        })
                    },
                )
                .map_err(db_error)?;
            rows.collect::<rusqlite::Result<_>>().map_err(db_error)
        })
        .await
    }
    pub async fn contract(&self, id: String) -> Result<Option<(usize, Vec<String>)>, String> {
        self.run(move |conn| {
            let row: Option<(usize, String)> = conn
                .query_row(
                    "SELECT step_count, hosts FROM workflow_contracts WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db_error)?;
            row.map(|(n, hosts)| {
                serde_json::from_str(&hosts)
                    .map(|h| (n, h))
                    .map_err(|e| e.to_string())
            })
            .transpose()
        })
        .await
    }
    pub async fn previous_request(
        &self,
        id: String,
        question: String,
    ) -> Result<Option<ChatTurn>, String> {
        self.run(move |conn| previous(&conn, &id, &question)).await
    }

    /// Queue all host bindings and their conversation reply in one transaction.
    /// The worker can only see them after the conversation revision is accepted.
    #[cfg(test)]
    pub async fn reserve(
        &self,
        revision: i64,
        conversation: Conversation,
        turn: ChatTurn,
        workdir: String,
        steps: Vec<JobKind>,
        bindings: Vec<Binding>,
    ) -> Result<ChatTurn, String> {
        self.reserve_scoped(
            revision,
            conversation,
            turn,
            workdir,
            (steps, bindings),
            None,
        )
        .await
    }

    pub async fn reserve_scoped(
        &self,
        revision: i64,
        mut conversation: Conversation,
        turn: ChatTurn,
        workdir: String,
        (steps, bindings): (Vec<JobKind>, Vec<Binding>),
        project: Option<String>,
    ) -> Result<ChatTurn, String> {
        self.run(move |mut conn| {
            let id = turn.request_id.as_deref().ok_or("缺少任务请求编号")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            if let Some(accepted) = previous(&tx, id, &turn.user)? {
                return Ok(accepted);
            }
            insert_turn(&tx, revision, &mut conversation, &turn, id)?;
            if !bindings.is_empty() {
                if let Some(project) = project.as_deref() {
                    super::workspace_research::bind_task(&tx, id, project, "job")?;
                }
                let hosts = bindings.iter().map(|b| &b.host).collect::<Vec<_>>();
                tx.execute("INSERT INTO workflow_contracts(id,hosts,step_count) VALUES (?1,?2,?3)",
                    params![id,serde_json::to_string(&hosts).map_err(|e| e.to_string())?,steps.len()]).map_err(db_error)?;
                for (index, step) in steps.iter().enumerate() {
                    let ordinal = index + 1;
                    let batch = if index == 0 { id.to_owned() } else { format!("{id}/{ordinal}") };
                    let state = if index == 0 { "queued" } else { "waiting" };
                    let kind = serde_json::to_string(step).map_err(|e| e.to_string())?;
                    tx.execute("INSERT INTO workflow_steps(request_id,ordinal,batch_id) VALUES (?1,?2,?3)",
                        params![id,ordinal,batch]).map_err(db_error)?;
                    for b in &bindings {
                        tx.execute("INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,reason,fingerprint,state)
                            VALUES(lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?7,?8)",
                            params![batch,b.host,b.helper,workdir,kind,b.reason,b.fingerprint,state]).map_err(db_error)?;
                    }
                }
            }
            tx.commit().map_err(db_error)?;
            Ok(turn)
        }).await
    }

    pub async fn active_counts(&self) -> Result<BTreeMap<String, usize>, String> {
        self.run(|conn| {
            let mut stmt = conn.prepare("SELECT host,count(DISTINCT task_id) FROM agent_jobs WHERE state IN ('waiting','queued','starting','running','unknown') GROUP BY host").map_err(db_error)?;
            let counts = stmt.query_map([], |r| Ok((r.get(0)?,r.get(1)?))).map_err(db_error)?
                .collect::<rusqlite::Result<_>>().map_err(db_error)?;
            Ok(counts)
        }).await
    }

    pub async fn jobs(&self, due_only: bool) -> Result<Vec<Job>, String> {
        self.run(move |mut conn| {
            if due_only {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
                tx.execute_batch(include_str!("sql/reconcile_workflows.sql")).map_err(db_error)?;
                tx.commit().map_err(db_error)?;
            }
            let sql = if due_only {
                "SELECT *,0 AS finding_count FROM parented_jobs WHERE state IN ('queued','starting','running','unknown') AND next_poll <= unixepoch()
                 AND (state<>'queued' OR operation IN (SELECT operation FROM claimable_jobs))
                 AND operation NOT IN (SELECT operation FROM inactive_control_jobs c WHERE c.state IN ('cancelling','cancelled') OR parented_jobs.state='queued')
                 ORDER BY next_poll,seq LIMIT 32"
            } else {
                "WITH visible AS (SELECT coalesce(parent_plan_id,task_id) AS visible_id,max(seq) AS newest
                     FROM parented_jobs GROUP BY coalesce(parent_plan_id,task_id)
                     HAVING max(state NOT IN ('failed','succeeded','blocked')) OR max(seq) IN
                        (SELECT rowid FROM jobs ORDER BY rowid DESC LIMIT 48))
                 SELECT j.*, (SELECT count(*) FROM job_findings f WHERE f.operation=j.operation)
                    + coalesce((SELECT dropped FROM job_log_progress p WHERE p.operation=j.operation),0)
                    AS finding_count FROM visible JOIN parented_jobs j ON visible_id=coalesce(j.parent_plan_id,j.task_id)
                 ORDER BY newest DESC,coalesce(parent_ordinal,step_index),host"
            };
            let mut stmt = conn.prepare(sql).map_err(db_error)?;
            let jobs = stmt.query_map([],read_job).map_err(db_error)?.collect::<rusqlite::Result<_>>().map_err(db_error)?;
            Ok(jobs)
        }).await
    }

    pub async fn claim(&self, operation: String) -> Result<bool, String> {
        self.run(move |conn| {
            Ok(conn
                .execute(
                    "UPDATE jobs SET state='starting',version=version+1,next_poll=unixepoch()+2
             WHERE operation=?1 AND operation IN (SELECT operation FROM claimable_jobs)
             AND operation NOT IN (SELECT operation FROM inactive_control_jobs)",
                    [operation],
                )
                .map_err(db_error)?
                == 1)
        })
        .await
    }

    pub async fn observed(
        &self,
        job: Job,
        state: String,
        detail: String,
        output: Option<String>,
        code: Option<i32>,
    ) -> Result<(), String> {
        self.record_observation(job, state, detail, output, code, None)
            .await
    }

    pub async fn record_observation(
        &self,
        job: Job,
        state: String,
        detail: String,
        output: Option<String>,
        code: Option<i32>,
        experiment: Option<kagent_core::agent::execution::MetricArtifactReceipt>,
    ) -> Result<(), String> {
        let (output, capture) =
            super::artifacts::observation(&job, Some(&state), code, output, experiment);
        self.run(move |mut conn| {
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            let delay = if state == "unknown" { 30 } else { 2 };
            let changed=tx.execute(
                "UPDATE jobs SET state=?1,detail=?2,output=COALESCE(?3,output),exit_code=?4,
                version=version+1,next_poll=unixepoch()+?5 WHERE operation=?6 AND version=?7
                AND state IN ('starting','running','unknown')
                AND operation NOT IN (SELECT operation FROM inactive_control_jobs WHERE state='cancelling')",
                params![
                    state,
                    detail,
                    output,
                    code,
                    delay,
                    job.operation,
                    job.version
                ],
            )
            .map_err(db_error)?;
            if changed==1 && state=="succeeded" && code==Some(0) && output.is_some() {
                super::artifacts::save(&tx,&job,capture)?;
            }
            tx.commit().map_err(db_error)
        })
        .await
    }
}

#[cfg(test)]
mod workflow_tests;
#[cfg(test)]
mod tests {
    use super::*;

    fn bind(name: &str) -> Binding {
        Binding {
            host: name.into(),
            helper: "remote/kagent_tmux.py".into(),
            reason: "sample".into(),
            fingerprint: "0".repeat(64),
        }
    }

    #[tokio::test]
    async fn retry_and_restart_preserve_the_bindings_and_claim_each_operation_once() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(tmp.path().into());
        let (revision, mut convo) = store.load().await.unwrap();
        let turn = convo.record_assignment("r", "运行巡检", "两台".into(), &[], &BTreeMap::new());
        let save = |bindings| {
            store.reserve(
                revision,
                convo.clone(),
                turn.clone(),
                "/work".into(),
                vec![JobKind::Directory],
                bindings,
            )
        };
        // A later insert fails in the same batch; the earlier host must not launch.
        assert!(save(vec![bind("a"), bind("a")]).await.is_err());
        assert!(store.jobs(true).await.unwrap().is_empty());
        assert_eq!(store.load().await.unwrap().0, revision);
        save(vec![bind("a"), bind("b")]).await.unwrap();
        save(vec![bind("c")]).await.unwrap();
        let restored = ChatStore::new(tmp.path().into());
        let mut jobs = restored.jobs(false).await.unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(
            restored
                .active_counts()
                .await
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        let mut job = jobs.pop().unwrap();
        assert!(store.claim(job.operation.clone()).await.unwrap());
        assert!(!restored.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        store
            .observed(
                job,
                "succeeded".into(),
                String::new(),
                Some("done".into()),
                Some(0),
            )
            .await
            .unwrap();
        assert!(restored
            .previous_request("r".into(), "different".into())
            .await
            .is_err());
        restored.clear().await.unwrap();
        let surviving = store.jobs(false).await.unwrap();
        assert_eq!(surviving.len(), 2);
        assert_eq!(
            surviving.iter().filter(|j| j.state == "succeeded").count(),
            1
        );
        assert!(save(vec![bind("a")]).await.is_err());
        assert!(store.load().await.unwrap().1.history().is_empty());
    }
}
