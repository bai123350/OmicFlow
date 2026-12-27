use super::catalog::{self, db, Recipe};
use crate::{servers::ssh, storage::chat::ChatStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) run_id: String,
    pub(crate) project: String,
    pub(crate) session_id: i64,
    pub(crate) recipe: Recipe,
    pub(crate) input: String,
    pub(crate) params: BTreeMap<String, String>,
    pub(crate) timeout_seconds: u32,
    pub(crate) helper: String,
    pub(crate) question: Option<String>,
    #[serde(default)]
    pub(crate) baseline_id: Option<String>,
    #[serde(default)]
    pub(crate) expected_input_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) replication_id: Option<String>,
    pub(crate) receipt: Option<Value>,
}

impl Run {
    pub(super) fn dataset_artifact(&self) -> Option<(&str, &str)> {
        let output = self.recipe.dataset_output.as_deref()?;
        let receipt = self
            .receipt
            .as_ref()
            .filter(|r| r["status"] == "succeeded")?;
        let artifact = receipt["artifacts"]
            .as_array()?
            .iter()
            .find(|a| a["name"] == output)?;
        let digest = artifact["sha256"]
            .as_str()
            .filter(|s| super::transport::digest(s))?;
        Some((output, digest))
    }
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS desktop_experiment_runs(
        run_id TEXT PRIMARY KEY, project TEXT NOT NULL, session_id INTEGER NOT NULL,
        spec TEXT NOT NULL, receipt TEXT);
        CREATE INDEX IF NOT EXISTS desktop_experiment_runs_scope
        ON desktop_experiment_runs(project,session_id);
        CREATE TABLE IF NOT EXISTS desktop_experiment_retired_ids(run_id TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS desktop_experiment_artifacts(
            run_id TEXT NOT NULL REFERENCES desktop_experiment_runs(run_id) ON DELETE CASCADE,
            name TEXT NOT NULL, sha256 TEXT NOT NULL, payload BLOB NOT NULL,
            script BLOB NOT NULL, saved INTEGER NOT NULL DEFAULT (unixepoch()),
            PRIMARY KEY(run_id,name));
        CREATE TABLE IF NOT EXISTS desktop_experiment_dispatch(
            run_id TEXT PRIMARY KEY REFERENCES desktop_experiment_runs(run_id) ON DELETE CASCADE,
            attempted INTEGER NOT NULL DEFAULT 0,
            due INTEGER NOT NULL DEFAULT (unixepoch()+15),
            lease TEXT, lease_until INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS desktop_experiment_due ON desktop_experiment_dispatch(due);",
    )
    .map_err(db)?;
    super::packages::initialize(conn)
}

pub(crate) fn clear_finished(transaction: &rusqlite::Transaction<'_>) -> Result<(), String> {
    initialize(transaction)?;
    super::preregistration::clear_samples(transaction)?;
    // A cleared ID can never authorize another execution. Keep the UUID alone:
    // questions, project paths, immutable recipes, hashes, and logs are removed.
    transaction
        .execute_batch(
            "INSERT OR IGNORE INTO desktop_experiment_retired_ids(run_id)
         SELECT run_id FROM desktop_experiment_runs WHERE
             session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)
             AND json_extract(receipt,'$.status') IN ('succeeded','failed','timed_out')
             AND (json_extract(spec,'$.replication_id') IS NULL OR json_extract(spec,'$.replication_id') NOT IN (
                 SELECT json_extract(spec,'$.replication_id') FROM desktop_experiment_runs
                 WHERE session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)
                 AND json_extract(spec,'$.replication_id') IS NOT NULL
                 AND coalesce(json_extract(receipt,'$.status'),'pending') NOT IN ('succeeded','failed','timed_out')));
         DELETE FROM desktop_experiment_runs WHERE
             session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)
             AND run_id IN (SELECT run_id FROM desktop_experiment_retired_ids);
         DELETE FROM desktop_experiment_packages WHERE
             session_id=(SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL)
             AND id NOT IN (SELECT profile_id FROM desktop_experiment_package_runs);",
        )
        .map_err(db)
}

pub(super) fn check_id(id: &str) -> Result<(), String> {
    if uuid::Uuid::parse_str(id).is_ok_and(|u| u.hyphenated().to_string() == id) {
        Ok(())
    } else {
        Err("实验运行编号须为规范的小写 UUID。".into())
    }
}

pub(super) fn check_active(conn: &Connection, session_id: i64) -> Result<(), String> {
    let active: i64 = conn
        .query_row(
            "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if active != session_id {
        return Err("科研会话已切换，请重新打开实验。".into());
    }
    Ok(())
}

fn decode(spec: &str, receipt: Option<String>) -> Result<Run, String> {
    let mut run: Run = serde_json::from_str(spec).map_err(|_| "实验启动记录无法读取。")?;
    run.receipt = receipt
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| "实验回执无法读取。")?;
    Ok(run)
}

pub(super) fn lookup(
    conn: &Connection,
    project: &str,
    session_id: i64,
    id: &str,
) -> Result<Option<Run>, String> {
    let result: Option<(bool, String, Option<String>)> = conn.query_row(
        "SELECT project=?1 AND session_id=?2,spec,receipt FROM desktop_experiment_runs WHERE run_id=?3",
        params![project, session_id, id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional().map_err(db)?;
    match result {
        None => {
            let retired: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_experiment_retired_ids WHERE run_id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(db)?;
            if retired {
                Err("该运行编号不可用，请创建新的实验运行。".into())
            } else {
                Ok(None)
            }
        }
        Some((true, spec, receipt)) => decode(&spec, receipt).map(Some),
        Some((false, _, _)) => Err("该运行编号不能用于当前项目或会话。".into()),
    }
}

pub(super) fn baseline_input(
    baseline: &Run,
    recipe: &Recipe,
    input: &str,
    params: &BTreeMap<String, String>,
) -> Result<String, String> {
    let receipt = baseline
        .receipt
        .as_ref()
        .filter(|r| r["status"].as_str() == Some("succeeded"))
        .ok_or("对照实验需要已经成功完成的基线。")?;
    let previous = &baseline.recipe;
    if previous.name != recipe.name
        || previous.host != recipe.host
        || previous.root != recipe.root
        || previous.script != recipe.script
        || previous.script_sha256 != recipe.script_sha256
        || previous.dataset_output != recipe.dataset_output
        || previous.input_check != recipe.input_check
        || previous.environment_lock != recipe.environment_lock
        || previous.companions != recipe.companions
        || baseline.input != input
        || previous.inputs.get(input) != recipe.inputs.get(input)
    {
        return Err("对照实验必须使用基线的脚本版本、主机、目录和登记输入。".into());
    }
    if recipe.environment_lock.is_some() {
        super::transport::validated_receipt(baseline, receipt.clone())?;
    } else if &baseline.params == params {
        return Err("请选择至少一个不同于基线的实验参数。".into());
    }
    receipt["input_sha256"]
        .as_str()
        .filter(|digest| super::transport::digest(digest))
        .map(str::to_owned)
        .ok_or_else(|| "基线回执缺少有效的输入文件 SHA-256。".into())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn reserve(
    store: &ChatStore,
    project: &str,
    session_id: i64,
    run_id: &str,
    name: &str,
    input: &str,
    params: &BTreeMap<String, String>,
    timeout_seconds: u32,
    helper: &str,
    question: Option<&str>,
    baseline_id: Option<&str>,
    expected: &Recipe,
) -> Result<Run, String> {
    check_id(run_id)?;
    if let Some(id) = baseline_id {
        check_id(id)?;
    }
    let project = catalog::project_key(project)?;
    if question.is_some_and(|q| q.trim().is_empty() || q.len() > 8192 || q.contains('\0')) {
        return Err("实验请求正文为空或超过 8 KiB。".into());
    }
    let (run_id, name, input, helper) = (
        run_id.to_owned(),
        name.to_owned(),
        input.to_owned(),
        helper.to_owned(),
    );
    let (params, question, expected) = (
        params.clone(),
        question.map(str::to_owned),
        expected.clone(),
    );
    let baseline_id = baseline_id.map(str::to_owned);
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            initialize(&tx)?;
            check_active(&tx, session_id)?;
            // A retry compares the caller's request to its original selection. A later
            // registration or host setting cannot redirect that run to a different script.
            if let Some(original) = lookup(&tx, &project, session_id, &run_id)? {
                if original.recipe.name != name
                    || original.input != input
                    || original.params != params
                    || original.timeout_seconds != timeout_seconds
                    || original.question != question
                    || original.baseline_id != baseline_id
                    || original.replication_id.is_some()
                {
                    return Err("该运行编号已绑定不同的实验请求。".into());
                }
                tx.commit().map_err(db)?;
                return Ok(original);
            }
            let recipe = catalog::lookup(&tx, &project, &name)?;
            if recipe != expected {
                return Err("实验配方已更新，请重新检查后启动。".into());
            }
            recipe.validate()?;
            recipe.check_selection(&input, &params, timeout_seconds)?;
            ssh::validate_helper(&helper)?;
            let expected_input_sha256 = if let Some(id) = &baseline_id {
                let baseline = lookup(&tx, &project, session_id, id)?
                    .ok_or("未找到当前项目和会话的实验基线。")?;
                Some(baseline_input(&baseline, &recipe, &input, &params)?)
            } else {
                recipe
                    .environment_lock
                    .as_ref()
                    .map(|lock| lock.inputs[&input].clone())
            };
            let run = Run {
                run_id,
                project,
                session_id,
                recipe,
                input,
                params,
                timeout_seconds,
                helper,
                question,
                baseline_id,
                expected_input_sha256,
                replication_id: None,
                receipt: None,
            };
            insert(&tx, &run)?;
            tx.commit().map_err(db)?;
            Ok(run)
        })
        .await
}

pub(super) fn insert(tx: &Connection, run: &Run) -> Result<(), String> {
    let spec = serde_json::to_string(run).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO desktop_experiment_runs(run_id,project,session_id,spec) VALUES(?1,?2,?3,?4)",
        params![run.run_id, run.project, run.session_id, spec],
    )
    .map_err(db)?;
    super::packages::bind(tx, run)?;
    crate::storage::studies::record_run(tx, &run.project, run.session_id, &run.run_id)?;
    // Only a newly committed launch request creates dispatch authority. Legacy
    // runs without receipts are never enqueued on upgrade or by a status read.
    tx.execute(
        "INSERT INTO desktop_experiment_dispatch(run_id) VALUES(?1)",
        [&run.run_id],
    )
    .map_err(db)?;
    Ok(())
}

pub(super) fn group(
    conn: &Connection,
    project: &str,
    session: i64,
    id: &str,
) -> Result<Vec<Run>, String> {
    let mut query = conn.prepare("SELECT spec,receipt FROM desktop_experiment_runs WHERE project=?1 AND session_id=?2 AND json_extract(spec,'$.replication_id')=?3 ORDER BY rowid").map_err(db)?;
    let rows = query
        .query_map(params![project, session, id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(db)?;
    rows.map(|row| {
        let (spec, receipt) = row.map_err(db)?;
        decode(&spec, receipt)
    })
    .collect()
}

pub(super) async fn find(
    store: &ChatStore,
    project: &str,
    session_id: i64,
    id: &str,
) -> Result<Option<Run>, String> {
    check_id(id)?;
    let project = catalog::project_key(project)?;
    let id = id.to_owned();
    store
        .run(move |conn| {
            initialize(&conn)?;
            lookup(&conn, &project, session_id, &id)
        })
        .await
}

pub(super) async fn get(
    store: &ChatStore,
    project: &str,
    session_id: i64,
    id: &str,
) -> Result<Run, String> {
    find(store, project, session_id, id)
        .await?
        .ok_or_else(|| "未找到本次实验运行。".into())
}

pub(super) async fn list(
    store: &ChatStore,
    project: &str,
    session_id: i64,
) -> Result<Vec<Run>, String> {
    let project = catalog::project_key(project)?;
    store
        .run(move |conn| {
            initialize(&conn)?;
            let mut stmt = conn
                .prepare(
                    "SELECT spec,receipt FROM desktop_experiment_runs
            WHERE project=?1 AND session_id=?2 ORDER BY rowid DESC",
                )
                .map_err(db)?;
            let rows = stmt
                .query_map(params![project, session_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(db)?;
            rows.map(|row| {
                let (spec, receipt) = row.map_err(db)?;
                decode(&spec, receipt)
            })
            .collect()
        })
        .await
}

pub(super) async fn latest_for_control(
    store: &ChatStore,
    project: &str,
    session_id: i64,
    dataset_only: bool,
) -> Result<Option<Run>, String> {
    let project = catalog::project_key(project)?;
    store
        .run(move |conn| {
            initialize(&conn)?;
            let row = conn
                .query_row(
                    "SELECT spec,receipt FROM desktop_experiment_runs
                     WHERE project=?1 AND session_id=?2
                       AND (NOT ?3 OR json_type(spec,'$.recipe.dataset_output')='text')
                     ORDER BY rowid DESC LIMIT 1",
                    params![project, session_id, dataset_only],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()
                .map_err(db)?;
            row.map(|(spec, receipt)| decode(&spec, receipt))
                .transpose()
        })
        .await
}

fn terminal(status: &str) -> bool {
    matches!(status, "succeeded" | "failed" | "timed_out")
}

pub(super) async fn update(store: &ChatStore, run: &Run, receipt: Value) -> Result<Run, String> {
    let status = receipt
        .get("status")
        .and_then(Value::as_str)
        .ok_or("缺少实验回执状态。")?;
    let is_terminal = terminal(status);
    if receipt.get("run_id").and_then(Value::as_str) != Some(&run.run_id)
        || !(status == "running" || is_terminal)
    {
        return Err("实验回执的运行编号或状态无效。".into());
    }
    let encoded = serde_json::to_string(&receipt).map_err(|e| e.to_string())?;
    if encoded.len() > 256 * 1024 {
        return Err("实验回执超过 256 KiB。".into());
    }
    let prior = run.clone();
    store.run(move |mut conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        initialize(&tx)?;
        let mut saved = lookup(&tx, &prior.project, prior.session_id, &prior.run_id)?
            .ok_or("原实验运行已不存在。")?;
        // Completions are independent of the current UI session. A slow poll may
        // arrive after finalization, or after a newer nonterminal observation.
        let finished = saved.receipt.as_ref().and_then(|r| r["status"].as_str()).is_some_and(terminal);
        let first = saved.receipt.is_none();
        if !finished && saved.receipt.as_ref() != Some(&receipt)
            && (is_terminal || saved.receipt == prior.receipt)
        {
            tx.execute(
                "UPDATE desktop_experiment_runs SET receipt=?1 WHERE run_id=?2 AND project=?3 AND session_id=?4",
                params![encoded, prior.run_id, prior.project, prior.session_id],
            ).map_err(db)?;
            saved.receipt = Some(receipt);
            if saved.receipt.as_ref().is_some_and(|r|r["status"]=="succeeded") {
                super::preregistration::exposure::event(&tx,&prior.project,prior.session_id,&prior.run_id,"ready")?;
            }
            // Keep changing log tails live without recording each poll as a
            // fresh research result. The terminal receipt includes the timeline.
            if first || is_terminal {
                crate::storage::studies::record_run(&tx, &saved.project, saved.session_id, &saved.run_id)?;
            }
            if is_terminal {
                tx.execute("DELETE FROM desktop_experiment_dispatch WHERE run_id=?1",
                    [&saved.run_id]).map_err(db)?;
            }
        }
        tx.commit().map_err(db)?;
        Ok(saved)
    }).await
}

#[cfg(test)]
mod tests;

#[tokio::test]
async fn archive_revalidates_receipts_and_only_versions_run_transitions() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let store = ChatStore::new(dir.path().into());
    let run = Run {
        project: "P".into(),
        session_id: 1,
        run_id: uuid::Uuid::new_v4().to_string(),
        recipe: Recipe {
            name: "Score".into(),
            script: "score.py".into(),
            script_sha256: "a".repeat(64),
            host: "node-a".into(),
            root: "/srv/check".into(),
            dataset_output: None,
            input_check: None,
            companions: Default::default(),
            environment_lock: None,
            parameters: BTreeMap::new(),
            inputs: [("pilot".into(), "pilot.csv".into())].into(),
            max_seconds: 60,
        },
        input: "pilot".into(),
        timeout_seconds: 30,
        params: BTreeMap::new(),
        baseline_id: None,
        replication_id: None,
        expected_input_sha256: Some("b".repeat(64)),
        helper: "remote/kagent_experiment.py".into(),
        question: None,
        receipt: None,
    };
    let saved = run.clone();
    store
        .run(move |conn| {
            initialize(&conn)?;
            insert(&conn, &saved)
        })
        .await
        .unwrap();
    let spec = serde_json::to_string(&run).unwrap();
    let mut receipt = json!({
        "run_id":run.run_id, "run_dir":format!("/srv/check/.omicflow-runs/{}",run.run_id),
        "status":"running","stdout_tail":"one","stderr_tail":"",
        "metrics":{},"artifacts":[], "script_sha256":"a".repeat(64), "input_sha256":"b".repeat(64)
    });
    let first = update(&store, &run, receipt.clone()).await.unwrap();
    receipt["stdout_tail"] = json!("two");
    let second = update(&store, &first, receipt.clone()).await.unwrap();
    assert_eq!(second.receipt.as_ref().unwrap()["stdout_tail"], "two");
    receipt["status"] = json!("succeeded");
    receipt["metrics"] = json!({"score":1.0});
    receipt["artifacts"] = json!([{"name":"metrics.csv","sha256":"c".repeat(64)}]);
    for (key, invalid) in [
        ("run_id", json!(uuid::Uuid::new_v4().to_string())),
        ("run_dir", json!("/another/run")),
        ("input_sha256", json!("d".repeat(64))),
        ("script_sha256", json!("e".repeat(64))),
        ("artifacts", json!([])),
    ] {
        let mut bad = receipt.clone();
        bad[key] = invalid;
        assert!(
            super::checked_archive_receipt(&spec, bad).is_none(),
            "{key}"
        );
    }
    update(&store, &second, receipt).await.unwrap();
    store
        .run(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT body FROM desktop_study_versions WHERE kind='analysis' ORDER BY id",
                )
                .map_err(db)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(db)?;
            let versions: Vec<Value> = rows
                .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
                .collect();
            assert_eq!(versions.len(), 3);
            assert!(versions[0]["receipt"].is_null());
            assert_eq!(versions[1]["receipt"]["stdout_tail"], "one");
            assert_eq!(versions[2]["receipt"]["metrics"]["score"], 1.0);
            Ok(())
        })
        .await
        .unwrap();
}
