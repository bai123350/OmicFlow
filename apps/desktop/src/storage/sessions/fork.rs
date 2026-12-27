use super::{db_error, read_transcript, ChatStore, Conversation};
use crate::{projects::ProjectStore, storage::report_exports::active_session};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tauri::State;

#[cfg(test)]
mod tests;

pub(crate) fn is_child(c: &Connection, session: i64) -> Result<bool, String> {
    if !c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='desktop_session_forks')",[],|r|r.get::<_,bool>(0)).map_err(db_error)?{
        return Ok(false);
    }
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_session_forks WHERE child=?1)",
        [session],
        |r| r.get(0),
    )
    .map_err(db_error)
}

pub(crate) fn check_control(c: &Connection, task: &str) -> Result<(), String> {
    let session = active_session(c, None)?;
    if is_child(c,session)?&&!c.query_row("SELECT EXISTS(SELECT 1 FROM workspace_research_tasks WHERE session_id=?1 AND task_id=?2 AND kind='plan')",
        params![session,task],|r|r.get::<_,bool>(0)).map_err(db_error)?{
        return Err("探索会话只能干预本会话新建的任务，请切回原会话操作。".into());
    }
    Ok(())
}

const STALE: &str = "会话或可引用的依据已变化，请刷新并重新核对。";
const EFFECTS:&str="父会话已经产生的外部结果仍保留。分叉不会撤销已写入的文件、取消远端作业或重新发送请求。请在父会话查看实际状态。";

fn hash(data: impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).expect("serializable projection"))
    )
}

#[derive(Serialize)]
struct Source {
    study: i64,
    version: i64,
    digest: String,
    description: String,
    findings: Vec<String>,
}

fn passage(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty()
        || text.contains(['\\', '/', '<', '>', '[', ']', '\x60'])
        || text.chars().any(char::is_control)
        || crate::models::contains_provider_key(text)
    {
        return None;
    }
    let output: String = text.chars().take(160).collect();
    Some(if output.len() < text.len() {
        format!("{output}…")
    } else {
        output
    })
}

// Use the first matching immutable receipt, never a later analysis update.
// No provider envelope, user input, command, quote, or file is copied to the child.
fn source(
    c: &Connection,
    project: &str,
    session: i64,
    turn: &kagent_core::chat::ChatTurn,
) -> Result<Option<Source>, String> {
    let Some(origin) = turn.request_id.as_deref().filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let kind = match turn.mode.as_str() {
        "hypothesis_plan" => "hypothesis",
        "registered_experiment" => "analysis",
        "study_discovery" => "discovery",
        "replay" => return Ok(None),
        _ if turn.research_tool.is_some() => "literature",
        _ if turn.execution_trace.is_some() => "workflow",
        _ => return Ok(None),
    };
    let mut stmt = c
        .prepare(
            "SELECT v.id,v.study,v.digest,v.body FROM desktop_study_versions v
        JOIN desktop_studies s ON s.id=v.study AND s.project=v.project
        WHERE v.project=?1 AND v.session=?2 AND v.kind=?3 AND v.origin=?4 AND NOT EXISTS
        (SELECT 1 FROM desktop_study_retired WHERE session=?2 AND kind=?3 AND origin=?4)
        ORDER BY v.id",
        )
        .map_err(db_error)?;
    let mut rows = stmt
        .query(params![project, session, kind, origin])
        .map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let version: i64 = row.get(0).map_err(db_error)?;
        let study: i64 = row.get(1).map_err(db_error)?;
        let digest: String = row.get(2).map_err(db_error)?;
        let body: String = row.get(3).map_err(db_error)?;
        if hash((study, project, session, kind, origin, &body)) != digest {
            return Ok(None);
        }
        let Ok(data) = serde_json::from_str::<Value>(&body) else {
            return Ok(None);
        };
        if !data.is_object() || data["hidden"] == true {
            return Ok(None);
        }
        if kind == "hypothesis" && data["pending"] == true {
            continue;
        }
        let mut findings = Vec::new();
        let description = match kind {
            "hypothesis" => {
                if data["plan_id"] != origin
                    || data["project"] != project
                    || data["session_id"] != session
                {
                    return Ok(None);
                }
                let Some(items) = data["explanations"].as_array() else {
                    return Ok(None);
                };
                for item in items.iter().take(4) {
                    if let Some(text) = item["explanation"].as_str().and_then(passage) {
                        if !turn.user.contains(&text) {
                            findings.push(text);
                        }
                    }
                }
                format!("生成 {} 项候选解释，尚需验证", items.len())
            }
            "analysis" => "登记实验，执行与结果仍归父会话".into(),
            "discovery" => "登记联合检索，后续进展留在原课题".into(),
            "literature" => {
                let n = data["sources"]
                    .as_array()
                    .or_else(|| data["evidence"]["sources"].as_array())
                    .map(Vec::len);
                n.map_or_else(|| "检索来源".into(), |n| format!("检索到 {n} 个来源条目"))
            }
            _ => format!(
                "工作流记录 {} 次分工",
                data["messages"].as_array().map_or(0, Vec::len)
            ),
        };
        return Ok(Some(Source {
            study,
            version,
            digest,
            description,
            findings,
        }));
    }
    Ok(None)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    List,
    Preview {
        ordinal: usize,
        reference: bool,
        findings: bool,
    },
    Create {
        ordinal: usize,
        reference: bool,
        findings: bool,
        digest: String,
        creation: String,
    },
}

fn apply(c: &Connection, project: &str, parent: i64, request: Request) -> Result<Value, String> {
    active_session(c, Some(parent))?;
    let (chat, offset) = match read_transcript(c, parent) {
        Ok(full) => (full, 0usize),
        Err(_) => {
            // A damaged archived prefix is not proof that this is the first turn.
            // Continue with the live tail, preserving original ordinal numbers.
            let omitted = c
                .query_row(
                    "SELECT count(*) FROM desktop_chat_archive WHERE session_id=?1",
                    [parent],
                    |r| r.get::<_, usize>(0),
                )
                .map_err(db_error)?;
            (super::session_tail(c, parent)?, omitted)
        }
    };
    let history = chat.history();
    let mut counts = BTreeMap::new();
    for id in history.iter().filter_map(|t| t.request_id.as_ref()) {
        *counts.entry(id).or_insert(0usize) += 1;
    }
    let verified = |index: usize| {
        let turn = &history[index];
        if turn
            .request_id
            .as_ref()
            .is_none_or(|id| counts.get(id) != Some(&1))
        {
            return Ok(None);
        }
        source(c, project, parent, turn)
    };
    let (ordinal, reference, findings, confirm) = match request {
        Request::List => {
            let mut points = Vec::new();
            for index in (0..history.len()).rev() {
                let description = verified(index)?.map(|s| s.description);
                points.push(json!({"ordinal":offset+index+1,"description":description}));
            }
            let (tasks,files):(usize,usize)=c.query_row(
                "SELECT (SELECT count(*) FROM workspace_research_tasks WHERE session_id=?1 AND project=?2),
                (SELECT count(*) FROM research_report_exports WHERE session_id=?1 AND project=?2 AND sha256 IS NOT NULL)",
                params![parent,project],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db_error)?;
            let effects =
                format!("{EFFECTS} 父会话当前有 {tasks} 条任务登记、{files} 条报告导出记录。");
            return Ok(json!({"points":points,"effects":effects}));
        }
        Request::Preview {
            ordinal,
            reference,
            findings,
        } => (ordinal, reference, findings, None),
        Request::Create {
            ordinal,
            reference,
            findings,
            digest,
            creation,
        } => (ordinal, reference, findings, Some((digest, creation))),
    };
    if ordinal <= offset || ordinal > history.len() + offset {
        return Err(STALE.into());
    }
    let title = format!("另开探索 · 会话 #{parent} 第 {ordinal} 轮");
    let mut lines = Vec::new();
    let mut sources = Vec::new();
    for index in 0..ordinal - offset {
        if let Some(item) = verified(index)? {
            let mut line = format!("第 {} 轮 · {}", offset + index + 1, item.description);
            if reference {
                line.push_str(&format!(
                    "（原课题 #{}，版本 #{}）",
                    item.study, item.version
                ));
            }
            if findings {
                for text in &item.findings {
                    line.push_str(&format!("\n  - {text}"));
                }
            }
            lines.push(line);
            sources.push((index, item.digest));
        }
    }
    let omitted = ordinal - sources.len();
    // The prefix is a local provenance note. The child starts without any dispatch
    // cursor, executable receipt, dialogue binding, provider request or job identity.
    let mut summary=format!("来源摘要 · 父会话 #{parent}，截至第 {ordinal} 轮。仅列出可核实记录，未重建历史运行状态。缺少可核实来源的 {omitted} 轮已略过。");
    if lines.len() > 16 {
        summary.push_str("\n仅展示最近 16 条可核实摘要。");
    }
    for line in lines.iter().skip(lines.len().saturating_sub(16)) {
        summary.push_str("\n\n");
        summary.push_str(line);
    }
    summary.push_str("\n\n");
    summary.push_str(EFFECTS);
    let digest = hash((
        project,
        parent,
        ordinal,
        reference,
        findings,
        &history[..ordinal - offset],
        sources,
        &summary,
    ));
    let Some((expected, creation)) = confirm else {
        return Ok(json!({"summary":summary,"digest":digest}));
    };
    if expected != digest || !kagent_core::agent::valid_request_id(&creation) {
        return Err(STALE.into());
    }
    if let Some((child, prior)) = c
        .query_row(
            "SELECT child,digest FROM desktop_session_forks WHERE creation=?1",
            [&creation],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(db_error)?
    {
        if prior != digest {
            return Err(STALE.into());
        }
        return Ok(json!({"id":child}));
    }
    let mut child = Conversation::default();
    child.record_memory(&title, summary);
    let body = serde_json::to_string(&child).map_err(|e| e.to_string())?;
    c.execute(
        "INSERT INTO desktop_chat_sessions(title,snapshot) VALUES(?1,?2)",
        params![title, body],
    )
    .map_err(db_error)?;
    let id = c.last_insert_rowid();
    crate::models::picker::bindings::bind_new(c, id)?;
    c.execute("INSERT INTO desktop_session_forks(child,parent,ordinal,project,digest,creation) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id,parent,ordinal,project,digest,creation]).map_err(db_error)?;
    Ok(json!({"id":id}))
}

#[tauri::command]
pub(crate) async fn fork_session(
    project_path: String,
    session_id: i64,
    request: Request,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<Value, String> {
    projects.registered_name(project_path.clone()).await?;
    let _guard = store.session_gate.read().await;
    store
        .run(move |mut c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let result = apply(&tx, &project_path, session_id, request)?;
            tx.commit().map_err(db_error)?;
            Ok(result)
        })
        .await
}
