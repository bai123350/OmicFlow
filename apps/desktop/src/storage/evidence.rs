//! Read-only observation of jobs previously bound by the dispatcher.
use super::chat::ChatStore;
use crate::servers::ssh;
use crate::storage::workers::Queue;
use kagent_core::evidence::{scan_page, Finding, OutputPage, StreamCursor};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use tokio::task::JoinSet;

#[derive(Serialize)]
pub struct JobEvidence {
    pub status: String,
    pub detail: String,
    pub findings: Vec<Finding>,
    pub dropped: u64,
}

struct LogReader {
    operation: String,
    host: String,
    helper: String,
    version: i64,
    stdout: StreamCursor,
    stderr: StreamCursor,
}

fn db_error(e: rusqlite::Error) -> String {
    format!("访问作业日志索引失败：{e}")
}

fn cursor_json(cursor: &StreamCursor) -> Result<String, String> {
    serde_json::to_string(cursor).map_err(|e| e.to_string())
}

/// Read only from the caller's snapshot so evidence and the report share a revision.
pub(super) fn read_cached(
    conn: &rusqlite::Connection,
    operation: &str,
) -> Result<JobEvidence, String> {
    let (state, code, reason): (String, Option<i32>, String) = conn
        .query_row(
            "SELECT state,exit_code,detail FROM jobs WHERE operation=?1",
            [operation],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("作业不存在，或其记录已清空。")?;
    let (status, detail, dropped) = conn
        .query_row(
            "SELECT status,detail,dropped FROM job_log_progress WHERE operation=?1",
            [operation],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(db_error)?
        .unwrap_or_else(|| ("pending".into(), String::new(), 0));
    let findings = {
        let mut stmt = conn
            .prepare(
                "SELECT stream,start_offset,end_offset,kind,excerpt
                    FROM job_findings WHERE operation=?1 ORDER BY id",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([&operation], |row| {
                Ok(Finding {
                    stream: row.get(0)?,
                    offset: row.get(1)?,
                    end: row.get(2)?,
                    kind: row.get(3)?,
                    text: row.get(4)?,
                })
            })
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?
    };

    if matches!(state.as_str(), "blocked" | "failed") && code.is_none() && findings.is_empty() {
        return Ok(JobEvidence {
            status: "unavailable".into(),
            detail: reason,
            dropped,
            findings,
        });
    }
    Ok(JobEvidence {
        status,
        detail,
        dropped,
        findings,
    })
}

impl ChatStore {
    pub async fn job_evidence(&self, operation: String) -> Result<JobEvidence, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            tx.execute(
                "INSERT OR IGNORE INTO job_log_progress(operation)
                        SELECT operation FROM jobs WHERE operation=?1",
                [&operation],
            )
            .map_err(db_error)?;
            let evidence = read_cached(&tx, &operation)?;
            tx.commit().map_err(db_error)?;
            Ok(evidence)
        })
        .await
    }

    async fn claim_log_readers(&self, slots: usize) -> Result<Vec<LogReader>, String> {
        self.run(move |mut conn| {
            const DUE: &str =
                "SELECT p.operation,j.host,j.helper,p.version,p.stdout_cursor,p.stderr_cursor
                    FROM job_log_progress p JOIN jobs j ON j.operation=p.operation
                    WHERE p.status<>'complete' AND p.next_poll<=unixepoch()
                    AND (j.state IN ('running','unknown') OR j.exit_code IS NOT NULL)
                    ORDER BY p.next_poll,p.rowid LIMIT ?1";
            if conn
                .query_row(DUE, [slots], |_| Ok(()))
                .optional()
                .map_err(db_error)?
                .is_none()
            {
                return Ok(Vec::new());
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let mut readers = Vec::new();
            let mut damaged = Vec::new();
            {
                let mut stmt = tx.prepare(DUE).map_err(db_error)?;
                let mut rows = stmt.query([slots]).map_err(db_error)?;
                while let Some(row) = rows.next().map_err(db_error)? {
                    let cursor = |index| -> Result<StreamCursor, String> {
                        let saved: String = row.get(index).map_err(db_error)?;
                        let parsed: StreamCursor = serde_json::from_str(&saved)
                            .map_err(|e| format!("无法读取已保存的日志位置：{e}"))?;
                        parsed.validate()?;
                        Ok(parsed)
                    };
                    let operation: String = row.get(0).map_err(db_error)?;
                    match (cursor(4), cursor(5)) {
                        (Ok(stdout), Ok(stderr)) => readers.push(LogReader {
                            operation,
                            host: row.get(1).map_err(db_error)?,
                            helper: row.get(2).map_err(db_error)?,
                            version: row.get(3).map_err(db_error)?,
                            stdout,
                            stderr,
                        }),
                        (Err(reason), _) | (_, Err(reason)) => damaged.push((operation, reason)),
                    }
                }
            }
            for (operation, reason) in damaged {
                tx.execute(
                    "UPDATE job_log_progress SET status='unavailable',detail=?1,
                    version=version+1,next_poll=unixepoch()+300 WHERE operation=?2",
                    params![reason, operation],
                )
                .map_err(db_error)?;
            }
            for reader in &readers {
                // SSH reads time out in 12 seconds. A crash leaves only a short lease.
                tx.execute(
                    "UPDATE job_log_progress SET next_poll=unixepoch()+20 WHERE operation=?1",
                    [&reader.operation],
                )
                .map_err(db_error)?;
            }
            tx.commit().map_err(db_error)?;
            Ok(readers)
        })
        .await
    }

    async fn log_error(
        &self,
        operation: String,
        version: i64,
        detail: String,
    ) -> Result<(), String> {
        self.run(move |conn| {
            conn.execute(
                "UPDATE job_log_progress SET status='unavailable',detail=?1,version=version+1,
                next_poll=unixepoch()+min(300,5*(1 << min(failures,6))),failures=failures+1
                WHERE operation=?2 AND version=?3",
                params![detail, operation, version],
            )
            .map_err(db_error)?;
            Ok(())
        })
        .await
    }

    async fn save_page(&self, mut reader: LogReader, page: OutputPage) -> Result<(), String> {
        let findings = match scan_page(
            &reader.operation,
            &page,
            &mut reader.stdout,
            &mut reader.stderr,
        ) {
            Ok(findings) => findings,
            Err(reason) => {
                return self
                    .log_error(reader.operation, reader.version, reason)
                    .await
            }
        };
        let backlog =
            reader.stdout.offset < page.stdout.end || reader.stderr.offset < page.stderr.end;
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            let changed = tx.execute("UPDATE job_log_progress SET stdout_cursor=?1,stderr_cursor=?2,
                status=?3,detail='',version=version+1,next_poll=unixepoch()+?4,failures=0
                WHERE operation=?5 AND version=?6",
                params![cursor_json(&reader.stdout)?,cursor_json(&reader.stderr)?,
                    if page.complete {"complete"} else {"tracking"}, if backlog {0} else {2},
                    reader.operation,reader.version]).map_err(db_error)?;
            if changed == 0 {
                // The job was cleared, or another reader already committed this page.
                return Ok(());
            }
            if !findings.is_empty() {
                {
                    let mut put = tx.prepare("INSERT INTO job_findings(operation,stream,start_offset,end_offset,kind,excerpt)
                        VALUES (?1,?2,?3,?4,?5,?6)").map_err(db_error)?;
                    for f in findings {
                        put.execute(params![reader.operation,f.stream,f.offset,f.end,f.kind,f.text]).map_err(db_error)?;
                    }
                }
                let removed = tx.execute("WITH ranked AS MATERIALIZED (
                    SELECT id,kind,row_number() OVER(ORDER BY id) AS head,
                        row_number() OVER(ORDER BY id DESC) AS tail FROM job_findings WHERE operation=?1
                ), keep_middle AS (
                    SELECT id FROM ranked WHERE head>32 AND tail>32
                    ORDER BY CASE kind WHEN 'error' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END,id LIMIT 64
                )
                DELETE FROM job_findings WHERE operation=?1 AND id IN
                    (SELECT id FROM ranked WHERE head>32 AND tail>32) AND id NOT IN
                    (SELECT id FROM keep_middle)",
                    [&reader.operation]).map_err(db_error)?;
                if removed > 0 {
                    tx.execute("UPDATE job_log_progress SET dropped=dropped+?1 WHERE operation=?2",
                        params![removed,reader.operation]).map_err(db_error)?;
                }
            }
            tx.commit().map_err(db_error)
        }).await
    }
}

async fn collect(store: ChatStore, reader: LogReader) -> Result<(), String> {
    match ssh::job_events(
        &reader.host,
        &reader.helper,
        &reader.operation,
        reader.stdout.offset,
        reader.stderr.offset,
    )
    .await
    {
        Ok(page) => store.save_page(reader, page).await,
        Err(reason) => {
            store
                .log_error(reader.operation, reader.version, reason)
                .await
        }
    }
}

pub async fn run(store: ChatStore) {
    const SLOTS: usize = 4;
    let mut collecting = JoinSet::new();
    let mut changed = store.work_changed.subscribe();
    loop {
        changed.borrow_and_update();
        if collecting.len() < SLOTS {
            match store.claim_log_readers(SLOTS - collecting.len()).await {
                Ok(readers) => {
                    for reader in readers {
                        collecting.spawn(collect(store.clone(), reader));
                    }
                }
                Err(e) => eprintln!("读取作业日志队列失败：{e}"),
            }
        }
        tokio::select! {
            Some(result) = collecting.join_next(), if !collecting.is_empty() => match result {
                Ok(Ok(())) => (),
                Ok(Err(e)) => eprintln!("保存作业日志失败：{e}"),
                Err(e) => eprintln!("作业日志观察中断：{e}"),
            },
            _ = Queue::Evidence.wait(&store, &mut changed) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kagent_core::evidence::OutputSlice;

    async fn add_job(store: &ChatStore, op: &'static str) {
        store
            .run(move |conn| {
                conn.execute(
                    "INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,
                fingerprint,reason,state,exit_code) VALUES (?1,?1,'test-host','helper','/work',
                '\"directory\"','test-binding','test','failed',7)",
                    [op],
                )
                .map_err(db_error)?;
                Ok(())
            })
            .await
            .unwrap();
    }

    fn page(op: &str, offset: u64, lines: usize, complete: bool) -> OutputPage {
        OutputPage {
            operation_id: op.into(),
            stdout: OutputSlice {
                offset: 0,
                data: String::new(),
                end: 0,
            },
            stderr: OutputSlice {
                offset,
                data: "ZXJyb3IK".repeat(lines),
                end: offset + 6 * lines as u64,
            },
            complete,
        }
    }

    async fn due_now(store: &ChatStore) -> LogReader {
        store
            .run(|conn| {
                conn.execute("UPDATE job_log_progress SET next_poll=0", [])
                    .map_err(db_error)?;
                Ok(())
            })
            .await
            .unwrap();
        store.claim_log_readers(1).await.unwrap().pop().unwrap()
    }

    #[tokio::test]
    async fn idle_workers_can_scan_while_another_process_holds_the_write_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        let writer = rusqlite::Connection::open(dir.path().join("conversation.sqlite3")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(store.jobs(true).await.unwrap().is_empty());
        assert!(store.claim_log_readers(4).await.unwrap().is_empty());
        assert!(store.pending_cancellations().await.unwrap().is_empty());
        assert!(store.decision_claim().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn resume_keeps_early_errors_and_stale_or_deleted_readers_cannot_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        add_job(&store, "op1").await;
        let original = due_now(&store).await;
        let late = due_now(&store).await;
        store
            .save_page(original, page("op1", 0, 135, false))
            .await
            .unwrap();
        store
            .save_page(late, page("op1", 0, 1, true))
            .await
            .unwrap();
        let restarted = ChatStore::new(dir.path().into());
        let resumed = due_now(&restarted).await;
        assert_eq!(resumed.stderr.offset, 810);
        let forgotten = due_now(&restarted).await;
        restarted
            .save_page(resumed, page("op1", 810, 1, true))
            .await
            .unwrap();
        let evidence = restarted.job_evidence("op1".into()).await.unwrap();
        assert_eq!(evidence.status, "complete");
        assert_eq!(evidence.findings.len(), 128);
        assert_eq!(evidence.dropped, 8);
        assert_eq!(restarted.jobs(false).await.unwrap()[0].finding_count, 136);
        assert_eq!(evidence.findings[95].offset, 95 * 6);
        assert_eq!(evidence.findings[96].offset, 104 * 6);
        assert_eq!(evidence.findings[127].end, 816);
        assert!(restarted.claim_log_readers(1).await.unwrap().is_empty());
        restarted.clear().await.unwrap();
        restarted
            .save_page(forgotten, page("op1", 810, 1, true))
            .await
            .unwrap();
        assert!(restarted.job_evidence("op1".into()).await.is_err());
        restarted
            .run(|conn| {
                for sql in [
                    "SELECT count(*) FROM job_findings",
                    "SELECT count(*) FROM job_log_progress",
                ] {
                    let n: i64 = conn.query_row(sql, [], |r| r.get(0)).map_err(db_error)?;
                    assert_eq!(n, 0);
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_damaged_checkpoint_does_not_block_other_jobs_and_middle_error_survives_noise() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        add_job(&store, "broken").await;
        add_job(&store, "healthy").await;
        store
            .run(|conn| {
                conn.execute(
                    "UPDATE job_log_progress SET stdout_cursor='{' WHERE operation='broken'",
                    [],
                )
                .map_err(db_error)?;
                Ok(())
            })
            .await
            .unwrap();
        let mut readers = store.claim_log_readers(4).await.unwrap();
        assert_eq!(readers.len(), 1);
        let reader = readers.pop().unwrap();
        assert_eq!(reader.operation, "healthy");
        assert_eq!(
            store.job_evidence("broken".into()).await.unwrap().status,
            "unavailable"
        );
        let mut mixed = page("healthy", 0, 201, true);
        // "hello\n" and "error\n" both occupy six bytes, independently base64 aligned.
        mixed.stderr.data = [
            "aGVsbG8K".repeat(100),
            "ZXJyb3IK".into(),
            "aGVsbG8K".repeat(100),
        ]
        .concat();
        store.save_page(reader, mixed).await.unwrap();
        let evidence = store.job_evidence("healthy".into()).await.unwrap();
        assert_eq!(evidence.findings.len(), 128);
        assert_eq!(evidence.dropped, 73);
        assert!(evidence
            .findings
            .iter()
            .any(|f| f.offset == 600 && f.kind == "error"));
    }

    #[tokio::test]
    async fn unavailable_keeps_evidence_and_migration_enrolls_finished_jobs_on_demand() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().into());
        add_job(&store, "old").await;
        // v0 contained the job and receipt but no evidence schema.
        store
            .run(|conn| {
                conn.execute_batch(
                    "DROP TRIGGER job_log_enroll; DROP TRIGGER job_log_forget;
            DROP TABLE job_log_progress; DROP TABLE job_findings; PRAGMA user_version=0;",
                )
                .map_err(db_error)
            })
            .await
            .unwrap();
        let store = ChatStore::new(dir.path().into());
        assert!(store.claim_log_readers(1).await.unwrap().is_empty());
        assert_eq!(
            store.job_evidence("old".into()).await.unwrap().status,
            "pending"
        );
        let reader = due_now(&store).await;
        store
            .save_page(reader, page("old", 0, 1, false))
            .await
            .unwrap();
        let reader = due_now(&store).await;
        // A returned page from a different job cannot supersede valid observations.
        store
            .save_page(reader, page("other", 6, 1, true))
            .await
            .unwrap();
        let evidence = store.job_evidence("old".into()).await.unwrap();
        assert_eq!(evidence.status, "unavailable");
        assert_eq!(evidence.findings.len(), 1);
        let retry = due_now(&store).await;
        assert_eq!(retry.stderr.offset, 6);
        store
            .save_page(retry, page("old", 6, 1, true))
            .await
            .unwrap();
        assert_eq!(
            store
                .job_evidence("old".into())
                .await
                .unwrap()
                .findings
                .len(),
            2
        );
    }
}
