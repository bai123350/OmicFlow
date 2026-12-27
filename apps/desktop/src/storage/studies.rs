//! Local, immutable observations. Only host-owned records enter an archive.
//! The project registration is verified again on every desktop read.
use super::{chat::ChatStore, report_exports, sessions};
use crate::{
    models::CredentialSnapshot,
    projects::{literature_summary, ProjectStore},
};
use kagent_core::chat::{ChatTurn, Conversation};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::State;

mod comparison;
pub(crate) mod graph;
pub(crate) mod joint;
pub(crate) mod manuscripts;
pub(crate) mod matrix;
pub(crate) mod panel;
pub(crate) mod screening;
pub(crate) mod subscriptions;
pub(crate) mod transfer;
#[cfg(test)]
pub(crate) fn fixture_comparison(
    conn: &Connection,
    matrix: &str,
    samples: &str,
) -> Result<i64, String> {
    let id = create(conn, "A", 1, "Numerical example")?;
    append_to(
        conn,
        id,
        Observation {
            project: "A",
            session: 1,
            kind: "discovery",
            origin: "fixture-comparison",
            title: "Numerical example",
            legacy: false,
        },
        json!({"datasets":[{"eligibility":"exploratory","databases":["local"],"matrix_sha256":matrix,"samples_sha256":samples}]}),
    )?;
    Ok(id)
}
mod validation;
pub(crate) use validation::citable;
pub(crate) use validation::regression;
pub(crate) mod worker;
pub(crate) use comparison::valid_comparison;

#[cfg(test)]
mod tests;

fn db(e: rusqlite::Error) -> String {
    format!("读写课题档案失败：{e}")
}

fn exists(conn: &Connection, name: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
    .map_err(db)
}

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    if exists(conn, "desktop_study_versions")? && exists(conn, "desktop_study_retired")? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let migrated = exists(&tx, "desktop_study_versions")?;
    tx.execute_batch(include_str!("sql/studies.sql"))
        .map_err(db)?;
    if migrated {
        return tx.commit().map_err(db);
    }
    // An older chat may be shared by several projects. Never infer ownership
    // from the active window, a topic, or the position of a chat in the list.
    let sessions = tx
        .prepare("SELECT id FROM desktop_chat_sessions ORDER BY id")
        .map_err(db)?
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(db)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db)?;
    for session in sessions {
        // Preserve the desktop's ability to open and clear an unreadable legacy chat.
        if let Ok(chat) = sessions::transcript(&tx, session) {
            for turn in chat.history() {
                record_turn(&tx, session, &chat, turn, true)?;
            }
        }
    }
    for (table,sql,kind) in [
        ("desktop_experiment_runs","SELECT project,session_id,run_id FROM desktop_experiment_runs ORDER BY rowid","analysis"),
        ("desktop_hypothesis_plans","SELECT project,session_id,id FROM desktop_hypothesis_plans WHERE body IS NOT NULL ORDER BY rowid","hypothesis")
    ]{
        if !exists(&tx,table)? {continue}
        let mut stmt=tx.prepare(sql).map_err(db)?;
        let mut rows=stmt.query([]).map_err(db)?;
        while let Some(r)=rows.next().map_err(db)?{
            let project:String=r.get(0).map_err(db)?;
            let session=r.get(1).map_err(db)?;
            let id:String=r.get(2).map_err(db)?;
            save_local(&tx,&project,session,&id,kind,true)?;
        }
    }
    tx.commit().map_err(db)
}

fn select(conn: &Connection, project: &str, session: i64, study: i64) -> Result<(), String> {
    conn.execute(
        "INSERT INTO desktop_study_selection(project,session,study) VALUES(?1,?2,?3)
        ON CONFLICT(project,session) DO UPDATE SET study=excluded.study",
        params![project, session, study],
    )
    .map_err(db)?;
    Ok(())
}

pub(crate) fn selected(
    conn: &Connection,
    project: &str,
    session: i64,
    legacy: bool,
) -> Result<Option<i64>, String> {
    // Forks start with a provenance note only. A project-wide default could expose
    // later versions or an unrelated study before the researcher selects one.
    let legacy = legacy || sessions::fork::is_child(conn, session)?;
    conn.query_row(
        "SELECT study FROM desktop_study_selection WHERE project=?1 AND (session=?2 OR
         (?3=0 AND (session=0 OR (SELECT count(*) FROM desktop_studies WHERE project=?1)=1)))
        ORDER BY (session=?2) DESC, (session=0) DESC, study DESC LIMIT 1",
        params![project, session, legacy],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

fn create(conn: &Connection, project: &str, session: i64, title: &str) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO desktop_studies(project,title) VALUES (?1,?2)",
        params![project, title],
    )
    .map_err(db)?;
    let id = conn.last_insert_rowid();
    select(conn, project, session, id)?;
    Ok(id)
}

struct Observation<'a> {
    project: &'a str,
    session: i64,
    kind: &'a str,
    origin: &'a str,
    title: &'a str,
    legacy: bool,
}

fn digest(study: i64, obs: &Observation<'_>, body: &str) -> String {
    let input =
        serde_json::to_vec(&(study, obs.project, obs.session, obs.kind, obs.origin, body)).unwrap();
    format!("{:x}", Sha256::digest(input))
}

fn secret(v: &Value, keys: &CredentialSnapshot) -> bool {
    match v {
        Value::String(s) => keys.contains_key(s),
        Value::Array(a) => a.iter().any(|v| secret(v, keys)),
        Value::Object(o) => o
            .iter()
            .any(|(k, v)| keys.contains_key(k) || secret(v, keys)),
        _ => false,
    }
}

fn append(conn: &Connection, obs: Observation<'_>, data: Value) -> Result<(), String> {
    append_scoped(conn, None, obs, data)
}

// A worker can finish after another conversation or study has been selected.
// It must never inherit that selection or recreate a deleted study.
fn append_to(
    conn: &Connection,
    study: i64,
    obs: Observation<'_>,
    data: Value,
) -> Result<(), String> {
    append_scoped(conn, Some(study), obs, data)
}

fn append_scoped(
    conn: &Connection,
    pinned: Option<i64>,
    obs: Observation<'_>,
    data: Value,
) -> Result<(), String> {
    let Observation {
        project,
        session,
        kind,
        origin,
        title,
        legacy,
    } = obs;
    if project.is_empty() || origin.is_empty() {
        return Ok(());
    }
    if conn.query_row("SELECT EXISTS(SELECT 1 FROM desktop_study_retired WHERE session=?1 AND kind=?2 AND origin=?3)",params![session,kind,origin],|r|r.get::<_,bool>(0)).map_err(db)? {
        return Ok(());
    }
    let previous=conn.query_row(
        "SELECT study,digest FROM desktop_study_versions WHERE project=?1 AND session=?2 AND kind=?3 AND origin=?4 ORDER BY id DESC LIMIT 1",
        params![project,session,kind,origin],|r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional().map_err(db)?;
    let keys = CredentialSnapshot::read();
    let redacted = secret(&data, &keys) || keys.contains_key(title);
    let body = if redacted {
        json!({"hidden":true})
    } else {
        data
    }
    .to_string();
    // The first write pins an operation. A late analysis receipt cannot
    // follow a different study selected while the Linux worker was busy.
    let study = if let Some(id) = pinned {
        if previous.as_ref().is_some_and(|(prior, _)| *prior != id)
            || !conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_studies WHERE project=?1 AND id=?2)",
                    params![project, id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(db)?
        {
            return Err("课题已删除或回执归属与请求不符。".into());
        }
        id
    } else if let Some((id, _)) = &previous {
        *id
    } else {
        let title = if redacted { "课题" } else { title };
        let title: String = title.trim().chars().take(96).collect();
        match selected(conn, project, session, legacy)? {
            Some(id) => {
                select(conn, project, session, id)?;
                id
            }
            None => create(conn, project, session, &title)?,
        }
    };
    let hash = digest(study, &obs, &body);
    if previous.is_some_and(|(_, last)| last == hash) {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO desktop_study_versions(project,study,session,kind,origin,digest,body)
        VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![project, study, session, kind, origin, hash, body],
    )
    .map_err(db)?;
    Ok(())
}

pub(super) fn record_latest(conn: &Connection, chat: &Conversation) -> Result<(), String> {
    if let Some(turn) = chat
        .history()
        .last()
        .filter(|t| t.research_tool.is_some() || t.execution_trace.is_some())
    {
        let session = report_exports::active_session(conn, None)?;
        record_turn(conn, session, chat, turn, false)?;
    }
    Ok(())
}

fn binding_project(chat: &Conversation, origin: &str) -> Option<String> {
    let mut value: Value = serde_json::from_str(chat.review_binding(origin)?).ok()?;
    if value[1] == "continue_from" {
        value = serde_json::from_str(value[0].as_str()?).ok()?;
    }
    let fields = value.as_array()?;
    let index = if fields.len() == 3 { 0 } else { 1 };
    fields.get(index)?.as_str().map(str::to_owned)
}

fn record_turn(
    conn: &Connection,
    session: i64,
    chat: &Conversation,
    turn: &ChatTurn,
    legacy: bool,
) -> Result<(), String> {
    let Some(origin) = turn.request_id.as_deref() else {
        return Ok(());
    };
    if turn.mode == "replay" {
        return Ok(());
    }
    let title = turn.user.as_str();
    if let Some(tool) = &turn.research_tool {
        let binding = binding_project(chat, origin);
        let project = tool
            .source_evidence
            .as_ref()
            .and_then(|s| s.project.as_deref())
            .or_else(|| tool.pubmed_bibliography.as_ref()?.project.as_deref())
            .or(tool.continuation_project.as_deref())
            .or(binding.as_deref());
        if let Some(project) = project.filter(|p| {
            if tool
                .source_evidence
                .as_ref()
                .is_some_and(|s| s.project.as_deref() != Some(*p))
                || tool
                    .pubmed_bibliography
                    .as_ref()
                    .is_some_and(|b| b.project.as_deref() != Some(*p))
                || tool
                    .continuation_project
                    .as_deref()
                    .is_some_and(|s| s != *p)
            {
                return false;
            }
            literature_summary::belongs_to_project(chat, turn, Some(p))
                || tool.pubmed_read.as_ref().is_some_and(|r| {
                    let binding =
                        json!(["pubmed_abstract", p, r.bibliography_request_id, r.source_id])
                            .to_string();
                    chat.review_binding(origin) == Some(binding.as_str())
                })
        }) {
            let projected = serde_json::to_value(crate::chat_receipt::ChatReceipt::from_history(
                turn,
                chat,
                Some(project),
            ))
            .map_err(|e| e.to_string())?;
            let tool = &projected["research_tool"];
            if projected["desk_literature"]["sources"].is_array()
                || tool["source_evidence"]["sources"].is_array()
                || tool["database_searches"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty())
            {
                let mut data = json!({"question":title, "sources":projected["desk_literature"]["sources"],
                    "evidence":tool["source_evidence"], "assessment":projected["claim_assessment"],
                    "searches":tool["database_searches"],"status":tool["status"],
                    "pubmed_read":tool["pubmed_read"],"pubmed_bibliography":tool["pubmed_bibliography"]});
                if turn
                    .execution_trace
                    .as_ref()
                    .is_some_and(|t| t.omitted_steps > 0)
                    && data["evidence"]["facet_trace"].is_object()
                {
                    data["evidence"]["facet_trace"]["complete"] = json!(false);
                }
                append(
                    conn,
                    Observation {
                        project,
                        session,
                        kind: "literature",
                        origin,
                        title,
                        legacy,
                    },
                    data,
                )?;
            }
        }
    }
    if let Some(trace) = &turn.execution_trace {
        let calls: Vec<_> = trace
            .steps
            .iter()
            .filter_map(|s| s.dispatch.as_ref())
            .collect();
        if let Some(project) = calls
            .first()
            .and_then(|c| c.project.as_deref())
            .filter(|p| calls.iter().all(|c| c.project.as_deref() == Some(*p)))
        {
            append(
                conn,
                Observation {
                    project,
                    session,
                    kind: "workflow",
                    origin,
                    title,
                    legacy,
                },
                json!({"question":title,"messages":calls,"omitted_steps":trace.omitted_steps}),
            )?;
        }
    }
    Ok(())
}

// A conversation can switch studies without changing its session or project.
// Check the originating receipt while chat_send holds the session read guard.
pub(crate) async fn verify_literature_origin(
    store: &ChatStore,
    project: &str,
    session: i64,
    origin: &str,
) -> Result<(), String> {
    let (project, origin) = (project.to_owned(), origin.to_owned());
    store
        .run(move |conn| {
            let study = selected(&conn, &project, session, false)?;
            let found: Option<i64> = conn
                .query_row(
                    "SELECT max(id) FROM desktop_study_versions
             WHERE project=?1 AND session=?2 AND kind='literature' AND origin=?3 AND study=?4",
                    params![project, session, origin, study],
                    |r| r.get(0),
                )
                .map_err(db)?;
            let id = found.ok_or("当前课题没有对应的文献回执。请切回原课题或重新检索。")?;
            let page = read(&conn, &project, session, id.checked_add(1), false)?;
            page.versions
                .first()
                .filter(|v| {
                    v.id == id
                        && v.data["validation_warning"].is_null()
                        && v.data["damaged"] != true
                        && v.data["hidden"] != true
                })
                .map(|_| ())
                .ok_or_else(|| "此依据已变更或无法验证，请重新检索。".into())
        })
        .await
}

// Only the newest eligible local pair can be handed off to a locked recipe.
// Never use titles, URLs or the client-provided eligibility as authorization.
pub(crate) fn verify_comparison_in(
    conn: &Connection,
    project: &str,
    session: i64,
    study: i64,
    matrix: &str,
    samples: &str,
    spoken: bool,
) -> Result<(), String> {
    report_exports::active_session(conn, Some(session))?;
    if selected(conn, project, session, false)? != Some(study)
        || worker::status(conn, Some(study))?.paused
    {
        return Err("课题已切换或暂停。".into());
    }
    let id:i64=conn.query_row("SELECT max(id) FROM desktop_study_versions WHERE study=?1 AND project=?2 AND kind='discovery'",
        params![study,project], |r|r.get::<_,Option<i64>>(0)).map_err(db)?.ok_or("当前课题没有数据准入记录。")?;
    let page = read(conn, project, session, Some(id + 1), false)?;
    let row = page
        .versions
        .first()
        .filter(|v| {
            v.id == id
                && v.kind == "discovery"
                && v.data["validation_warning"].is_null()
                && v.data["pending"] != true
        })
        .ok_or("数据版本已失效或仍在检查。")?;
    let eligible = row.data["datasets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| {
            d["eligibility"] == "exploratory"
                && d["databases"]
                    .as_array()
                    .is_some_and(|dbs| dbs.iter().any(|name| name == "local"))
        });
    // A spoken command supplies no row selection. Repeat this check under
    // the reservation transaction in case another worker updated the study.
    if spoken && eligible.clone().count() != 1 {
        return Err("存在多份或缺少可用输入，语音未启动比较。".into());
    }
    let matches = eligible
        .filter(|d| d["matrix_sha256"] == matrix && d["samples_sha256"] == samples)
        .count();
    if matches != 1 || matrix.len() != 64 || samples.len() != 64 {
        return Err("当前数据记录缺失、冲突或未通过两组比较条件。".into());
    }
    Ok(())
}

pub(crate) async fn verify_comparison(
    store: &ChatStore,
    project: &str,
    session: i64,
    study: i64,
    matrix: &str,
    samples: &str,
    spoken: bool,
) -> Result<(), String> {
    let (project, matrix, samples) = (project.to_owned(), matrix.to_owned(), samples.to_owned());
    store
        .run(move |conn| {
            verify_comparison_in(&conn, &project, session, study, &matrix, &samples, spoken)
        })
        .await
}

// Carry forward the exact discovery row selected before a matched run.
// A later discovery with the same files cannot replace this input record.
fn bind_inputs(
    conn: &Connection,
    project: &str,
    session: i64,
    origin: &str,
    data: &mut Value,
) -> Result<(), String> {
    let Some(alias) = data["input"].as_str() else {
        return Ok(());
    };
    let lock = &data["recipe"]["environment_lock"];
    let (Some(matrix), Some(samples)) = (
        lock["inputs"][alias].as_str(),
        lock["companions"]["samples"].as_str(),
    ) else {
        return Ok(());
    };
    let first:Option<(i64,String,String)>=conn.query_row(
        "SELECT study,digest,body FROM desktop_study_versions WHERE project=?1 AND session=?2 AND kind='analysis' AND origin=?3 ORDER BY id LIMIT 1",
        params![project,session,origin],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(db)?;
    if let Some((study, sha, body)) = first {
        let obs = Observation {
            project,
            session,
            kind: "analysis",
            origin,
            title: "",
            legacy: false,
        };
        // Never reconstruct a running job's dependencies from today's discovery.
        // Retain the link even if the parent is now unreadable, so warning()
        // can suppress all of its dependants without discarding the receipt.
        match serde_json::from_str::<Value>(&body) {
            Ok(saved)
                if digest(study, &obs, &body) == sha
                    && saved["input"] == alias
                    && saved["recipe"]["environment_lock"] == *lock =>
            {
                if let Some(edges) = saved.get("evidence") {
                    data["evidence"] = edges.clone();
                }
            }
            _ => data["binding_unverified"] = json!(true),
        }
        return Ok(());
    }
    let Some(study) = selected(conn, project, session, false)? else {
        return Ok(());
    };
    let row: Option<(i64, i64, String, String, String)> = conn
        .query_row(
            "SELECT id,session,origin,digest,body FROM desktop_study_versions
        WHERE study=?1 AND project=?2 AND kind='discovery' ORDER BY id DESC LIMIT 1",
            params![study, project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(db)?;
    if let Some((id, source_session, source, sha, body)) = row {
        let obs = Observation {
            project,
            session: source_session,
            kind: "discovery",
            origin: &source,
            title: "",
            legacy: false,
        };
        if digest(study, &obs, &body) != sha {
            return Ok(());
        }
        let Ok(d) = serde_json::from_str::<Value>(&body) else {
            return Ok(());
        };
        let mut pairs = d["datasets"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, pair)| {
                pair["eligibility"] == "exploratory"
                    && pair["databases"]
                        .as_array()
                        .is_some_and(|dbs| dbs.iter().any(|name| name == "local"))
                    && pair["matrix_sha256"] == matrix
                    && pair["samples_sha256"] == samples
            });
        if let Some((i, _)) = pairs.next() {
            if pairs.next().is_none() {
                data["evidence"] =
                    json!([{"version":id,"digest":sha,"locator":format!("datasets[{i}]")}]);
            }
        }
    }
    Ok(())
}

fn save_local(
    conn: &Connection,
    project: &str,
    session: i64,
    origin: &str,
    kind: &str,
    legacy: bool,
) -> Result<(), String> {
    let (raw,receipt):(String,Option<String>)=conn.query_row(
        if kind=="analysis" {"SELECT spec,receipt FROM desktop_experiment_runs WHERE project=?1 AND session_id=?2 AND run_id=?3"}
        else {"SELECT body,NULL FROM desktop_hypothesis_plans WHERE project=?1 AND session_id=?2 AND id=?3"},
        params![project,session,origin],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db)?;
    let Ok(mut data) = serde_json::from_str::<Value>(&raw) else {
        return Ok(());
    };
    if data["project"] != project || data["session_id"] != session {
        return Ok(());
    }
    if kind == "analysis" {
        if data["run_id"] != origin {
            return Ok(());
        }
        if !legacy {
            bind_inputs(conn, project, session, origin, &mut data)?;
        }
        data["receipt"] = match receipt {
            Some(r) => serde_json::from_str(&r)
                .ok()
                .and_then(|value| crate::agent::experiments::checked_archive_receipt(&raw, value))
                .unwrap_or_else(|| json!({"status":"unverified"})),
            None => Value::Null,
        };
    } else if data["plan_id"] != origin {
        return Ok(());
    }
    let title = data["question"]
        .as_str()
        .or(data["phenomenon"].as_str())
        .or(data["recipe"]["name"].as_str())
        .unwrap_or("课题")
        .to_owned();
    append(
        conn,
        Observation {
            project,
            session,
            kind,
            origin,
            title: &title,
            legacy,
        },
        data,
    )
}

pub(crate) fn record_run(
    conn: &Connection,
    project: &str,
    session: i64,
    id: &str,
) -> Result<(), String> {
    save_local(conn, project, session, id, "analysis", false)
}
pub(crate) fn record_hypothesis(
    conn: &Connection,
    project: &str,
    session: i64,
    id: &str,
) -> Result<(), String> {
    save_local(conn, project, session, id, "hypothesis", false)
}

pub(crate) fn pin_hypothesis(
    conn: &Connection,
    project: &str,
    session: i64,
    origin: &str,
    title: &str,
) -> Result<(), String> {
    append(
        conn,
        Observation {
            project,
            session,
            kind: "hypothesis",
            origin,
            title,
            legacy: false,
        },
        json!({"phenomenon":title,"pending":true}),
    )
}

#[derive(Serialize)]
struct Study {
    id: i64,
    title: String,
}
#[derive(Serialize)]
struct Version {
    id: i64,
    session: i64,
    kind: String,
    origin: String,
    created: String,
    digest: String,
    data: Value,
    // Human opinions are never part of the evidence payload or its digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<validation::PeerReviews>,
}
#[derive(Serialize)]
pub(crate) struct Archive {
    monitor: worker::Monitor,
    studies: Vec<Study>,
    active: Option<i64>,
    revision: i64,
    versions: Vec<Version>,
    more: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Discover {
        id: Option<i64>,
        revision: i64,
        request: String,
        question: String,
    },
    Monitor {
        id: i64,
        revision: i64,
        paused: bool,
    },
    Validate {
        id: i64,
        revision: i64,
        op: validation::Action,
    },
    Create {
        title: String,
    },
    Select {
        id: i64,
    },
    Delete {
        id: i64,
        revision: i64,
    },
}

fn change(conn: &Connection, project: &str, session: i64, action: Change) -> Result<(), String> {
    let id = match action {
        Change::Discover {
            id,
            revision,
            request,
            question,
        } => {
            worker::enqueue(
                conn,
                project,
                session,
                Some((id, revision)),
                &request,
                question.trim(),
            )?;
            return Ok(());
        }
        Change::Monitor {
            id,
            revision,
            paused,
        } => {
            require_current(conn, project, session, id, revision)?;
            conn.execute(
                "INSERT INTO desktop_study_monitor(study,paused) VALUES(?1,?2)
                ON CONFLICT(study) DO UPDATE SET paused=excluded.paused, retry=0",
                params![id, paused],
            )
            .map_err(db)?;
            return Ok(());
        }
        Change::Validate { id, revision, op } => {
            require_current(conn, project, session, id, revision)?;
            // Invalidating evidence must succeed even if a previous briefing
            // is damaged. The worker reconciles this new version after commit.
            return validation::apply(conn, project, session, id, op);
        }
        Change::Create { title } => {
            let title = title.trim();
            if title.is_empty()
                || title.chars().count() > 96
                || title.chars().any(char::is_control)
                || crate::models::contains_provider_key(title)
            {
                return Err("课题名称应为 1 至 96 个字符，不能包含凭据。".into());
            }
            create(conn, project, session, title)?
        }
        Change::Select { id } => {
            if !conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_studies WHERE project=?1 AND id=?2)",
                    params![project, id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(db)?
            {
                return Err("此项目中没有该课题。".into());
            }
            select(conn, project, session, id)?;
            id
        }
        Change::Delete { id, revision } => {
            if selected(conn, project, session, false)? != Some(id) {
                return Err("课题已切换。".into());
            }
            let deleted = conn
                .execute(
                    "DELETE FROM desktop_studies WHERE project=?1 AND id=?2
                AND (SELECT coalesce(max(id),0) FROM desktop_study_versions WHERE study=?2)=?3",
                    params![project, id, revision],
                )
                .map_err(db)?;
            if deleted != 1 {
                return Err("课题已有新记录，请刷新。".into());
            }
            return Ok(());
        }
    };
    // A new conversation inherits this choice. Existing sessions keep their own selection.
    select(conn, project, 0, id)
}

fn require_current(
    conn: &Connection,
    project: &str,
    session: i64,
    study: i64,
    revision: i64,
) -> Result<(), String> {
    let newest: i64 = conn
        .query_row(
            "SELECT coalesce(max(id),0) FROM desktop_study_versions WHERE project=?1 AND study=?2",
            params![project, study],
            |r| r.get(0),
        )
        .map_err(db)?;
    if newest != revision || selected(conn, project, session, false)? != Some(study) {
        return Err("课题或依据版本已更新，请刷新后重试。".into());
    }
    Ok(())
}

fn read(
    conn: &Connection,
    project: &str,
    session: i64,
    before: Option<i64>,
    history: bool,
) -> Result<Archive, String> {
    let keys = CredentialSnapshot::read();
    let studies = conn
        .prepare("SELECT id,title FROM desktop_studies WHERE project=?1 ORDER BY id DESC")
        .map_err(db)?
        .query_map([project], |r| {
            let title: String = r.get(1)?;
            Ok(Study {
                id: r.get(0)?,
                title: if keys.contains_key(&title) {
                    "〔已隐藏〕".into()
                } else {
                    title
                },
            })
        })
        .map_err(db)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db)?;
    let active = selected(conn, project, session, false)?;
    let revision = conn
        .query_row(
            "SELECT coalesce(max(id),0) FROM desktop_study_versions WHERE project=?1 AND study=?2",
            params![project, active],
            |r| r.get(0),
        )
        .map_err(db)?;
    // Reviews advance the optimistic revision, but do not displace evidence,
    // become the latest spoken result, or take up an archive page slot.
    let mut stmt=conn.prepare("SELECT id,session,kind,origin,created,digest,body FROM desktop_study_versions v
        WHERE project=?1 AND study=?2 AND kind!='peer_review' AND (?3 IS NULL OR id<?3)
        AND (?4 OR NOT EXISTS (SELECT 1 FROM desktop_study_versions n WHERE n.project=v.project AND n.session=v.session AND n.kind=v.kind AND n.origin=v.origin AND n.id>v.id AND n.study=v.study))
        ORDER BY id DESC LIMIT 13").map_err(db)?;
    let mut rows = stmt
        .query(params![project, active, before, history])
        .map_err(db)?;
    let mut versions = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    while let Some(row) = rows.next().map_err(db)? {
        let body: String = row.get(6).map_err(db)?;
        if versions.len() == 12 || (!versions.is_empty() && bytes + body.len() > 1024 * 1024) {
            more = true;
            break;
        }
        bytes += body.len();
        let mut v = Version {
            id: row.get(0).map_err(db)?,
            session: row.get(1).map_err(db)?,
            kind: row.get(2).map_err(db)?,
            origin: row.get(3).map_err(db)?,
            created: row.get(4).map_err(db)?,
            digest: row.get(5).map_err(db)?,
            data: Value::Null,
            peer: None,
        };
        let obs = Observation {
            project,
            session: v.session,
            kind: &v.kind,
            origin: &v.origin,
            title: "",
            legacy: false,
        };
        v.data = if active.is_some_and(|id| digest(id, &obs, &body) == v.digest) {
            let data = serde_json::from_str(&body).map_err(|_| "课题档案无法解析。")?;
            if secret(&data, &keys) {
                json!({"hidden":true})
            } else {
                data
            }
        } else {
            json!({"damaged":true})
        };
        versions.push(v);
    }
    if let Some(study) = active {
        validation::annotate(conn, project, study, &mut versions)?;
    }
    Ok(Archive {
        monitor: worker::status(conn, active)?,
        active,
        revision,
        studies,
        versions,
        more,
    })
}

#[tauri::command]
pub(crate) async fn study_archive(
    project_path: String,
    session_id: i64,
    before: Option<i64>,
    history: Option<bool>,
    action: Option<Change>,
    projects: State<'_, ProjectStore>,
    store: State<'_, ChatStore>,
) -> Result<Archive, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = if action.is_some() {
        Some(
            store
                .session_gate
                .try_write()
                .map_err(|_| "正在处理对话，请稍后切换课题。")?,
        )
    } else {
        None
    };
    store
        .run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(if action.is_some() {
                    TransactionBehavior::Immediate
                } else {
                    TransactionBehavior::Deferred
                })
                .map_err(db)?;
            report_exports::active_session(&tx, Some(session_id))?;
            if let Some(action) = action {
                change(&tx, &project_path, session_id, action)?;
            }
            let snapshot = read(
                &tx,
                &project_path,
                session_id,
                before,
                history.unwrap_or(false),
            )?;
            tx.commit().map_err(db)?;
            Ok(snapshot)
        })
        .await
}
