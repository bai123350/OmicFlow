//! A reviewed paper-method template creates two separate, prospective checks.
//! Saving a contract cannot launch code. Each explicit launch can only execute
//! the registered recipe, never instructions typed into the paper or example.
use super::{
    catalog::{self, db},
    dispatch, helper, records, run_packet, transport, ChatStore, Dispatcher, ProjectStore, Recipe,
    Run,
};
use crate::storage::studies;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tauri::State;
use uuid::Uuid;

mod contract;
#[cfg(test)]
mod tests;
mod verify;
use contract::{assess, parse, Case, Input};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Sample,
    Trial,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Draft {
        input: Box<Input>,
    },
    Lock {
        input: Box<Input>,
        nonce: String,
        digest: String,
    },
    List {
        before: Option<i64>,
    },
    Source {
        digest: String,
        path: String,
        approved: bool,
    },
    Artifact {
        digest: String,
        stage: Stage,
        run_id: String,
        csv: Box<verify::Csv>,
    },
    Run {
        digest: String,
        stage: Stage,
    },
}

fn init(c: &Connection, session: i64) -> Result<(), String> {
    records::check_active(c, session)?;
    records::initialize(c)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS desktop_method_templates(
        seq INTEGER PRIMARY KEY, project TEXT NOT NULL, session_id INTEGER NOT NULL,
        nonce TEXT NOT NULL UNIQUE, created INTEGER NOT NULL, body TEXT NOT NULL,
        digest TEXT NOT NULL UNIQUE, sample TEXT NOT NULL UNIQUE, trial TEXT NOT NULL UNIQUE,
        stamp TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS desktop_method_scope ON desktop_method_templates(project,session_id,seq);").map_err(db)
}

fn hash(value: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("serializable method fields"))
    )
}

fn prepare(
    c: &Connection,
    p: &str,
    s: i64,
    input: Input,
    review: Option<(String, String)>,
) -> Result<Value, String> {
    let draft = input.draft()?;
    if catalog::lookup(c, p, &input.recipe.name)? != input.recipe {
        return Err("登记脚本已改变，请刷新配方再生成模板。".into());
    }
    let body = serde_json::to_string(&input).map_err(|e| e.to_string())?;
    if body.len() > 128 * 1024 || crate::models::contains_provider_key(&body) {
        return Err("模板含凭据或超过 128 KiB。".into());
    }
    let nonce = review
        .as_ref()
        .map_or_else(|| Uuid::new_v4().to_string(), |v| v.0.clone());
    records::check_id(&nonce)?;
    let digest = hash((p, s, &nonce, &body, &draft));
    let Some((_, approved)) = review else {
        return Ok(json!({"draft":draft,"nonce":nonce,"digest":digest}));
    };
    if digest != approved {
        return Err("请重新审阅修改后的模板。".into());
    }
    let sample = Uuid::new_v4().to_string();
    let trial = Uuid::new_v4().to_string();
    let created = chrono::Utc::now().timestamp();
    let stamp = hash((&digest, &sample, &trial, created));
    c.execute("INSERT INTO desktop_method_templates(project,session_id,nonce,created,body,digest,sample,trial,stamp)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(digest) DO NOTHING",
        params![p,s,nonce,created,body,digest,sample,trial,stamp]).map_err(db)?;
    Ok(read(c, p, s, &digest)?.view)
}

struct Record {
    input: Input,
    view: Value,
}

fn question(digest: &str, id: &str) -> String {
    format!("论文方法验证 {digest} · {id}")
}

struct Check<'a> {
    project: &'a str,
    session: i64,
    digest: &'a str,
    input: &'a Input,
}

// A successful numeric check can still be ineligible. Look up the study
// pinned at launch, not whichever study is currently open in this session.
fn verify_archive(c: &Connection, run: &Run, result: &mut Value) -> Result<(), String> {
    let latest: Option<(i64, i64, String)> = c
        .query_row(
            "SELECT study,id,body FROM desktop_study_versions
         WHERE project=?1 AND session=?2 AND kind='analysis' AND origin=?3
         ORDER BY id DESC LIMIT 1",
            params![run.project, run.session_id, run.run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db)?;
    let issue = if let Some((study, version, body)) = latest {
        result["archive_version"] = json!(version);
        if studies::citable(c, &run.project, &[(study, version, None)])? != [true] {
            "warning"
        } else if serde_json::from_str::<Run>(&body).as_ref().ok() != Some(run) {
            "mismatch"
        } else {
            return Ok(());
        }
    } else if c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_study_retired
         WHERE session=?1 AND kind='analysis' AND origin=?2)",
            params![run.session_id, run.run_id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db)?
    {
        "removed"
    } else {
        // Legacy receipts can predate the study archive. Only an explicit
        // retirement distinguishes a removed study from a never-archived run.
        return Ok(());
    };
    result["status"] = json!("review");
    result["archive_issue"] = json!(issue);
    Ok(())
}

impl Check<'_> {
    fn evaluate(
        &self,
        c: &Connection,
        id: &str,
        case: &Case,
        sample: Option<&str>,
    ) -> Result<Value, String> {
        let mut result = json!({"run_id":id,"status":"unrun"});
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_experiment_retired_ids WHERE run_id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db)?
        {
            result["status"] = json!("retired");
            return Ok(result);
        }
        let Some(mut run) = records::lookup(c, self.project, self.session, id)? else {
            return Ok(result);
        };
        let r = &self.input.recipe;
        if run.run_id != id
            || run.project != self.project
            || run.session_id != self.session
            || run.recipe != *r
            || run.input != case.input
            || run.params != self.input.params
            || run.timeout_seconds != self.input.timeout_seconds
            || run.question.as_deref() != Some(question(self.digest, id).as_str())
            || run.baseline_id.is_some()
            || run.replication_id.is_some()
            || run.expected_input_sha256.as_ref()
                != (!case.sha256.is_empty()).then_some(&case.sha256)
        {
            result["status"] = json!("invalid");
            return Ok(result);
        }
        let Some(receipt) = run.receipt.take() else {
            result["status"] = json!("pending");
            return Ok(result);
        };
        let Ok(receipt) = transport::validated_receipt(&run, receipt) else {
            result["status"] = json!("invalid");
            return Ok(result);
        };
        if receipt["status"] == "succeeded" {
            let checks = parse(&case.expected)?;
            result["status"] = json!(assess(&receipt, &checks, &case.sha256, sample));
            result["input_sha256"] = receipt["input_sha256"].clone();
            result["csv"] =
                json!(receipt["artifacts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a["name"].as_str().filter(|name| *name != "metrics.csv"
                        && name.to_ascii_lowercase().ends_with(".csv")))
                    .collect::<Vec<_>>());
            result["values"] = json!(checks
                .iter()
                .map(|a| &receipt["metrics"][&a.name])
                .collect::<Vec<_>>());
            if result["status"] == "passed" {
                run.receipt = Some(receipt);
                verify_archive(c, &run, &mut result)?;
            }
        } else if receipt["status"] == "failed"
            && !case.sha256.is_empty()
            && receipt["input_sha256"]
                .as_str()
                .is_some_and(|actual| transport::digest(actual) && actual != case.sha256)
        {
            result["status"] = json!("wrong_input");
            result["input_sha256"] = receipt["input_sha256"].clone();
        } else {
            result["status"] = receipt["status"].clone();
        }
        Ok(result)
    }
}

fn read(c: &Connection, p: &str, s: i64, digest: &str) -> Result<Record, String> {
    let (seq, nonce, created, body, sample, trial, stamp): (
        i64,
        String,
        i64,
        String,
        String,
        String,
        String,
    ) = c
        .query_row(
            "SELECT seq,nonce,created,body,sample,trial,stamp FROM desktop_method_templates
        WHERE project=?1 AND session_id=?2 AND digest=?3",
            params![p, s, digest],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(db)?;
    let input: Input = serde_json::from_str(&body).map_err(|_| "方法模板损坏。")?;
    let draft = input.draft()?;
    if crate::models::contains_provider_key(&body)
        || digest != hash((p, s, &nonce, &body, &draft))
        || stamp != hash((digest, &sample, &trial, created))
    {
        return Err("方法模板身份或内容校验失败。".into());
    }
    let check = Check {
        project: p,
        session: s,
        digest,
        input: &input,
    };
    let demo = check.evaluate(c, &sample, &input.sample, None)?;
    let mut test = Value::Null;
    if let Some(case) = &input.trial {
        test = check.evaluate(c, &trial, case, demo["input_sha256"].as_str())?;
        if demo["status"] != "passed" && test["status"] == "passed" {
            test["status"] = json!("blocked");
        } else if demo["status"] == "passed" && demo["input_sha256"] == case.sha256 {
            // With an unpinned sample the duplicate may only become known now.
            test["status"] = json!("same_input");
        }
    }
    let view = json!({"seq":seq,"created":created,"digest":digest,"input":input,"draft":draft,"sample":demo,"trial":test});
    Ok(Record { input, view })
}

fn list(c: &Connection, p: &str, s: i64, before: Option<i64>) -> Result<Value, String> {
    let mut stmt = c
        .prepare(
            "SELECT digest FROM desktop_method_templates WHERE project=?1 AND session_id=?2
        AND (?3 IS NULL OR seq<?3) ORDER BY seq DESC LIMIT 15",
        )
        .map_err(db)?;
    let mut rows = stmt.query(params![p, s, before]).map_err(db)?;
    let mut result = vec![];
    while let Some(row) = rows.next().map_err(db)? {
        result.push(read(c, p, s, &row.get::<_, String>(0).map_err(db)?)?.view);
    }
    Ok(Value::Array(result))
}

// Re-read the template and the sample under the reservation write lock.
// Acknowledgement loss can only retry the same immutable run and helper.
fn reserve(
    c: &Connection,
    project: &str,
    session: i64,
    digest: &str,
    stage: Stage,
    route: Result<String, String>,
) -> Result<Run, String> {
    let Record { input, view } = read(c, project, session, digest)?;
    let (key, case) = match stage {
        Stage::Sample => ("sample", input.sample),
        Stage::Trial => {
            if view["sample"]["status"] == "review" {
                return Err("样例档案需复核，不能启动正式复现实验。".into());
            }
            if view["sample"]["status"] != "passed" {
                return Err("请先取得通过的样例回执。".into());
            }
            ("trial", input.trial.ok_or("未登记正式复现实验。")?)
        }
    };
    let id = view[key]["run_id"].as_str().ok_or("无效验证编号。")?;
    records::check_id(id)?;
    match view[key]["status"].as_str() {
        Some("pending") => {
            return records::lookup(c, project, session, id)?
                .ok_or_else(|| "未找到原验证记录。".into())
        }
        Some("unrun") => (),
        Some("same_input") => return Err("正式数据与样例数据摘要相同，未启动复现实验。".into()),
        _ => return Err("本组验证已提交，不能重复启动。".into()),
    }
    if catalog::lookup(c, project, &input.recipe.name)? != input.recipe {
        return Err("实验配方已更新，请重新检查后启动。".into());
    }
    let run = Run {
        run_id: id.to_owned(),
        project: project.to_owned(),
        session_id: session,
        recipe: input.recipe,
        input: case.input,
        params: input.params,
        timeout_seconds: input.timeout_seconds,
        helper: route?,
        question: Some(question(digest, id)),
        baseline_id: None,
        expected_input_sha256: (!case.sha256.is_empty()).then_some(case.sha256),
        replication_id: None,
        receipt: None,
    };
    transport::command(&run.recipe.host, &run.helper, "start", &run_packet(&run)?)?;
    records::insert(c, &run)?;
    Ok(run)
}

async fn handle(
    store: &ChatStore,
    routes: &Dispatcher,
    project: String,
    s: i64,
    request: Request,
) -> Result<Value, String> {
    let p = catalog::project_key(&project)?;
    if let Request::Source {
        digest,
        path,
        approved,
    } = request
    {
        if !approved {
            return Err("请先批准访问固定版本的公开入口文件。".into());
        }
        return verify::source(store, p, s, digest, path).await;
    }
    let route = if let Request::Run { digest, .. } = &request {
        let digest = digest.clone();
        let host = store
            .run(move |c| {
                init(&c, s)?;
                Ok(read(&c, &project, s, &digest)?.input.recipe.host)
            })
            .await?;
        Some(helper(routes, &host))
    } else {
        None
    };
    let (response, launch) = store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            init(&tx, s)?;
            let mut launch = None;
            let response = match request {
                Request::Source { .. } => unreachable!(),
                Request::Artifact {
                    digest,
                    stage,
                    run_id,
                    csv,
                } => verify::artifact(&tx, &p, s, &digest, stage, &run_id, *csv)?,
                Request::List { before } => list(&tx, &p, s, before)?,
                Request::Draft { input } => prepare(&tx, &p, s, *input, None)?,
                Request::Lock {
                    input,
                    nonce,
                    digest,
                } => prepare(&tx, &p, s, *input, Some((nonce, digest)))?,
                Request::Run { digest, stage } => {
                    launch = Some(reserve(
                        &tx,
                        &p,
                        s,
                        &digest,
                        stage,
                        route.ok_or("未选择登记主机。")?,
                    )?);
                    Value::Null
                }
            };
            tx.commit().map_err(db)?;
            Ok((response, launch))
        })
        .await?;
    if let Some(run) = launch {
        let saved = dispatch::submit(store, run).await?;
        return Ok(json!({"run_id":saved.run_id}));
    }
    Ok(response)
}

#[tauri::command]
pub(crate) async fn method_template(
    project_path: String,
    session_id: i64,
    request: Request,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
    routes: State<'_, Dispatcher>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    handle(&store, &routes, project_path, session_id, request).await
}
