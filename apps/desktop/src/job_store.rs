use crate::chat_store::ChatStore;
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

#[derive(Serialize, Debug)]
pub struct Job {
    #[serde(skip)]
    pub fingerprint: String,
    pub operation: String,
    pub request_id: String,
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

fn previous(conn: &Connection, id: &str, question: &str) -> Result<Option<ChatTurn>, String> {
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

fn read_job(row: &Row<'_>) -> rusqlite::Result<Job> {
    let kind = serde_json::from_str(&row.get::<_, String>("kind")?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Job {
        fingerprint: row.get("fingerprint")?,
        operation: row.get("operation")?,
        request_id: row.get("request_id")?,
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

impl ChatStore {
    pub async fn reject(&self, operation: String, reason: String) -> Result<(), String> {
        self.run(move |conn| {
            // A second observer may have seen no receipt while dispatch was in flight.
            conn.execute(
                "UPDATE jobs SET state='failed', detail=?1, version=version+1
                WHERE operation=?2 AND state IN ('starting','unknown')",
                params![reason, operation],
            )
            .map_err(db_error)?;
            Ok(())
        })
        .await
    }
    pub async fn jobs_for_request(&self, id: String) -> Result<Vec<Job>, String> {
        self.run(move |conn| {
            let mut stmt = conn
                .prepare("SELECT *,0 AS finding_count FROM jobs WHERE request_id=?1 ORDER BY host")
                .map_err(db_error)?;
            let jobs = stmt
                .query_map([id], read_job)
                .map_err(db_error)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db_error)?;
            Ok(jobs)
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
    pub async fn reserve(
        &self,
        revision: i64,
        conversation: Conversation,
        turn: ChatTurn,
        workdir: String,
        kind: JobKind,
        bindings: Vec<Binding>,
    ) -> Result<ChatTurn, String> {
        self.run(move |mut conn| {
            let id = turn.request_id.as_deref().ok_or("缺少任务请求编号")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            if let Some(accepted) = previous(&tx, id, &turn.user)? {
                return Ok(accepted);
            }
            if tx.execute("UPDATE conversation SET revision=revision+1,body=?1 WHERE id=1 AND revision=?2",
                params![serde_json::to_string(&conversation).map_err(|e| e.to_string())?, revision]).map_err(db_error)? != 1 {
                return Err("对话已更新，请重新读取后发送。".into());
            }
            tx.execute("INSERT INTO job_requests(id,turn) VALUES (?1,?2)",
                params![id,serde_json::to_string(&turn).map_err(|e| e.to_string())?]).map_err(db_error)?;
            let kind = serde_json::to_string(&kind).map_err(|e| e.to_string())?;
            for b in bindings {
                tx.execute("INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,reason,fingerprint)
                    VALUES(lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?7)",
                    params![id,b.host,b.helper,workdir,kind,b.reason,b.fingerprint]).map_err(db_error)?;
            }
            tx.commit().map_err(db_error)?;
            Ok(turn)
        }).await
    }

    pub async fn active_counts(&self) -> Result<BTreeMap<String, usize>, String> {
        self.run(|conn| {
            let mut stmt = conn.prepare("SELECT host,count(*) FROM jobs WHERE state NOT IN ('failed','succeeded') GROUP BY host").map_err(db_error)?;
            let counts = stmt.query_map([], |r| Ok((r.get(0)?,r.get(1)?))).map_err(db_error)?
                .collect::<rusqlite::Result<_>>().map_err(db_error)?;
            Ok(counts)
        }).await
    }

    pub async fn jobs(&self, due_only: bool) -> Result<Vec<Job>, String> {
        self.run(move |conn| {
            let sql = if due_only {
                "SELECT *,0 AS finding_count FROM jobs WHERE state NOT IN ('failed','succeeded') AND next_poll <= unixepoch()
                 ORDER BY next_poll,rowid LIMIT 32"
            } else {
                "SELECT jobs.*, (SELECT count(*) FROM job_findings f WHERE f.operation=jobs.operation)
                    + coalesce((SELECT dropped FROM job_log_progress p WHERE p.operation=jobs.operation),0)
                    AS finding_count FROM jobs WHERE state NOT IN ('failed','succeeded') OR rowid IN
                 (SELECT rowid FROM jobs WHERE state IN ('failed','succeeded') ORDER BY rowid DESC LIMIT 48)
                 ORDER BY rowid DESC"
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
             WHERE operation=?1 AND state='queued'",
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
        self.run(move |conn| {
            let delay = if state == "unknown" { 30 } else { 2 };
            conn.execute(
                "UPDATE jobs SET state=?1,detail=?2,output=COALESCE(?3,output),exit_code=?4,
                version=version+1,next_poll=unixepoch()+?5 WHERE operation=?6 AND version=?7
                AND state NOT IN ('queued','failed','succeeded')",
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
            Ok(())
        })
        .await
    }
}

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
                JobKind::Directory,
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
        assert_eq!(store.jobs(false).await.unwrap().len(), 1);
        assert!(save(vec![bind("a")]).await.is_err());
        assert!(store.load().await.unwrap().1.history().is_empty());
    }
}
