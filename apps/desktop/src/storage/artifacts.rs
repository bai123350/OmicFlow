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
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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
    // Empty, invalid or unsupported metadata never invalidates the metrics job.
    if c.manifest_sha256.as_ref().is_some_and(|s| !digest(s)) {
        c.manifest_sha256 = None;
    }
    if let Some(m) = &c.manifest {
        if m.validate().is_err() || c.manifest_sha256.is_none() {
            c.manifest = None;
            c.issue = Some("manifest_invalid".into());
        } else if !m.metrics_sha256.eq_ignore_ascii_case(&c.metrics_sha256) {
            c.issue = Some("metrics_digest_mismatch".into());
        }
    }
    if !matches!(
        c.issue.as_deref(),
        None | Some("manifest_missing" | "manifest_invalid" | "metrics_digest_mismatch")
    ) {
        c.issue = Some("manifest_invalid".into());
    }
    let json = serde_json::to_string(&c).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO metric_artifacts(operation,request_id,host,helper,workdir,fingerprint,output,capture)
         SELECT operation,request_id,host,helper,workdir,fingerprint,output,?1
         FROM bound_research_jobs
         WHERE operation=?2 AND request_id=?3 AND host=?4 AND helper=?5
           AND workdir=?6 AND fingerprint=?7 AND state='succeeded' AND exit_code=0",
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
