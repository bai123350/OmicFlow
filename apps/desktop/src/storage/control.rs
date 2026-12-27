//! Durable user interventions for one bound research plan.
use super::{
    chat::ChatStore,
    decision::{self, DecisionView},
    evidence::{self, JobEvidence},
    jobs,
    mixed::{self, MixedPlan},
};
use crate::models::{catalog::ModelProvider, ModelSelection};
use kagent_core::{
    agent::{
        decision::Checkpoint,
        intervention::{metric_additions, ControlAction},
    },
    chat::ChatTurn,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::collections::BTreeMap;

mod cancel;
#[cfg(test)]
mod tests;

fn db(e: rusqlite::Error) -> String {
    format!("访问科研任务控制记录失败：{e}")
}

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    fn installed(conn: &Connection) -> Result<bool, String> {
        conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='research_controls')",[],|r|r.get(0)).map_err(db)
    }
    if installed(conn)? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    if !installed(&tx)? {
        tx.execute_batch(include_str!("sql/control.sql"))
            .map_err(db)?;
    }
    tx.commit().map_err(db)
}

#[derive(Debug, Serialize)]
pub(crate) struct ControlEvent {
    pub revision: i64,
    pub action: String,
    pub text: String,
    pub at_ms: i64,
}

#[derive(Debug, Serialize)]
pub(crate) struct ControlView {
    pub state: String,
    pub revision: i64,
    pub events: Vec<ControlEvent>,
    pub sealed: bool,
}

pub(super) fn state(conn: &Connection, id: &str) -> Result<(String, i64), String> {
    Ok(conn
        .query_row(
            "SELECT state,revision FROM research_controls WHERE plan_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?
        .unwrap_or_else(|| ("active".into(), 0)))
}

pub(super) fn require_active(conn: &Connection, id: &str) -> Result<(), String> {
    if state(conn, id)?.0 != "active" {
        return Err("任务已暂停或取消，请刷新任务状态。".into());
    }
    Ok(())
}

pub(super) fn sealed(current: &str, plan: &MixedPlan, view: Option<&DecisionView>) -> bool {
    use kagent_core::agent::{
        decision::{missing_metrics, DecisionStatus},
        mixed::verified_complete,
    };
    if current != "active" {
        return current == "cancelled";
    }
    match view {
        Some(view) if view.model.provider != ModelProvider::Local => {
            view.checkpoint.status == DecisionStatus::Completed
                && view.checkpoint.verified(&plan.steps)
        }
        Some(view) => {
            verified_complete(&plan.steps)
                && missing_metrics(&plan.steps, &view.checkpoint.required_metrics).is_empty()
        }
        None => verified_complete(&plan.steps),
    }
}
fn read(
    conn: &Connection,
    id: &str,
    plan: &MixedPlan,
    decision: Option<&DecisionView>,
) -> Result<ControlView, String> {
    let (state, revision) = state(conn, id)?;
    let mut stmt=conn.prepare("SELECT revision,action,text,at_ms FROM research_control_events WHERE plan_id=?1 ORDER BY revision").map_err(db)?;
    let events = stmt
        .query_map([id], |r| {
            Ok(ControlEvent {
                revision: r.get(0)?,
                action: r.get(1)?,
                text: r.get(2)?,
                at_ms: r.get(3)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let sealed = sealed(&state, plan, decision);
    Ok(ControlView {
        state,
        revision,
        events,
        sealed,
    })
}

fn current_view(conn: &Connection, id: &str) -> Result<ControlView, String> {
    let plan = mixed::read_plan(conn, id)?.ok_or("未找到研究计划。")?;
    read(conn, id, &plan, decision::read(conn, id)?.as_ref())
}

pub(super) fn requirements(conn: &Connection, id: &str) -> Result<Vec<String>, String> {
    let mut stmt=conn.prepare("SELECT text FROM research_control_events WHERE plan_id=?1 AND action='supplement' ORDER BY revision").map_err(db)?;
    let rows = stmt.query_map([id], |r| r.get(0)).map_err(db)?;
    rows.collect::<rusqlite::Result<_>>().map_err(db)
}

fn append(
    conn: &Connection,
    id: &str,
    next: &str,
    action: &str,
    text: &str,
    request: Option<&str>,
) -> Result<(), String> {
    conn.execute("INSERT INTO research_controls(plan_id,state,revision) VALUES(?1,?2,1)
         ON CONFLICT(plan_id) DO UPDATE SET state=excluded.state,revision=research_controls.revision+1",params![id,next]).map_err(db)?;
    conn.execute(
        "INSERT INTO research_control_events(plan_id,revision,action,text,request)
         SELECT plan_id,revision,?2,?3,?4 FROM research_controls WHERE plan_id=?1",
        params![id, action, text, request],
    )
    .map_err(db)?;
    Ok(())
}

fn change(
    conn: &Connection,
    id: &str,
    expected: Option<i64>,
    action: ControlAction,
    detail: &str,
    request: &str,
) -> Result<ControlView, String> {
    let detail = detail.trim();
    if request.trim().is_empty() {
        return Err("干预请求缺少编号。".into());
    }
    let prior: Option<(String, String, String)> = conn
        .query_row(
            "SELECT plan_id,action,text FROM research_control_events WHERE request=?1",
            [request],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db)?;
    if let Some((plan, kind, text)) = prior {
        if plan != id || kind != action.as_str() || text != detail {
            return Err("同一干预编号不能更改任务或内容。".into());
        }
        return current_view(conn, id);
    }
    let plan = mixed::read_plan(conn, id)?.ok_or("未找到研究计划。")?;
    let (current, revision) = state(conn, id)?;
    if expected.is_some_and(|v| v != revision) {
        return Err("研究任务已更新，请刷新后再操作。".into());
    }
    let next = match (current.as_str(), action) {
        ("active", ControlAction::Pause) => "paused",
        ("paused", ControlAction::Resume) => "active",
        ("active" | "paused", ControlAction::Cancel) => "cancelling",
        ("active" | "paused", ControlAction::Supplement) => current.as_str(),
        _ => return Err("当前任务状态不允许此操作。".into()),
    };
    let mut view = decision::read(conn, id)?;
    if sealed(&current, &plan, view.as_ref()) {
        return Err("已结束的研究计划已封存。请创建新任务。".into());
    }
    if action == ControlAction::Supplement {
        if detail.is_empty()
            || detail.len() > 1024
            || detail.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err("补充要求须为 1 至 1024 字节的文本。".into());
        }
        if requirements(conn, id)?.len() >= 16 {
            return Err("此任务已记录 16 条补充要求。".into());
        }
        let fields = metric_additions(detail)?;
        if view.is_none() {
            let (settings, _) =
                super::research_settings::agent_settings(conn, Some(&plan.project))?;
            let checkpoint = Checkpoint::adopt(settings.max_iterations, &plan.steps)?;
            decision::create(conn, id, &ModelSelection::local(), &checkpoint)?;
            view = decision::read(conn, id)?;
        }
        let saved = view.as_mut().ok_or("缺少任务决策状态。")?;
        for field in fields {
            if !saved.checkpoint.required_metrics.contains(&field) {
                saved.checkpoint.required_metrics.push(field);
            }
        }
        if saved.checkpoint.required_metrics.len() > 16 {
            return Err("任务最多可要求 16 个指标列。".into());
        }
        saved.checkpoint.supplement();
    } else if !detail.is_empty() {
        return Err("此干预操作不接受附加文本。".into());
    }
    // Fence every previously issued model token and every stale clarification.
    if let Some(mut view) = view {
        view.checkpoint.discard_stale();
        decision::save(conn, id, &mut view)?;
    }
    append(conn, id, next, action.as_str(), detail, Some(request))?;
    if action == ControlAction::Resume {
        mixed::resume_bibliography(conn, &plan)?;
    }
    if action == ControlAction::Cancel {
        cancel::request(conn, id)?;
    }
    current_view(conn, id)
}

pub(crate) type ResearchSnapshot = (
    MixedPlan,
    Option<DecisionView>,
    ControlView,
    BTreeMap<String, JobEvidence>,
    BTreeMap<String, kagent_core::agent::comparison::BoundExperiment>,
);

// Both views reconcile against their read snapshot. Only the worker persists transitions.
pub(super) fn current_decision(
    conn: &Connection,
    plan: &MixedPlan,
) -> Result<Option<DecisionView>, String> {
    let mut decision = decision::read(conn, &plan.id)?;
    if let Some(view) = decision.as_mut() {
        view.checkpoint.reconcile(&plan.steps);
    }
    Ok(decision)
}

pub(super) fn snapshot(tx: &Connection, id: &str) -> Result<Option<ResearchSnapshot>, String> {
    let Some(plan) = mixed::read_plan(tx, id)? else {
        return Ok(None);
    };
    let decision = current_decision(tx, &plan)?;
    let controls = read(tx, id, &plan, decision.as_ref())?;
    let mut logs = BTreeMap::new();
    let mut stmt = tx
        .prepare("SELECT operation FROM bound_research_jobs WHERE plan_id=?1")
        .map_err(db)?;
    for operation in stmt
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(db)?
    {
        let id = operation.map_err(db)?;
        let evidence = evidence::read_cached(tx, &id)?;
        logs.insert(id, evidence);
    }
    let artifacts = super::artifacts::read(tx, id)?;
    Ok(Some((plan, decision, controls, logs, artifacts)))
}

impl ChatStore {
    pub(crate) async fn research_snapshot(
        &self,
        id: String,
    ) -> Result<Option<ResearchSnapshot>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            super::sessions::fork::check_control(&tx, &id)?;
            snapshot(&tx, &id)
        })
        .await
    }

    pub(crate) async fn intervene(
        &self,
        id: String,
        expected: Option<i64>,
        action: ControlAction,
        detail: String,
        request: String,
    ) -> Result<ControlView, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            super::sessions::fork::check_control(&tx, &id)?;
            let view = change(&tx, &id, expected, action, &detail, &request)?;
            tx.commit().map_err(db)?;
            Ok(view)
        })
        .await
    }

    pub(crate) async fn intervene_chat(
        &self,
        id: String,
        expected: Option<i64>,
        action: ControlAction,
        detail: String,
        question: String,
        request: String,
    ) -> Result<ChatTurn, String> {
        let session = self.turn_session;
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            super::report_exports::active_session(&tx, session)?;
            super::sessions::fork::check_control(&tx, &id)?;
            if let Some(turn) = jobs::previous(&tx, &request, &question)? {
                return Ok(turn);
            }
            let view = change(&tx, &id, expected, action, &detail, &request)?;
            let (revision, mut conversation) = super::chat::load_snapshot(&tx)?;
            let status = match view.state.as_str() {
                "paused" => "已暂停",
                "cancelling" => "取消待确认",
                "cancelled" => "已取消",
                _ => "活动中",
            };
            let turn = conversation.record_job_report(
                &question,
                format!(
                    "{}已记录。任务 {id} · {status} · 控制修订 {}",
                    action.label(),
                    view.revision
                ),
            );
            jobs::insert_turn(&tx, revision, &mut conversation, &turn, &request)?;
            tx.commit().map_err(db)?;
            Ok(turn)
        })
        .await
    }
}
