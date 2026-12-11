//! A variant is a new runnable plan; only its immutable parent link and change are shared.
use super::{
    chat::ChatStore,
    control::{self, ResearchSnapshot},
    decision::{self, DecisionView},
    jobs,
    mixed::{self, MixedPlan, ResearchPlanRegistration},
    report_exports, sessions,
};
use kagent_core::{
    agent::{decision::missing_metrics, memory::ProjectScope, mixed::verified_metric_stats},
    chat::ChatTurn,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VariantTarget {
    pub ordinal: usize,
    pub workdir: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VariantChanges {
    pub variable: String,
    pub baseline_value: String,
    pub variant_value: String,
    pub reason: String,
    pub targets: Vec<VariantTarget>,
}

#[derive(Serialize)]
pub(crate) struct VariantRecord {
    pub parent_id: String,
    pub child_id: String,
    pub changes: VariantChanges,
    pub state: &'static str,
    pub failure: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct ExperimentFamily {
    pub can_derive: bool,
    pub parent: Option<VariantRecord>,
    pub children: Vec<VariantRecord>,
}

pub(crate) struct PlanReportSnapshot {
    pub current: ResearchSnapshot,
    pub family: ExperimentFamily,
    pub baseline: Option<ResearchSnapshot>,
}

impl PlanReportSnapshot {
    pub(crate) fn standalone(current: ResearchSnapshot) -> Self {
        Self {
            current,
            family: ExperimentFamily::default(),
            baseline: None,
        }
    }
}

fn db(e: rusqlite::Error) -> String {
    format!("读取实验变体记录失败：{e}")
}

/// Legacy plans predate task ownership rows. Only the session that retained that plan may adopt it.
fn owned(conn: &Connection, plan: &MixedPlan, session: i64) -> Result<bool, String> {
    let binding: Option<(i64,String)> = conn.query_row(
        "SELECT session_id,project FROM workspace_research_tasks WHERE task_id=?1 AND kind='plan'",
        [&plan.id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(db)?;
    if let Some((owner, project)) = binding {
        return Ok(owner == session && project == plan.project);
    }
    let chat = sessions::transcript(conn, session)?;
    Ok(chat.project_plan(&plan.project) == Some(plan.id.as_str())
        || chat.history().iter().chain(chat.latest_task()).any(|t| {
            t.mode == "research_plan" && t.request_id.as_deref() == Some(plan.id.as_str())
        }))
}

/// A terminal job's output is the diagnostic. Its stored reason can still
/// describe the *successful* directory preflight that preceded dispatch.
pub(crate) fn failure_detail(step: &mixed::MixedStep) -> Option<String> {
    if !matches!(
        step.state.as_str(),
        "failed" | "blocked" | "cancelled" | "unknown"
    ) {
        return None;
    }
    let excerpt = |value: &str| {
        let value = value.trim();
        let short = crate::research::byte_prefix(value, 900);
        if short.len() == value.len() {
            short.to_owned()
        } else {
            format!("{short}…")
        }
    };
    if let Some(code) = step.exit_code.filter(|code| *code != 0) {
        let output = step.evidence.trim();
        let stderr = output
            .rsplit_once("\n[stderr] ")
            .map(|(_, tail)| tail)
            .or_else(|| output.strip_prefix("[stderr] "));
        let diagnostic = stderr
            .and_then(|s| s.split("\n[stdout] ").next())
            .unwrap_or(output);
        return Some(if diagnostic.trim().is_empty() {
            format!("退出码 {code} · 未留存诊断输出。")
        } else {
            format!("退出码 {code} · {}", excerpt(diagnostic))
        });
    }
    let detail = if step.reason.trim().is_empty() {
        &step.evidence
    } else {
        &step.reason
    };
    (!detail.trim().is_empty()).then(|| excerpt(detail))
}

fn status(
    plan: &MixedPlan,
    control: &str,
    decision: Option<&DecisionView>,
) -> (&'static str, Option<String>) {
    match control {
        "cancelled" => return ("cancelled", Some("任务已取消。".into())),
        "cancelling" => return ("running", Some("等待取消回执。".into())),
        "paused" => return ("blocked", Some("任务已暂停。".into())),
        "active" => (),
        _ => return ("unknown", None),
    }
    let steps = &plan.steps;
    if steps.iter().any(|s| s.state == "unknown") {
        return ("unknown", None);
    }
    let failed = steps.iter().find(|s| {
        s.kind == "metrics" && matches!(s.state.as_str(), "failed" | "blocked" | "cancelled")
    });
    let failure = failed.map(|s| {
        format!(
            "{} {} · {}",
            s.host,
            s.workdir,
            failure_detail(s).unwrap_or_else(|| "指标步骤未成功。".into())
        )
    });
    if let Some(d) =
        decision.filter(|d| d.model.provider != crate::models::catalog::ModelProvider::Local)
    {
        use kagent_core::agent::decision::DecisionStatus;
        if d.in_flight {
            return ("running", failure);
        }
        match d.checkpoint.status {
            DecisionStatus::Completed if d.checkpoint.verified(steps) => (),
            DecisionStatus::BudgetExhausted
            | DecisionStatus::NoProgress
            | DecisionStatus::ModelError => {
                return (
                    "failed",
                    failure.or_else(|| {
                        Some(crate::research::byte_prefix(&d.checkpoint.detail, 900).into())
                    }),
                )
            }
            DecisionStatus::NeedsClarification => {
                return (
                    "blocked",
                    failure.or_else(|| Some("等待回答科研计划的澄清问题。".into())),
                )
            }
            _ => return ("running", failure),
        }
    }
    if steps.iter().any(|s| {
        !matches!(
            s.state.as_str(),
            "succeeded" | "failed" | "blocked" | "cancelled"
        )
    }) {
        return (
            if steps.iter().all(|s| s.state == "waiting") {
                "queued"
            } else {
                "running"
            },
            failure,
        );
    }
    if failure.is_some() {
        return ("failed", failure);
    }
    if !steps.iter().any(|s| s.kind == "metrics")
        || steps
            .iter()
            .filter(|s| s.kind == "metrics")
            .any(|s| verified_metric_stats(s).is_none())
    {
        return ("failed", Some("指标步骤缺少可核验的成功回执。".into()));
    }
    if let Some(d) = decision {
        if !missing_metrics(steps, &d.checkpoint.required_metrics).is_empty() {
            return ("failed", Some("指标回执缺少计划要求的指标列。".into()));
        }
    }
    ("succeeded", None)
}

pub(super) fn with_family(
    conn: &Connection,
    current: ResearchSnapshot,
    session: i64,
) -> Result<PlanReportSnapshot, String> {
    if !owned(conn, &current.0, session)? {
        return Ok(PlanReportSnapshot::standalone(current));
    }
    let plan = &current.0;
    let mut family = ExperimentFamily {
        can_derive: status(plan, &current.2.state, current.1.as_ref()).0 == "succeeded",
        ..Default::default()
    };
    let mut baseline = None;
    let mut stmt = conn
        .prepare(
            "SELECT parent_id, child_id, changes FROM experiment_variants
        WHERE child_id=?1 OR parent_id=?1 ORDER BY rowid",
        )
        .map_err(db)?;
    let links = stmt
        .query_map([&plan.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db)?;
    for edge in links {
        let (parent_id, child_id, json) = edge.map_err(db)?;
        let is_parent = child_id == plan.id;
        let other_id = if is_parent { &parent_id } else { &child_id };
        let Some(other) = mixed::read_plan(conn, other_id)? else {
            continue;
        };
        if other.project != plan.project || !owned(conn, &other, session)? {
            continue;
        }
        let (state, failure) = if is_parent {
            status(plan, &current.2.state, current.1.as_ref())
        } else {
            status(
                &other,
                &control::state(conn, other_id)?.0,
                decision::read(conn, other_id)?.as_ref(),
            )
        };
        let edge = VariantRecord {
            parent_id,
            child_id,
            changes: serde_json::from_str(&json).map_err(|e| e.to_string())?,
            state,
            failure,
        };
        if is_parent {
            baseline = control::snapshot(conn, &edge.parent_id)?;
            family.parent = Some(edge);
        } else {
            family.children.push(edge);
        }
    }
    Ok(PlanReportSnapshot {
        current,
        family,
        baseline,
    })
}

impl ChatStore {
    pub(crate) async fn report_snapshot_for_export(
        &self,
        id: String,
        project: String,
        session: Option<i64>,
    ) -> Result<Option<PlanReportSnapshot>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            let active = report_exports::active_session(&tx, session)?;
            export_snapshot(&tx, &id, &project, active)
        })
        .await
    }
    pub(crate) async fn plan_report_snapshot(
        &self,
        id: String,
        session: i64,
        project: String,
    ) -> Result<Option<PlanReportSnapshot>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            report_exports::active_session(&tx, Some(session))?;
            let Some(plan) = control::snapshot(&tx, &id)? else {
                return Ok(None);
            };
            if plan.0.project != project || !owned(&tx, &plan.0, session)? {
                return Ok(None);
            }
            with_family(&tx, plan, session).map(Some)
        })
        .await
    }

    pub(crate) async fn derive_experiment(
        &self,
        project: String,
        session_id: i64,
        parent_id: String,
        request_id: String,
        mut changes: VariantChanges,
    ) -> Result<ChatTurn, String> {
        if !kagent_core::agent::valid_request_id(&request_id) || parent_id == request_id {
            return Err("实验变体需要独立的有效请求编号。".into());
        }
        for (value, limit) in [
            (&changes.variable, 128),
            (&changes.baseline_value, 512),
            (&changes.variant_value, 512),
            (&changes.reason, 1024),
        ] {
            if value.trim().is_empty()
                || value.chars().count() > limit
                || value.chars().any(char::is_control)
            {
                return Err("请填写有效的变更变量、前后值及原因。".into());
            }
        }
        if changes.baseline_value.trim() == changes.variant_value.trim() {
            return Err("变体值应与基线值不同。".into());
        }
        changes.targets.sort_by_key(|t| t.ordinal);
        let keys = crate::models::CredentialSnapshot::read();
        let descriptions = [
            changes.variable.as_str(),
            &changes.baseline_value,
            &changes.variant_value,
            &changes.reason,
        ];
        if descriptions
            .into_iter()
            .chain(changes.targets.iter().map(|t| t.workdir.as_str()))
            .any(|value| keys.contains_key(value))
        {
            return Err("实验变更说明或目录包含凭据。".into());
        }
        let spec = serde_json::to_string(&changes).map_err(|e| e.to_string())?;
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let turn = insert_variant(
                &tx,
                project,
                session_id,
                &parent_id,
                &request_id,
                &changes,
                &spec,
            )?;
            tx.commit().map_err(db)?;
            Ok(turn)
        })
        .await
    }
}

fn insert_variant(
    tx: &rusqlite::Transaction<'_>,
    project: String,
    session_id: i64,
    parent_id: &str,
    request_id: &str,
    changes: &VariantChanges,
    spec: &str,
) -> Result<ChatTurn, String> {
    report_exports::active_session(tx, Some(session_id))?;
    let parent = mixed::read_plan(tx, parent_id)?.ok_or("未找到基线实验。")?;
    if parent.project != project || !owned(tx, &parent, session_id)? {
        return Err("请从基线实验所属的项目和会话创建变体。".into());
    }
    let question = format!(
        "派生对照实验 {parent_id} · {}：{} → {}",
        changes.variable, changes.baseline_value, changes.variant_value
    );
    if let Some(old) = jobs::previous(tx, request_id, &question)? {
        let matches: bool = tx
            .query_row(
                "SELECT EXISTS (
                SELECT 1 FROM experiment_variants v
                JOIN workspace_research_tasks t ON t.task_id=v.child_id
                WHERE v.child_id=?1 AND v.parent_id=?2 AND v.changes=?3
                  AND t.session_id=?4 AND t.project=?5
            )",
                params![request_id, parent_id, spec, session_id, project],
                |r| r.get(0),
            )
            .map_err(db)?;
        return if matches {
            Ok(old)
        } else {
            Err("该编号已用于其他实验或变更内容。".into())
        };
    }
    let decision = decision::read(tx, parent_id)?;
    let (control_state, _) = control::state(tx, parent_id)?;
    let (parent_state, _) = status(&parent, &control_state, decision.as_ref());
    if parent_state != "succeeded" {
        return Err("基线实验尚未完成指标核验，无法派生对照实验。".into());
    }
    let metrics: Vec<_> = parent
        .steps
        .iter()
        .filter(|s| s.kind == "metrics")
        .collect();
    if metrics.len() != changes.targets.len() {
        return Err("请为每个指标步骤指定变体目录。".into());
    }
    let mut targets = Vec::new();
    let mut changed = false;
    for (original, target) in metrics.into_iter().zip(&changes.targets) {
        if target.ordinal != original.ordinal
            || !target.workdir.starts_with('/')
            || target.workdir.starts_with("//")
            || target.workdir.contains('\\')
            || ProjectScope::checked(&original.host, &target.workdir).is_none()
        {
            return Err("变体目录须与原指标步骤一一对应，并使用 Linux 绝对路径。".into());
        }
        changed |= original
            .workdir
            .split('/')
            .filter(|s| !s.is_empty())
            .ne(target.workdir.split('/').filter(|s| !s.is_empty()));
        targets.push((
            original.host.clone(),
            target.workdir.clone(),
            original.helper.clone(),
        ));
    }
    if !changed {
        return Err("至少为一个节点选择保存变体结果的新目录。".into());
    }
    // Pin legacy ownership while it is provable from the original transcript.
    tx.execute(
        "INSERT OR IGNORE INTO workspace_research_tasks(task_id,session_id,project,kind)
         VALUES(?1,?2,?3,'plan')",
        params![parent_id, session_id, project],
    )
    .map_err(db)?;
    let (revision, mut conversation) = super::chat::load_snapshot(tx)?;
    let answer = format!(
        "已登记对照实验 {request_id}。\n基线实验：{parent_id}\n变更原因：{}\n按变体目录采集指标结果。",
        changes.reason
    );
    let turn = conversation.record_research_plan(request_id, &question, answer);
    let required_metrics = decision
        .as_ref()
        .map(|d| d.checkpoint.required_metrics.clone())
        .unwrap_or_default();
    let config = decision.map(|d| (d.model, d.checkpoint.limit));
    mixed::insert_plan(
        tx,
        revision,
        conversation,
        &turn,
        ResearchPlanRegistration {
            databases: parent
                .steps
                .iter()
                .find_map(|step| step.bibliography.as_ref())
                .map_or_else(
                    kagent_core::agent::mixed::Database::default_selection,
                    |b| b.databases.clone(),
                ),
            topic: parent.topic,
            goal: parent.goal,
            project,
            targets,
            config,
            required_metrics,
        },
    )?;
    tx.execute(
        "INSERT INTO experiment_variants(child_id,parent_id,changes) VALUES(?1,?2,?3)",
        params![request_id, parent_id, spec],
    )
    .map_err(db)?;
    Ok(turn)
}

pub(super) fn export_snapshot(
    conn: &Connection,
    id: &str,
    project: &str,
    session: i64,
) -> Result<Option<PlanReportSnapshot>, String> {
    let Some(snapshot) = control::snapshot(conn, id)? else {
        return Ok(None);
    };
    if snapshot.0.project != project {
        return Err("请在该研究计划所属的项目中导出报告。".into());
    }
    with_family(conn, snapshot, session).map(Some)
}

#[cfg(test)]
mod tests;
