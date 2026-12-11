//! Durable, task-scoped model calls. SQLite commits a charged round before the
//! provider sees the request; a response must match the lease and its evidence.
use super::{chat::ChatStore, jobs, mixed};
use crate::models::{catalog::ModelProvider, ModelSelection};
use kagent_core::{
    agent::{
        decision::{evidence_key, Checkpoint, DecisionStatus, Proposal},
        mixed::MixedStep,
        research_loop::DecisionError,
    },
    chat::{ChatTurn, Conversation},
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct DecisionView {
    pub revision: i64,
    pub model: ModelSelection,
    #[serde(flatten)]
    pub checkpoint: Checkpoint,
    pub in_flight: bool,
}

pub(crate) struct DecisionClaim {
    pub id: String,
    pub project: String,
    pub session: Option<i64>,
    pub goal: String,
    pub topic: String,
    pub requirements: Vec<String>,
    pub experiment_change: Option<super::experiments::VariantChanges>,
    pub captures:
        std::collections::BTreeMap<String, kagent_core::agent::comparison::BoundExperiment>,
    pub steps: Vec<MixedStep>,
    pub state: Checkpoint,
    pub selection: ModelSelection,
    revision: i64,
    token: String,
    evidence: String,
}

fn db(error: rusqlite::Error) -> String {
    format!("访问研究决策失败：{error}")
}
fn json<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

pub(super) fn initialize(conn: &mut Connection) -> Result<(), String> {
    fn installed(conn: &Connection) -> Result<bool, String> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='research_decisions' AND type='table')",
            [],
            |row| row.get(0),
        ).map_err(db)
    }
    if installed(conn)? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    if !installed(&tx)? {
        tx.execute_batch(include_str!("sql/decision.sql"))
            .map_err(db)?;
    }
    tx.commit().map_err(db)
}

pub(super) fn create(
    conn: &Connection,
    id: &str,
    model: &ModelSelection,
    state: &Checkpoint,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO research_decisions(plan_id,model,checkpoint) VALUES (?1,?2,?3)",
        params![id, json(model)?, json(state)?],
    )
    .map_err(db)?;
    Ok(())
}

pub(super) fn read(conn: &Connection, id: &str) -> Result<Option<DecisionView>, String> {
    let row: Option<(i64, String, String, bool)> = conn.query_row(
        "SELECT revision,model,checkpoint,lease IS NOT NULL FROM research_decisions WHERE plan_id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional().map_err(db)?;
    row.map(|(revision, model, checkpoint, in_flight)| {
        Ok(DecisionView {
            revision,
            model: serde_json::from_str(&model).map_err(|e| e.to_string())?,
            checkpoint: serde_json::from_str(&checkpoint).map_err(|e| e.to_string())?,
            in_flight,
        })
    })
    .transpose()
}

// Every caller holds an immediate write transaction. Changing the revision
// invalidates previous commands and tokens, including an outstanding model call.
pub(super) fn save(conn: &Connection, id: &str, view: &mut DecisionView) -> Result<(), String> {
    conn.execute("UPDATE research_decisions SET revision=revision+1,model=?2,checkpoint=?3,lease=NULL,expires=0,dirty=1 WHERE plan_id=?1",
                 params![id,json(&view.model)?,json(&view.checkpoint)?]).map_err(db)?;
    view.revision += 1;
    view.in_flight = false;
    Ok(())
}

fn check_revision(actual: i64, expected: i64) -> Result<(), String> {
    if actual != expected {
        return Err("研究计划已更新，请刷新后重新操作。".into());
    }
    Ok(())
}

fn record_answer(
    conn: &Connection,
    id: &str,
    expected: i64,
    answer: &str,
) -> Result<DecisionView, String> {
    super::control::require_active(conn, id)?;
    let mut view = read(conn, id)?.ok_or("此研究计划尚未启用模型决策。")?;
    check_revision(view.revision, expected)?;
    if view.model.provider == ModelProvider::Local {
        return Err("此研究计划当前使用本地模式。".into());
    }
    view.checkpoint.answer(answer)?;
    save(conn, id, &mut view)?;
    Ok(view)
}

impl ChatStore {
    #[cfg(test)]
    pub(crate) async fn mixed_plan_with_decision(
        &self,
        id: String,
    ) -> Result<Option<(mixed::MixedPlan, Option<DecisionView>)>, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction().map_err(db)?;
            let Some(plan) = mixed::read_plan(&tx, &id)? else {
                return Ok(None);
            };
            let mut view = read(&tx, &id)?;
            if let Some(view) = view.as_mut() {
                // Resolve the displayed verdict against this same read snapshot;
                // the worker performs the durable transition under a write lock.
                view.checkpoint.reconcile(&plan.steps);
            }
            Ok(Some((plan, view)))
        })
        .await
    }
    #[cfg(test)]
    pub(crate) async fn decision_view(&self, id: String) -> Result<Option<DecisionView>, String> {
        self.run(move |conn| read(&conn, &id)).await
    }

    pub(crate) async fn decision_select_model(
        &self,
        id: String,
        expected: i64,
        model: ModelSelection,
    ) -> Result<DecisionView, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            super::control::require_active(&tx, &id)?;
            let plan = mixed::read_plan(&tx, &id)?.ok_or("找不到研究计划。")?;
            let saved = read(&tx, &id)?;
            if super::control::sealed("active", &plan, saved.as_ref()) {
                return Err("已验收的任务已封存。".into());
            }
            let view = match saved {
                Some(mut view) => {
                    check_revision(view.revision, expected)?;
                    if view.model != model || view.checkpoint.status == DecisionStatus::ModelError {
                        // Local mode authorizes the original bound branches. After switching
                        // back, wait for those observations before charging for another call.
                        if view.model.provider == ModelProvider::Local {
                            let adopted = Checkpoint::adopt(view.checkpoint.limit, &plan.steps)?;
                            view.checkpoint.approved = adopted.approved;
                            if matches!(
                                view.checkpoint.status,
                                DecisionStatus::Ready
                                    | DecisionStatus::ModelError
                                    | DecisionStatus::NoProgress
                            ) {
                                view.checkpoint.status = DecisionStatus::WaitingEvidence;
                                view.checkpoint.detail =
                                    "沿用本地模式已放行的分支，等待执行证据。".into();
                                view.checkpoint.reconcile(&plan.steps);
                            }
                        }
                        view.model = model;
                        view.checkpoint.retry_model();
                        save(&tx, &id, &mut view)?;
                    }
                    view
                }
                None => {
                    check_revision(0, expected)?;
                    let (settings, _) =
                        super::research_settings::agent_settings(&tx, Some(&plan.project))?;
                    let checkpoint = Checkpoint::adopt(settings.max_iterations, &plan.steps)?;
                    create(&tx, &id, &model, &checkpoint)?;
                    DecisionView {
                        revision: 1,
                        model,
                        checkpoint,
                        in_flight: false,
                    }
                }
            };
            tx.commit().map_err(db)?;
            Ok(view)
        })
        .await
    }

    pub(crate) async fn decision_answer(
        &self,
        id: String,
        expected: i64,
        answer: String,
    ) -> Result<DecisionView, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let view = record_answer(&tx, &id, expected, &answer)?;
            tx.commit().map_err(db)?;
            Ok(view)
        })
        .await
    }
    pub(crate) async fn decision_answer_chat(
        &self,
        id: String,
        expected: i64,
        answer: String,
        q: String,
        request_id: String,
    ) -> Result<ChatTurn, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            if let Some(prior) = jobs::previous(&tx, &request_id, &q)? {
                return Ok(prior);
            }
            record_answer(&tx, &id, expected, &answer)?;
            let (revision, body): (i64, String) = tx
                .query_row(
                    "SELECT revision,body FROM conversation WHERE id=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(db)?;
            let mut conversation: Conversation =
                serde_json::from_str(&body).map_err(|e| e.to_string())?;
            let turn =
                conversation.record_job_report(&q, format!("已将澄清答复保存到研究计划 {id}。"));
            jobs::insert_turn(&tx, revision, &mut conversation, &turn, &request_id)?;
            tx.commit().map_err(db)?;
            Ok(turn)
        })
        .await
    }
}

const DUE: &str = "SELECT plan_id FROM research_decisions
    WHERE plan_id NOT IN (SELECT plan_id FROM research_controls WHERE state<>'active')
    AND json_extract(model,'$.provider')<>'local' AND (
        json_extract(checkpoint,'$.status')='ready' OR
        (lease IS NOT NULL AND expires<=unixepoch()) OR
        (dirty=1 AND json_extract(checkpoint,'$.status') IN ('waiting_evidence','completed'))
    ) ORDER BY rowid";

impl ChatStore {
    pub(crate) async fn decision_claim(&self) -> Result<Option<DecisionClaim>, String> {
        self.run(|mut conn| {
            // Most polls have no new research question and need no write lock.
            if conn.query_row(DUE, [], |row| row.get::<_, String>(0)).optional().map_err(db)?.is_none() {
                return Ok(None);
            }
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            let mut stmt = tx.prepare(DUE).map_err(db)?;
            let ids = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(db)?
                .collect::<rusqlite::Result<Vec<_>>>().map_err(db)?;
            drop(stmt);
            for id in ids {
                let mut view = read(&tx, &id)?.ok_or("研究决策缺失。")?;
                if view.in_flight {
                    view.checkpoint.model_error("此前的模型调用未保存完整回复，已保留轮数与原有证据。".into());
                    save(&tx, &id, &mut view)?;
                    continue;
                }
                let plan = mixed::read_plan(&tx, &id)?.ok_or("研究计划缺失。")?;
                let prior = view.checkpoint.clone();
                view.checkpoint.reconcile(&plan.steps);
                if !view.checkpoint.needs_decision(&plan.steps) {
                    if view.checkpoint != prior { save(&tx, &id, &mut view)?; }
                    tx.execute("UPDATE research_decisions SET dirty=0 WHERE plan_id=?1", [&id]).map_err(db)?;
                    continue;
                }
                view.checkpoint.begin_round()?;
                let (revision, token) = tx.query_row(
                    "UPDATE research_decisions SET revision=revision+1,checkpoint=?2,lease=lower(hex(randomblob(16))),
                      expires=unixepoch()+90,dirty=0 WHERE plan_id=?1 RETURNING revision,lease",
                    params![id, json(&view.checkpoint)?],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                ).map_err(db)?;
                let requirements = super::control::requirements(&tx, &id)?;
                let change: Option<String> = tx.query_row(
                    "SELECT changes FROM experiment_variants WHERE child_id=?1", [&id], |row| row.get(0),
                ).optional().map_err(db)?;
                let experiment_change = change.as_deref().map(serde_json::from_str)
                    .transpose().map_err(|e| format!("实验改动记录无法读取：{e}"))?;
                let captures = super::artifacts::read(&tx,&id)?;
                // Legacy plans can predate session ownership. Never attribute a
                // background call to whichever conversation happens to be open.
                let session = tx.query_row(
                    "SELECT session_id FROM workspace_research_tasks WHERE task_id=?1 AND project=?2 AND kind='plan'",
                    params![id, plan.project], |row| row.get(0),
                ).optional().map_err(db)?;
                let evidence = evidence_key(&plan.steps, &captures);
                tx.commit().map_err(db)?;
                return Ok(Some(DecisionClaim {
                    requirements, experiment_change, captures,
                    id, project: plan.project, session, goal: plan.goal, topic: plan.topic,
                    evidence, steps: plan.steps,
                    state: view.checkpoint, selection: view.model, revision, token,
                }));
            }
            tx.commit().map_err(db)?;
            Ok(None)
        }).await
    }

    pub(crate) async fn decision_apply(
        &self,
        claim: &DecisionClaim,
        result: Result<Proposal, DecisionError>,
    ) -> Result<bool, String> {
        let id = claim.id.clone();
        let revision = claim.revision;
        let token = claim.token.clone();
        let evidence = claim.evidence.clone();
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let current: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM research_decisions
                 WHERE plan_id=?1 AND revision=?2 AND lease=?3 AND expires>unixepoch())",
                    params![id, revision, token],
                    |row| row.get(0),
                )
                .map_err(db)?;
            if !current {
                return Ok(false);
            }
            let mut view = read(&tx, &id)?.ok_or("研究决策缺失。")?;
            let plan = mixed::read_plan(&tx, &id)?.ok_or("研究计划缺失。")?;
            let captures = super::artifacts::read(&tx, &id)?;
            let matches = evidence == evidence_key(&plan.steps, &captures);
            // The live lease reserved this round before I/O. Release it even if
            // the evidence changed while a local check was rejecting the call.
            if matches!(&result, Err(error) if !error.attempted) {
                view.checkpoint.rounds = view.checkpoint.rounds.saturating_sub(1);
            }
            if matches {
                match result {
                    Ok(proposal) => view.checkpoint.apply(proposal, &plan.steps, &evidence),
                    Err(error) => view.checkpoint.model_error(error.message),
                }
            } else {
                view.checkpoint.discard_stale();
            }
            save(&tx, &id, &mut view)?;
            tx.commit().map_err(db)?;
            Ok(matches)
        })
        .await
    }
}

#[cfg(test)]
mod tests;
