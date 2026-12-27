//! Append-only, prospectively bound plans. Registration has no dispatch authority.
//! Mint the run ID here, before the desktop submits the registered recipe. Never
//! accept a historic ID, result, digest or registration timestamp from the UI.
use super::{
    catalog::{self, db, Recipe},
    records, transport, ChatStore, ProjectStore,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tauri::State;

pub(super) mod exposure;
mod samples;
pub(super) use samples::fields;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Initial,
    Repeat,
    Independent,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Missing {
    RequireAll,
    ReportSecondary,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metric {
    name: String,
    unit: String,
    target: f64,
    tolerance: f64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Protocol {
    title: String,
    kind: Kind,
    baseline_id: Option<String>,
    controls: String,
    missing: Missing,
    // First is primary. Names are the exact keys in the experiment receipt.
    metrics: Vec<Metric>,
    recipe: Recipe,
    input: String,
    params: BTreeMap<String, String>,
    timeout_seconds: u32,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    sequence: i64,
    run_id: String,
    created: i64,
    body: Protocol,
    digest: String,
    state: &'static str,
    input_sha256: Option<String>,
    values: Vec<Option<f64>>,
    exposure: Option<serde_json::Value>,
}

fn init(c: &Connection, session: i64) -> Result<(), String> {
    records::check_active(c, session)?;
    records::initialize(c)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_research_protocols(
            sequence INTEGER PRIMARY KEY, project TEXT NOT NULL, session_id INTEGER NOT NULL,
            run_id TEXT NOT NULL UNIQUE, created INTEGER NOT NULL, body TEXT NOT NULL, digest TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS desktop_protocol_scope
            ON desktop_research_protocols(project,session_id,sequence);"
    ).map_err(db)
}

fn fingerprint(project: &str, session: i64, run: &str, created: i64, body: &str) -> String {
    let key = serde_json::to_vec(&(project, session, run, created, body))
        .expect("scalar protocol fields");
    format!("{:x}", Sha256::digest(key))
}

impl Protocol {
    fn validate(&self) -> Result<(), String> {
        self.recipe.validate()?;
        self.recipe
            .check_selection(&self.input, &self.params, self.timeout_seconds)?;
        let valid = |s: &str, max: usize| {
            !s.is_empty() && s.trim() == s && s.len() <= max && !s.chars().any(char::is_control)
        };
        let mut names = BTreeSet::new();
        if !valid(&self.title, 512)
            || !valid(&self.controls, 2048)
            || !(1..=16).contains(&self.metrics.len())
            || self.metrics.iter().any(|m| {
                !valid(&m.name, 256)
                    || !valid(&m.unit, 128)
                    || !names.insert(&m.name)
                    || !m.target.is_finite()
                    || !m.tolerance.is_finite()
                    || m.tolerance < 0.0
            })
            || (self.kind == Kind::Initial) != self.baseline_id.is_none()
        {
            return Err("请填写研究题目和对照条件，登记 1–16 个名称唯一且有单位的指标、有限目标值和非负绝对容差。".into());
        }
        Ok(())
    }

    fn evaluate(&self, values: &[Option<f64>]) -> &'static str {
        let missing = values.iter().any(Option::is_none);
        if values[0].is_none() || (missing && self.missing == Missing::RequireAll) {
            "incomplete"
        } else if self
            .metrics
            .iter()
            .zip(values)
            .any(|(m, v)| v.is_some_and(|v| !super::within_tolerance(v, m.target, m.tolerance)))
        {
            "outside"
        } else if missing {
            "partial"
        } else {
            "within"
        }
    }

    // Only a successful initial run from the same project and session can
    // anchor a new comparison. A different alias alone is insufficient.
    fn baseline(&self, c: &Connection, project: &str, session: i64) -> Result<String, String> {
        let id = self.baseline_id.as_deref().ok_or("缺少首跑编号。")?;
        let mut original = read(c, project, session, id)?;
        let old = &original.body;
        if old.kind != Kind::Initial
            || old.recipe != self.recipe
            || old.controls != self.controls
            || old.metrics != self.metrics
            || old.missing != self.missing
            || old.params != self.params
            || old.timeout_seconds != self.timeout_seconds
            || old.title != self.title
            || (old.input == self.input) != (self.kind == Kind::Repeat)
        {
            return Err("复算须沿用首跑输入，独立验证须另选输入。其余预登记条件不得更改。".into());
        }
        original.measure(c, project, session)?;
        original
            .input_sha256
            .ok_or_else(|| "首跑尚无可核验的成功回执。".into())
    }
}

fn read(c: &Connection, project: &str, session: i64, run_id: &str) -> Result<Entry, String> {
    records::check_id(run_id)?;
    let (sequence, created, encoded, digest): (i64, i64, String, String) = c
        .query_row(
            "SELECT sequence,created,body,digest FROM desktop_research_protocols
         WHERE project=?1 AND session_id=?2 AND run_id=?3",
            params![project, session, run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(db)?;
    if fingerprint(project, session, run_id, created, &encoded) != digest
        || crate::models::contains_provider_key(&encoded)
    {
        return Err("预登记记录完整性校验失败。".into());
    }
    let body: Protocol = serde_json::from_str(&encoded).map_err(|_| "预登记记录损坏。")?;
    body.validate()?;
    Ok(Entry {
        sequence,
        created,
        body,
        digest,
        run_id: run_id.into(),
        state: "reserved",
        input_sha256: None,
        values: Vec::new(),
        exposure: None,
    })
}

impl Entry {
    fn measure(&mut self, c: &Connection, project: &str, session: i64) -> Result<(), String> {
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_experiment_retired_ids WHERE run_id=?1)",
            [&self.run_id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db)?
        {
            self.state = "retired";
            return Ok(());
        }
        let Some(run) = records::lookup(c, project, session, &self.run_id)? else {
            return Ok(());
        };
        let p = &self.body;
        if run.run_id != self.run_id
            || run.project != project
            || run.session_id != session
            || run.recipe != p.recipe
            || run.params != p.params
            || run.input != p.input
            || run.timeout_seconds != p.timeout_seconds
            || run.replication_id.is_some()
            || run.question.is_some()
            || run.baseline_id.is_some()
            || run.expected_input_sha256.as_ref()
                != p.recipe
                    .environment_lock
                    .as_ref()
                    .and_then(|l| l.inputs.get(&p.input))
        {
            self.state = "invalid";
            return Ok(());
        }
        let Some(receipt) = run.receipt.clone() else {
            self.state = "pending";
            return Ok(());
        };
        let Ok(r) = transport::validated_receipt(&run, receipt) else {
            self.state = "invalid";
            return Ok(());
        };
        self.state = match r["status"].as_str() {
            Some("running") => "running",
            Some("failed") => "failed",
            Some("timed_out") => "timed_out",
            Some("succeeded") => {
                self.input_sha256 = r["input_sha256"].as_str().map(str::to_owned);
                self.values = p
                    .metrics
                    .iter()
                    .map(|m| r["metrics"][&m.name].as_f64())
                    .collect();
                if p.kind != Kind::Initial {
                    let Ok(initial) = p.baseline(c, project, session) else {
                        self.state = "baseline_unavailable";
                        return Ok(());
                    };
                    if (self.input_sha256.as_ref() == Some(&initial)) != (p.kind == Kind::Repeat) {
                        self.state = "input_mismatch";
                        return Ok(());
                    }
                }
                p.evaluate(&self.values)
            }
            _ => "invalid",
        };
        Ok(())
    }
}

#[cfg(test)]
async fn lock(
    store: &ChatStore,
    project: String,
    session: i64,
    body: Protocol,
) -> Result<Entry, String> {
    lock_with_samples(store, project, session, body, None).await
}

async fn lock_with_samples(
    store: &ChatStore,
    project: String,
    session: i64,
    body: Protocol,
    samples: Option<samples::Declaration>,
) -> Result<Entry, String> {
    body.validate()?;
    let encoded = serde_json::to_string(&body).map_err(|e| e.to_string())?;
    if crate::models::contains_provider_key(&encoded) {
        return Err("预登记记录不能包含凭据。".into());
    }
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            init(&tx, session)?;
            if catalog::lookup(&tx, &project, &body.recipe.name)? != body.recipe {
                return Err("实验配置已改变，请重新选择。".into());
            }
            if body.kind != Kind::Initial {
                body.baseline(&tx, &project, session)?;
            }
            let run_id = uuid::Uuid::new_v4().to_string();
            if records::lookup(&tx, &project, session, &run_id)?.is_some() {
                return Err("运行编号冲突。".into());
            }
            let created = tx
                .query_row("SELECT unixepoch()", [], |r| r.get(0))
                .map_err(db)?;
            let digest = fingerprint(&project, session, &run_id, created, &encoded);
            tx.execute(
            "INSERT INTO desktop_research_protocols(project,session_id,run_id,created,body,digest)
             VALUES(?1,?2,?3,?4,?5,?6)",params![project,session,run_id,created,encoded,digest]
        ).map_err(db)?;
            let sequence = tx.last_insert_rowid();
            exposure::event(&tx, &project, session, &run_id, "locked")?;
            if let Some(data) = samples {
                samples::bind(&tx, &project, session, &run_id, &body, data)?;
            }
            tx.commit().map_err(db)?;
            Ok(Entry {
                sequence,
                run_id,
                created,
                body,
                digest,
                state: "reserved",
                input_sha256: None,
                values: Vec::new(),
                exposure: None,
            })
        })
        .await
}

/// Session-local prospective checks, separately counted for repeats and independent trials.
pub(super) fn audit(
    c: &Connection,
    project: &str,
    session: i64,
) -> Result<serde_json::Value, String> {
    init(c, session)?;
    let mut q = c
        .prepare(
            "SELECT run_id FROM desktop_research_protocols
        WHERE project=?1 AND session_id=?2 ORDER BY sequence DESC",
        )
        .map_err(db)?;
    let mut counts = BTreeMap::<&str, BTreeMap<&str, usize>>::new();
    let mut unavailable = 0usize;
    let history = exposure::History::load(c, project, session)?;
    for row in q
        .query_map(params![project, session], |r| r.get::<_, String>(0))
        .map_err(db)?
    {
        let Ok(mut entry) = read(c, project, session, &row.map_err(db)?) else {
            unavailable += 1;
            continue;
        };
        entry.measure(c, project, session)?;
        let kind = match entry.body.kind {
            Kind::Initial => "initial",
            Kind::Repeat => "repeat",
            Kind::Independent => match history.classify(&entry) {
                "exploratory" => "exploratory",
                "unknown" if entry.input_sha256.is_some() => "unknown",
                _ => "independent",
            },
        };
        *counts
            .entry(kind)
            .or_default()
            .entry(entry.state)
            .or_default() += 1;
    }
    Ok(serde_json::json!({"counts":counts,"unavailable":unavailable}))
}

async fn list(
    store: &ChatStore,
    project: String,
    session: i64,
    before: Option<i64>,
) -> Result<Vec<Entry>, String> {
    store.run(move|mut c|{
        let tx=c.transaction().map_err(db)?;
        init(&tx,session)?;
        let ids=tx.prepare("SELECT run_id FROM desktop_research_protocols WHERE project=?1 AND session_id=?2
              AND (?3 IS NULL OR sequence<?3) ORDER BY sequence DESC LIMIT 20").map_err(db)?
            .query_map(params![project,session,before],|r|r.get::<_,String>(0)).map_err(db)?
            .collect::<Result<Vec<_>,_>>().map_err(db)?;
        let mut entries=Vec::new();
        for id in ids{
            let mut entry=read(&tx,&project,session,&id)?;
            entry.measure(&tx,&project,session)?;
            if entry.values.iter().any(Option::is_some) {
                exposure::event(&tx,&project,session,&id,"shown")?;
            }
            entries.push(entry);
        }
        let history = exposure::History::load(&tx,&project,session)?;
        for entry in &mut entries {
            entry.exposure=Some(history.report(entry));
        }
        tx.commit().map_err(db)?;
        Ok(entries)
    }).await
}

#[tauri::command]
pub(crate) async fn register_research_protocol(
    project_path: String,
    session_id: i64,
    body: Protocol,
    samples: Option<samples::Declaration>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Entry, String> {
    projects.registered_name(project_path.clone()).await?;
    lock_with_samples(&store, project_path, session_id, body, samples).await
}

#[tauri::command]
pub(crate) async fn research_sample_overlap(
    project_path: String,
    session_id: i64,
    request: samples::Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<samples::Report, String> {
    projects.registered_name(project_path.clone()).await?;
    samples::run(&store, project_path, session_id, request).await
}

#[tauri::command]
pub(crate) async fn research_protocols(
    project_path: String,
    session_id: i64,
    before: Option<i64>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Vec<Entry>, String> {
    projects.registered_name(project_path.clone()).await?;
    list(&store, project_path, session_id, before).await
}

pub(super) fn clear_samples(tx: &Connection) -> Result<(), String> {
    exposure::ensure(tx)?;
    tx.execute("DELETE FROM desktop_score_events WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)",[]).map_err(db)?;
    samples::ensure(tx)?;
    tx.execute("DELETE FROM desktop_experiment_samples WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)",[]).map_err(db)?;
    Ok(())
}
