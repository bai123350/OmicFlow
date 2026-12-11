//! Persistent branches of a mixed research task. Remote execution and output
//! remain owned by the existing jobs ledger, referenced by operation identity.
use super::{
    chat::ChatStore,
    jobs::{self, Binding},
};
pub(crate) use kagent_core::agent::mixed::MixedStep;
use kagent_core::agent::mixed::{bibliography::Record, Bibliography, Database};
use kagent_core::{
    chat::{ChatTurn, Conversation},
    dispatch::JobKind,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct MixedPlan {
    pub id: String,
    pub topic: String,
    pub goal: String,
    pub project: String,
    pub steps: Vec<MixedStep>,
}

pub(crate) struct ResearchPlanRegistration {
    pub databases: Vec<Database>,
    pub topic: String,
    pub goal: String,
    pub project: String,
    pub targets: Vec<(String, String, String)>,
    pub config: Option<(crate::models::ModelSelection, u32)>,
    pub required_metrics: Vec<String>,
}

pub(crate) struct MixedWork {
    pub plan_id: String,
    pub ordinal: usize,
    pub kind: String,
    pub topic: String,
    pub goal: String,
    pub requested_on: chrono::NaiveDate,
    pub project: String,
    pub host: String,
    pub workdir: String,
    pub helper: String,
}

fn db_error(error: rusqlite::Error) -> String {
    format!("访问跨节点研究计划失败：{error}")
}

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    fn installed(conn: &Connection, table: &str) -> Result<bool, String> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(db_error)
    }
    if installed(conn, "mixed_bibliographies")? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    if !installed(&tx, "mixed_plans")? {
        tx.execute_batch(include_str!("sql/mixed.sql"))
            .map_err(db_error)?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mixed_bibliographies (
        plan_id TEXT PRIMARY KEY REFERENCES mixed_plans(id) ON DELETE CASCADE, receipt TEXT NOT NULL,
        requested_on TEXT NOT NULL DEFAULT (date('now','localtime'))
    )",
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)
}

impl ChatStore {
    #[cfg(test)]
    pub(crate) async fn reserve_mixed(
        &self,
        revision: i64,
        conversation: Conversation,
        turn: ChatTurn,
        topic: String,
        project: String,
        targets: Vec<(String, String, String)>,
    ) -> Result<ChatTurn, String> {
        self.reserve_mixed_with_decision(
            revision,
            conversation,
            turn,
            ResearchPlanRegistration {
                databases: Vec::new(),
                topic: topic.clone(),
                goal: topic,
                project,
                targets,
                config: None,
                required_metrics: Vec::new(),
            },
        )
        .await
    }

    pub(crate) async fn reserve_mixed_with_decision(
        &self,
        revision: i64,
        conversation: Conversation,
        turn: ChatTurn,
        plan: ResearchPlanRegistration,
    ) -> Result<ChatTurn, String> {
        self.run(move |mut conn| {
            let id = turn.request_id.as_deref().ok_or("缺少任务请求编号")?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            if let Some(prior) = jobs::previous(&tx, id, &turn.user)? {
                let original: Option<String> = tx
                    .query_row("SELECT project FROM mixed_plans WHERE id=?1", [id], |row| {
                        row.get(0)
                    })
                    .optional()
                    .map_err(db_error)?;
                if original.as_deref() != Some(plan.project.as_str()) {
                    return Err("同一请求编号已用于其他任务或项目。".into());
                }
                return Ok(prior);
            }
            insert_plan(&tx, revision, conversation, &turn, plan)?;
            tx.commit().map_err(db_error)?;
            Ok(turn)
        })
        .await
    }

    pub(crate) async fn mixed_plan(&self, id: String) -> Result<Option<MixedPlan>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db_error)?;
            read_plan(&tx, &id)
        })
        .await
    }
}

pub(super) fn insert_plan(
    tx: &rusqlite::Transaction<'_>,
    revision: i64,
    conversation: Conversation,
    turn: &ChatTurn,
    plan: ResearchPlanRegistration,
) -> Result<(), String> {
    let id = turn.request_id.as_deref().ok_or("缺少任务请求编号")?;
    let ResearchPlanRegistration {
        databases,
        topic,
        goal,
        project,
        targets,
        config,
        required_metrics,
    } = plan;
    if targets.is_empty()
        || topic.trim().is_empty()
        || goal.trim().is_empty()
        || project.trim().is_empty()
    {
        return Err("跨节点计划缺少检索主题、科研项目或远端实验目录。".into());
    }
    let mut conversation = conversation;
    conversation.remember_project_plan(&project, id);
    jobs::insert_turn(tx, revision, &mut conversation, turn, id)?;
    tx.execute(
        "INSERT INTO mixed_plans(id,topic,project,goal) VALUES (?1,?2,?3,?4)",
        params![id, topic, project, goal],
    )
    .map_err(db_error)?;
    super::workspace_research::bind_task(tx, id, &project, "plan")?;
    if !databases.is_empty() {
        write_bibliography(tx, id, &Bibliography::new(databases))?;
    }
    tx.execute(
        "INSERT INTO mixed_steps(plan_id,ordinal,kind,workdir) VALUES (?1,1,'literature',?2)",
        params![id, project],
    )
    .map_err(db_error)?;
    let dependencies: Vec<_> = (1..=targets.len() + 1).collect();
    for (index, (host, workdir, helper)) in targets.into_iter().enumerate() {
        if host.is_empty() || helper.is_empty() || !workdir.starts_with('/') {
            return Err("指标步骤缺少远端绑定。".into());
        }
        tx.execute(
            "INSERT INTO mixed_steps(plan_id,ordinal,kind,host,workdir,helper,child_id)
             VALUES (?1,?2,'metrics',?3,?4,?5,lower(hex(randomblob(16))))",
            params![id, index + 2, host, workdir, helper],
        )
        .map_err(db_error)?;
    }
    let join = dependencies.len() + 1;
    if let Some((model, limit)) = config {
        let mut checkpoint = kagent_core::agent::decision::Checkpoint::new(limit)?;
        checkpoint.required_metrics = required_metrics;
        super::decision::create(tx, id, &model, &checkpoint)?;
    } else if !required_metrics.is_empty() {
        return Err("指标交付条件须随研究计划的检查点一起保存。".into());
    }
    let dependencies = serde_json::to_string(&dependencies).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO mixed_steps(plan_id,ordinal,kind,dependencies) VALUES (?1,?2,'join',?3)",
        params![id, join, dependencies],
    )
    .map_err(db_error)?;
    Ok(())
}

pub(super) fn read_plan(tx: &Connection, id: &str) -> Result<Option<MixedPlan>, String> {
    let header: Option<(String, String, String)> = tx
        .query_row(
            "SELECT topic,project,coalesce(goal,topic) FROM mixed_plans WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((topic, project, goal)) = header else {
        return Ok(None);
    };
    let mut stmt = tx
        .prepare("SELECT * FROM mixed_step_view WHERE plan_id=?1 ORDER BY ordinal")
        .map_err(db_error)?;
    let steps = stmt
        .query_map([&id], |r| {
            let json: String = r.get("dependencies")?;
            Ok(MixedStep {
                bibliography: None,
                ordinal: r.get("ordinal")?,
                kind: r.get("kind")?,
                state: r.get("state")?,
                host: r.get("host")?,
                workdir: r.get("workdir")?,
                helper: r.get("helper")?,
                dependencies: serde_json::from_str(&json).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        r.as_ref().column_index("dependencies").unwrap_or(0),
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?,
                operation: r.get("operation")?,
                reason: r.get("reason")?,
                evidence: r.get("evidence")?,
                exit_code: r.get("exit_code")?,
            })
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db_error)?;
    let mut steps: Vec<MixedStep> = steps;
    if let Some(step) = steps.iter_mut().find(|s| s.kind == "literature") {
        step.bibliography = read_bibliography(tx, id)?;
    }
    Ok(Some(MixedPlan {
        id: id.to_owned(),
        goal,
        topic,
        project,
        steps,
    }))
}

impl ChatStore {
    pub(crate) async fn mixed_bibliography(&self, id: String) -> Result<Bibliography, String> {
        self.run(move |conn| bibliography_for_work(&conn, &id))
            .await
    }

    /// Returns whether the worker can proceed to another database.
    pub(crate) async fn mixed_bibliography_page(
        &self,
        id: String,
        ordinal: usize,
        lease: String,
        database: Database,
        result: Result<Vec<Record>, String>,
    ) -> Result<bool, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            // A resume may have requeued another database while this request was in flight.
            let mut receipt = bibliography_for_work(&tx, &id)?;
            receipt.record_page(database, result);
            let pending = receipt.next().is_some();
            let reason = if pending {None} else {receipt.failure()};
            let state = if pending {"waiting"} else if reason.is_some() {"failed"} else {"succeeded"};
            let changed = tx.execute("UPDATE mixed_steps SET state=?1, evidence=?2, reason=?3, lease=NULL, next_poll=0
                 WHERE plan_id=?4 AND ordinal=?5 AND kind='literature' AND state='running' AND lease=?6",
                params![state, receipt.render(), reason.unwrap_or_default(), id, ordinal, lease]).map_err(db_error)?;
            if changed == 1 {write_bibliography(&tx, &id, &receipt)?;}
            tx.commit().map_err(db_error)?;
            Ok(changed == 1 && pending)
        }).await
    }

    pub(crate) async fn mixed_pending(&self) -> Result<Vec<MixedWork>, String> {
        self.run(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.*,p.topic,p.project,coalesce(p.goal,p.topic) AS goal,
                 coalesce(b.requested_on,date('now','localtime')) AS requested_on
                 FROM mixed_steps s JOIN mixed_plans p ON s.plan_id=p.id LEFT JOIN mixed_bibliographies b ON b.plan_id=p.id
                 WHERE s.kind<>'join' AND s.operation IS NULL AND s.state IN ('waiting','running')
                   AND s.next_poll<=unixepoch()
                   AND s.plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')
                   AND (s.plan_id,s.ordinal) IN (SELECT plan_id,ordinal FROM eligible_mixed_steps)
                   ORDER BY s.next_poll,s.rowid LIMIT 32",
            ).map_err(db_error)?;
            let rows = stmt.query_map([], |r| Ok(MixedWork {
                plan_id: r.get("plan_id")?,
                ordinal: r.get("ordinal")?,
                kind: r.get("kind")?,
                topic: r.get("topic")?,
                goal: r.get("goal")?,
                requested_on: {
                    let text: String = r.get("requested_on")?;
                    text.parse().map_err(|error| rusqlite::Error::FromSqlConversionFailure(
                        r.as_ref().column_index("requested_on").unwrap_or(0),rusqlite::types::Type::Text,Box::new(error)))?
                },
                project: r.get("project")?,
                host: r.get("host")?,
                workdir: r.get("workdir")?,
                helper: r.get("helper")?,
            })).map_err(db_error)?;
            rows.collect::<rusqlite::Result<_>>().map_err(db_error)
        }).await
    }

    pub(crate) async fn mixed_claim_local(
        &self,
        id: String,
        ordinal: usize,
    ) -> Result<Option<String>, String> {
        self.run(move |conn| {
            conn.query_row(
                "UPDATE mixed_steps SET state='running',lease=lower(hex(randomblob(16))),next_poll=unixepoch()+60
                 WHERE plan_id=?1 AND ordinal=?2 AND kind='literature' AND state IN ('waiting','running')
                   AND plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')
                   AND next_poll<=unixepoch() AND (plan_id,ordinal) IN (SELECT plan_id,ordinal FROM eligible_mixed_steps) RETURNING lease",
                params![id, ordinal], |row| row.get(0),
            ).optional().map_err(db_error)
        }).await
    }

    #[cfg(test)]
    pub(crate) async fn mixed_local_result(
        &self,
        id: String,
        ordinal: usize,
        token: String,
        result: Result<String, String>,
    ) -> Result<bool, String> {
        let (state, evidence, reason) = match result {
            Ok(output) => ("succeeded", output, String::new()),
            Err(error) => ("failed", String::new(), error),
        };
        self.run(move |conn| {
            let changed = conn.execute(
                "UPDATE mixed_steps SET state=?1,evidence=?2,reason=?3,lease=NULL
                 WHERE plan_id=?4 AND ordinal=?5 AND kind='literature' AND state='running' AND lease=?6",
                params![state, evidence, reason, id, ordinal, token],
            ).map_err(db_error)?;
            Ok(changed == 1)
        }).await
    }

    pub(crate) async fn mixed_remote_wait(
        &self,
        id: String,
        ordinal: usize,
        reason: String,
    ) -> Result<(), String> {
        self.run(move |conn| {
            conn.execute(
                "UPDATE mixed_steps SET reason=?1,next_poll=unixepoch()+15 WHERE plan_id=?2 AND ordinal=?3
                 AND kind='metrics' AND operation IS NULL AND state='waiting'
                 AND plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')",
                params![reason, id, ordinal],
            ).map_err(db_error)?;
            Ok(())
        }).await
    }

    pub(crate) async fn mixed_remote_ready(
        &self,
        id: String,
        ordinal: usize,
        binding: Binding,
    ) -> Result<bool, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
            let branch: Option<(String, String, String)> = tx.query_row(
                "UPDATE mixed_steps SET operation=lower(hex(randomblob(16))),reason=?1
                 WHERE plan_id=?2 AND ordinal=?3 AND kind='metrics' AND state='waiting' AND operation IS NULL
                   AND plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')
                   AND host=?4 AND helper=?5 AND (plan_id,ordinal) IN (SELECT plan_id,ordinal FROM eligible_mixed_steps)
                   RETURNING operation,child_id,workdir",
                params![binding.reason, id, ordinal, binding.host, binding.helper],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).optional().map_err(db_error)?;
            let Some((operation, child, workdir)) = branch else { return Ok(false) };
            let hosts = serde_json::to_string(&[&binding.host]).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO workflow_contracts(id,hosts,step_count) VALUES (?1,?2,1)",
                params![child, hosts],
            ).map_err(db_error)?;
            tx.execute(
                "INSERT INTO workflow_steps(request_id,ordinal,batch_id) VALUES (?1,1,?1)",
                [&child],
            ).map_err(db_error)?;
            let kind = serde_json::to_string(&JobKind::MetricsSummary).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,reason,state)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'queued')",
                params![operation, child, binding.host, binding.helper, workdir, kind, binding.fingerprint, binding.reason],
            ).map_err(db_error)?;
            tx.commit().map_err(db_error)?;
            Ok(true)
        }).await
    }
}

#[cfg(test)]
mod tests;

fn read_bibliography(conn: &Connection, id: &str) -> Result<Option<Bibliography>, String> {
    let json: Option<String> = conn
        .query_row(
            "SELECT receipt FROM mixed_bibliographies WHERE plan_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    json.map(|text| serde_json::from_str(&text).map_err(|e| format!("无法读取计划书目回执：{e}")))
        .transpose()
}

fn bibliography_for_work(conn: &Connection, id: &str) -> Result<Bibliography, String> {
    Ok(read_bibliography(conn, id)?
        .unwrap_or_else(|| Bibliography::new(Database::default_selection())))
}

fn write_bibliography(conn: &Connection, id: &str, receipt: &Bibliography) -> Result<(), String> {
    let text = serde_json::to_string(receipt).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO mixed_bibliographies(plan_id,receipt) VALUES(?1,?2)
        ON CONFLICT(plan_id) DO UPDATE SET receipt=excluded.receipt",
        params![id, text],
    )
    .map_err(db_error)?;
    Ok(())
}

pub(super) fn resume_bibliography(conn: &Connection, plan: &MixedPlan) -> Result<(), String> {
    let Some(step) = plan.steps.iter().find(|s| {
        s.kind == "literature" && matches!(s.state.as_str(), "failed" | "waiting" | "running")
    }) else {
        return Ok(());
    };
    let Some(mut receipt) = step.bibliography.clone() else {
        return Ok(());
    };
    let mut failed = receipt
        .database_searches
        .iter_mut()
        .filter(|search| search.status == kagent_core::agent::research_loop::SearchStatus::Failed)
        .peekable();
    if failed.peek().is_some() {
        for search in failed {
            search.begin();
        }
        conn.execute(
            "UPDATE mixed_steps SET state=CASE WHEN state='running' THEN 'running' ELSE 'waiting' END,
                next_poll=CASE WHEN state='running' THEN next_poll ELSE 0 END, reason='', evidence=?1
            WHERE plan_id=?2 AND ordinal=?3 AND kind='literature' AND state IN ('failed','waiting','running')",
            params![receipt.render(), plan.id, step.ordinal],
        )
        .map_err(db_error)?;
        write_bibliography(conn, &plan.id, &receipt)?;
    }
    Ok(())
}
