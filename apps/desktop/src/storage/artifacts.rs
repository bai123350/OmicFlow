//! Preserve the experiment metadata and the exact successful metrics observation together.
use super::jobs::Job;
use kagent_core::agent::{
    comparison::{BoundExperiment, CapturedExperiment},
    execution::MetricArtifactReceipt,
};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

fn error(e: rusqlite::Error) -> String {
    format!("访问实验产物失败：{e}")
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='trigger' AND name='metric_artifact_forget')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !exists {
        conn.execute_batch(include_str!("sql/metric_artifacts.sql"))
            .map_err(error)?;
    }
    Ok(())
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Complete numeric output travels with the metadata in the same successful
/// receipt. The terminal's display tail may be truncated or changed later.
pub(super) fn observation(
    job: &Job,
    state: Option<&str>,
    code: Option<i32>,
    output: Option<String>,
    receipt: Option<MetricArtifactReceipt>,
) -> (Option<String>, Option<CapturedExperiment>) {
    if let Some(r) = receipt {
        if job.kind == kagent_core::dispatch::JobKind::MetricsSummary
            && state == Some("succeeded")
            && code == Some(0)
            && job.workdir == r.workdir
            && job.fingerprint == r.binding
            && digest(&r.capture.metrics_sha256)
            && r.summary.len() <= 64 * 1024
            && r.summary.starts_with("metrics.csv · ")
            && r.summary.lines().count() <= 65
            && !r.summary.chars().any(|c| c != '\n' && c.is_control())
        {
            return (Some(r.summary), Some(r.capture));
        }
    }
    (output, None)
}

pub(super) fn save(
    conn: &Connection,
    job: &Job,
    capture: Option<CapturedExperiment>,
) -> Result<(), String> {
    let Some(mut c) = capture else {
        return Ok(());
    };
    // Unscoped jobs deliberately keep only their output. For a bound job a
    // missing artifact must roll back the observation in the same transaction.
    let bound: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM bound_research_jobs WHERE operation=?1)
             OR EXISTS(SELECT 1 FROM agent_jobs j JOIN workspace_research_tasks t USING(task_id)
                       WHERE j.operation=?1 AND t.kind='job')",
            [&job.operation],
            |row| row.get(0),
        )
        .map_err(error)?;
    if !bound {
        return Ok(());
    }
    c.sanitize_for_storage();
    let json = serde_json::to_string(&c).map_err(|e| e.to_string())?;
    // Job.request_id identifies the whole task. Keep the step's own batch ID
    // in the artifact so it still joins the original operation on replay.
    let inserted = conn.execute(
        "INSERT INTO metric_artifacts(operation,request_id,host,helper,workdir,fingerprint,output,capture)
         SELECT j.operation,j.request_id,j.host,j.helper,j.workdir,j.fingerprint,j.output,?1
         FROM agent_jobs j
         WHERE j.operation=?2 AND j.task_id=?3 AND j.host=?4 AND j.helper=?5
           AND j.workdir=?6 AND j.fingerprint=?7 AND j.state='succeeded' AND j.exit_code=0
           AND j.kind='\"metrics_summary\"'",
        params![
            json,
            job.operation,
            job.request_id,
            job.host,
            job.helper,
            job.workdir,
            job.fingerprint
        ],
    )
    .map_err(error)?;
    if inserted != 1 {
        return Err("指标产物与已绑定的成功作业不匹配。".into());
    }
    Ok(())
}

pub(super) fn read(
    conn: &Connection,
    id: &str,
) -> Result<BTreeMap<String, BoundExperiment>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.operation,a.capture,a.fingerprint FROM metric_artifacts a
             JOIN bound_research_jobs j USING(operation,request_id,host,helper,workdir,fingerprint,output)
             WHERE j.plan_id=?1 AND j.state='succeeded' AND j.exit_code=0",
        )
        .map_err(error)?;
    let rows = stmt
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(error)?;
    let mut evidence = BTreeMap::new();
    for row in rows {
        let (op, body, fingerprint) = row.map_err(error)?;
        if let Ok(capture) = serde_json::from_str(&body) {
            evidence.insert(
                op,
                BoundExperiment {
                    fingerprint,
                    capture,
                },
            );
        }
    }
    Ok(evidence)
}
