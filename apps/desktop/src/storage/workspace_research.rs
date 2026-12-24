use super::{chat::ChatStore, control, jobs, mixed, sessions};
use crate::{models::catalog::ModelProvider, projects::ProjectStore};
use kagent_core::{agent::decision::DecisionStatus, chat::Conversation};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use tauri::State;

const LIMIT: usize = 40;
const MAX_DELIVERY_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Serialize)]
struct Task {
    id: String,
    title: String,
    kind: String,
    state: &'static str,
    total: usize,
    finished: usize,
    hosts: Vec<String>,
    evidence_count: u64,
}

#[derive(Serialize)]
struct Artifact {
    id: String,
    kind: &'static str,
    title: String,
    path: Option<String>,
    host: Option<String>,
    task_id: Option<String>,
    operation: Option<String>,
    request_id: Option<String>,
    available: bool,
    verified_sha256: Option<String>,
}

struct Delivery {
    artifact: Artifact,
    digest: String,
    size: u64,
}

#[derive(Serialize)]
pub(crate) struct Overview {
    tasks: Vec<Task>,
    artifacts: Vec<Artifact>,
    truncated: bool,
}

fn db(error: rusqlite::Error) -> String {
    format!("读取当前对话的研究记录失败：{error}")
}

pub(super) fn initialize(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(include_str!("sql/workspace_research.sql"))
        .map_err(db)
}

fn active_session(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
        [],
        |row| row.get(0),
    )
    .map_err(db)
}

pub(super) fn bind_task(
    conn: &Connection,
    id: &str,
    project: &str,
    kind: &str,
) -> Result<(), String> {
    let session = active_session(conn)?;
    conn.execute(
        "INSERT INTO workspace_research_tasks(task_id,session_id,project,kind) VALUES (?1,?2,?3,?4)",
        params![id, session, project, kind],
    )
    .map_err(db)?;
    Ok(())
}

fn legacy_plans<'a>(chat: &'a Conversation, project: &str) -> Vec<&'a str> {
    chat.history()
        .iter()
        .chain(chat.latest_task())
        .filter(|turn| turn.mode == "research_plan")
        .filter_map(|turn| turn.request_id.as_deref())
        .chain(chat.project_plan(project))
        .collect()
}

fn task_headers(
    conn: &Connection,
    chat: &Conversation,
    project: &str,
    session: i64,
) -> Result<Vec<(String, String, String)>, String> {
    let legacy = serde_json::to_string(&legacy_plans(chat, project)).map_err(|e| e.to_string())?;
    let mut query = conn
        .prepare(
            "WITH visible AS (
                SELECT task_id, kind FROM workspace_research_tasks WHERE session_id=?1 AND project=?2
                UNION ALL
                SELECT m.id, 'plan' FROM mixed_plans m
                WHERE m.project=?2 AND m.id IN (SELECT value FROM json_each(?3))
                  AND NOT EXISTS (SELECT 1 FROM workspace_research_tasks t WHERE t.task_id=m.id)
            )
            SELECT v.task_id,v.kind,coalesce(m.goal,m.topic,
                CASE WHEN json_valid(r.turn) THEN json_extract(r.turn,'$.user') END,v.task_id)
            FROM visible v
            JOIN job_requests r ON r.id=v.task_id
            LEFT JOIN mixed_plans m ON v.kind='plan' AND m.id=v.task_id AND m.project=?2
            WHERE (v.kind='plan' AND m.id IS NOT NULL)
                OR (v.kind='job' AND EXISTS(SELECT 1 FROM agent_jobs j WHERE j.task_id=v.task_id))
            ORDER BY r.rowid DESC LIMIT ?4",
        )
        .map_err(db)?;
    let rows = query
        .query_map(params![session, project, legacy, LIMIT + 1], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(db)?;
    rows.collect::<rusqlite::Result<_>>().map_err(db)
}

fn progress(states: &[&str]) -> (&'static str, usize) {
    let finished = states
        .iter()
        .filter(|state| matches!(**state, "succeeded" | "failed" | "blocked" | "cancelled"))
        .count();
    let state = if states.contains(&"unknown") {
        "unknown"
    } else if finished < states.len() {
        if states
            .iter()
            .any(|state| matches!(*state, "starting" | "running"))
            || finished != 0
        {
            "running"
        } else {
            "queued"
        }
    } else if states.contains(&"failed") {
        "failed"
    } else if states.contains(&"blocked") {
        "blocked"
    } else if states.contains(&"cancelled") {
        "cancelled"
    } else if states.is_empty() {
        "queued"
    } else {
        "succeeded"
    };
    (state, finished)
}

fn plan_state(
    conn: &Connection,
    plan: &mixed::MixedPlan,
    steps: &'static str,
) -> Result<&'static str, String> {
    let (state, _) = control::state(conn, &plan.id)?;
    match state.as_str() {
        "paused" => return Ok("paused"),
        "cancelling" => return Ok("cancelling"),
        "cancelled" => return Ok("cancelled"),
        _ => {}
    }
    let decision = control::current_decision(conn, plan)?;
    if control::sealed(&state, plan, decision.as_ref()) {
        return Ok("succeeded");
    }
    if let Some(view) = decision.filter(|view| view.model.provider != ModelProvider::Local) {
        return Ok(match view.checkpoint.status {
            DecisionStatus::Ready => "ready",
            DecisionStatus::Thinking => "thinking",
            DecisionStatus::WaitingEvidence => "waiting_evidence",
            DecisionStatus::NeedsClarification => "needs_clarification",
            DecisionStatus::Completed => "needs_evidence",
            DecisionStatus::NoProgress => "no_progress",
            DecisionStatus::BudgetExhausted => "budget_exhausted",
            DecisionStatus::ModelError => "model_error",
        });
    }
    Ok(if steps == "succeeded" {
        "needs_evidence"
    } else {
        steps
    })
}

fn evidence_count(conn: &Connection, operation: &str) -> Result<u64, String> {
    conn.query_row(
        "SELECT (SELECT count(*) FROM job_findings WHERE operation=?1) +
                coalesce((SELECT dropped FROM job_log_progress WHERE operation=?1),0)",
        [operation],
        |row| row.get(0),
    )
    .map_err(db)
}

fn read_task(conn: &Connection, id: String, kind: String, title: String) -> Result<Task, String> {
    let (state, finished, total, hosts, evidence_count) = if kind == "plan" {
        let plan = mixed::read_plan(conn, &id)?.ok_or("未找到此对话的研究计划。")?;
        let states: Vec<_> = plan.steps.iter().map(|step| step.state.as_str()).collect();
        let (state, finished) = progress(&states);
        let state = plan_state(conn, &plan, state)?;
        let mut evidence = kagent_core::agent::mixed::source_urls(&plan.steps).len() as u64;
        let mut hosts = BTreeSet::new();
        for step in &plan.steps {
            if !step.host.is_empty() {
                hosts.insert(step.host.clone());
            }
            if let Some(operation) = &step.operation {
                evidence += evidence_count(conn, operation)?;
            }
        }
        (state, finished, states.len(), hosts, evidence)
    } else {
        let jobs = jobs::jobs_for_request(conn, &id)?;
        let states: Vec<_> = jobs.iter().map(|job| job.state.as_str()).collect();
        let (state, finished) = progress(&states);
        let evidence = jobs.iter().try_fold(0, |count, job| {
            evidence_count(conn, &job.operation).map(|next| count + next)
        })?;
        let hosts = jobs.iter().map(|job| job.host.clone()).collect();
        (state, finished, states.len(), hosts, evidence)
    };
    Ok(Task {
        id,
        title,
        kind,
        state,
        total,
        finished,
        hosts: hosts.into_iter().collect(),
        evidence_count,
    })
}

fn deliveries(
    conn: &Connection,
    project: &str,
    session: i64,
    legacy: &[&str],
) -> Result<Vec<Delivery>, String> {
    let mut reports = conn
        .prepare(
            "SELECT CASE WHEN count(DISTINCT task_id)=1 THEN min(task_id) END,
                    CASE WHEN count(DISTINCT request_id)=1 THEN min(request_id) END,
                    digest,min(size) FROM (
                SELECT task_id,request_id,sha256 AS digest,byte_count AS size,rowid AS seq
                FROM research_report_exports WHERE session_id=?1 AND project=?2 AND sha256 IS NOT NULL
                UNION ALL
                SELECT task_id,NULL,digest,byte_count,rowid AS seq FROM workspace_research_reports
                WHERE session_id=?1 AND project=?2
            ) GROUP BY digest ORDER BY max(seq) DESC LIMIT ?3",
        )
        .map_err(db)?;
    let mut result = Vec::new();
    let rows = reports
        .query_map(params![session, project, LIMIT + 1], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u64>(3)?,
            ))
        })
        .map_err(db)?;
    let mut source = conn
        .prepare(
            "SELECT coalesce(m.goal,m.topic) FROM mixed_plans m
             LEFT JOIN workspace_research_tasks t ON t.task_id=m.id
             WHERE m.id=?1 AND m.project=?2
               AND ((t.session_id=?3 AND t.project=m.project AND t.kind='plan')
                 OR (t.task_id IS NULL AND ?4))",
        )
        .map_err(db)?;
    for row in rows {
        let (task, request, digest, size) = row.map_err(db)?;
        let source_title = match task.as_deref() {
            Some(id) => source
                .query_row(params![id, project, session, legacy.contains(&id)], |row| {
                    row.get::<_, String>(0)
                })
                .optional()
                .map_err(db)?,
            None => None,
        };
        result.push(Delivery {
            artifact: Artifact {
                id: format!("report:{digest}"),
                kind: "report",
                title: source_title
                    .as_ref()
                    .map_or_else(|| "研究报告".into(), |title| format!("研究报告 · {title}")),
                path: None,
                host: None,
                task_id: source_title.and(task),
                operation: None,
                request_id: request,
                available: false,
                verified_sha256: None,
            },
            digest,
            size,
        });
    }
    let mut literature = conn
        .prepare(
            "SELECT receipt,title,markdown FROM literature_summaries
             WHERE session_id=?1 AND project=?2 AND length(CAST(markdown AS BLOB))<=?3
             ORDER BY rowid DESC LIMIT ?4",
        )
        .map_err(db)?;
    let rows = literature
        .query_map(
            params![session, project, MAX_DELIVERY_BYTES, LIMIT + 1],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .map_err(db)?;
    for row in rows {
        let (receipt, title, markdown) = row.map_err(db)?;
        let digest = format!("{:x}", Sha256::digest(markdown.as_bytes()));
        let size = markdown.len() as u64;
        result.push(Delivery {
            artifact: Artifact {
                id: format!("literature:{receipt}"),
                kind: "literature",
                title,
                path: None,
                host: None,
                task_id: None,
                operation: None,
                request_id: receipt
                    .strip_prefix("id:")
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
                available: false,
                verified_sha256: None,
            },
            digest,
            size,
        });
    }
    Ok(result)
}

fn captured_metrics(conn: &Connection, task: &Task, limit: usize) -> Result<Vec<Artifact>, String> {
    let lookup = if task.kind == "plan" {
        "JOIN bound_research_jobs j USING (operation,request_id,host,helper,workdir,fingerprint,output)
         WHERE j.plan_id=?1"
    } else {
        "JOIN agent_jobs j USING (operation,request_id,host,helper,workdir,fingerprint,output)
         WHERE j.task_id=?1"
    };
    let mut query = conn
        .prepare(&format!(
            "SELECT a.operation,a.host,a.workdir FROM metric_artifacts a {lookup}
             AND j.state='succeeded' AND j.exit_code=0 AND j.kind='\"metrics_summary\"'
             ORDER BY a.rowid DESC LIMIT ?2"
        ))
        .map_err(db)?;
    let rows = query
        .query_map(params![task.id, limit], |row| {
            let operation: String = row.get(0)?;
            let host: String = row.get(1)?;
            let directory: String = row.get(2)?;
            Ok(Artifact {
                id: format!("metrics:{operation}"),
                kind: "metrics",
                title: "metrics.csv".into(),
                path: Some(format!("{}/metrics.csv", directory.trim_end_matches('/'))),
                host: Some(host),
                task_id: Some(task.id.clone()),
                operation: Some(operation),
                request_id: None,
                available: true,
                verified_sha256: None,
            })
        })
        .map_err(db)?;
    rows.collect::<rusqlite::Result<_>>().map_err(db)
}

struct Snapshot {
    tasks: Vec<Task>,
    local: Vec<Delivery>,
    remote: Vec<Artifact>,
    truncated: bool,
}

fn snapshot(
    conn: &Connection,
    project: &str,
    session: i64,
    include_artifacts: bool,
) -> Result<Snapshot, String> {
    if active_session(conn)? != session {
        return Err("科研会话已切换，请重新打开会话。".into());
    }
    let chat = sessions::read_transcript(conn, session)?;
    let headers = task_headers(conn, &chat, project, session)?;
    let mut truncated = headers.len() > LIMIT;
    let tasks: Vec<_> = headers
        .into_iter()
        .take(LIMIT)
        .map(|(id, kind, title)| read_task(conn, id, kind, title))
        .collect::<Result<_, _>>()?;
    if !include_artifacts {
        return Ok(Snapshot {
            tasks,
            local: vec![],
            remote: vec![],
            truncated,
        });
    }
    let mut local = deliveries(conn, project, session, &legacy_plans(&chat, project))?;
    let mut remote = Vec::new();
    for task in &tasks {
        let remaining = (LIMIT + 1).saturating_sub(local.len() + remote.len());
        if remaining == 0 {
            break;
        }
        remote.extend(captured_metrics(conn, task, remaining)?);
    }
    truncated |= local.len() + remote.len() > LIMIT;
    local.truncate(LIMIT);
    remote.truncate(LIMIT - local.len());
    Ok(Snapshot {
        tasks,
        local,
        remote,
        truncated,
    })
}

impl ChatStore {
    pub(crate) async fn record_workspace_report(
        &self,
        task: String,
        project: String,
        digest: String,
        size: u64,
    ) -> Result<(), String> {
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db)?;
            let session = active_session(&tx)?;
            let chat = sessions::read_transcript(&tx, session)?;
            let scope: Option<(i64,String)> = tx.query_row(
                "SELECT session_id,project FROM workspace_research_tasks WHERE task_id=?1 AND kind='plan'",
                [&task], |row| Ok((row.get(0)?,row.get(1)?)),
            ).optional().map_err(db)?;
            let belongs = scope.map_or_else(
                || legacy_plans(&chat, &project).contains(&task.as_str()),
                |scope| scope == (session, project.clone()),
            );
            if belongs {
                tx.execute(
                    "INSERT OR IGNORE INTO workspace_research_reports
                     (session_id,project,task_id,digest,byte_count) VALUES (?1,?2,?3,?4,?5)",
                    params![session, project, task, digest, size],
                ).map_err(db)?;
            }
            tx.commit().map_err(db)
        }).await
    }
}

#[tauri::command]
pub(crate) async fn workspace_research_overview(
    project_path: Option<String>,
    session_id: i64,
    include_artifacts: Option<bool>,
    store: State<'_, ChatStore>,
    projects: State<'_, ProjectStore>,
) -> Result<Overview, String> {
    if let Some(path) = &project_path {
        projects.registered_name(path.clone()).await?;
    }
    let project = project_path.clone().unwrap_or_default();
    let snapshot = store
        .run(move |mut conn| {
            // Validate the active session and read its records from the same database snapshot.
            // A foreground session switch can proceed while this read is in flight.
            let tx = conn.transaction().map_err(db)?;
            snapshot(&tx, &project, session_id, include_artifacts.unwrap_or(true))
        })
        .await?;
    let mut artifacts = Vec::with_capacity(snapshot.local.len() + snapshot.remote.len());
    for delivery in snapshot.local {
        let mut artifact = delivery.artifact;
        if let Some(path) = project_path
            .as_ref()
            .filter(|_| delivery.size <= MAX_DELIVERY_BYTES)
        {
            artifact.path = projects
                .verified_delivery_path(path.clone(), delivery.digest.clone(), delivery.size)
                .await
                .ok();
            artifact.available = artifact.path.is_some();
            if artifact.available {
                artifact.verified_sha256 = Some(delivery.digest);
            }
        }
        artifacts.push(artifact);
    }
    artifacts.extend(snapshot.remote);
    Ok(Overview {
        tasks: snapshot.tasks,
        artifacts,
        truncated: snapshot.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::ModelSelection,
        storage::{jobs::Binding, mixed::ResearchPlanRegistration},
    };
    use kagent_core::agent::{
        comparison::CapturedExperiment, decision::Proposal, execution::MetricArtifactReceipt,
    };
    use kagent_core::dispatch::JobKind;

    async fn queue(store: &ChatStore, id: &str, project: Option<&str>) {
        let (revision, mut chat) = store.load().await.unwrap();
        let turn = chat.record_assignment(id, id, "queued".into(), &[], &Default::default());
        store
            .reserve_scoped(
                revision,
                chat,
                turn,
                "/lab/study".into(),
                (
                    vec![JobKind::MetricsSummary],
                    vec![Binding {
                        fingerprint: "7".repeat(64),
                        host: "node-a".into(),
                        helper: "helper.py".into(),
                        reason: "fixture".into(),
                    }],
                ),
                project.map(str::to_owned),
            )
            .await
            .unwrap();
    }

    async fn finish_metrics(store: &ChatStore, id: &str) {
        let first = store.jobs_for_request(id.into()).await.unwrap().remove(0);
        assert!(store.claim(first.operation).await.unwrap());
        let job = store.jobs_for_request(id.into()).await.unwrap().remove(0);
        let receipt = MetricArtifactReceipt {
            workdir: job.workdir.clone(),
            binding: job.fingerprint.clone(),
            summary: "metrics.csv · 1 row\naccuracy: n=1, mean=1, min=1, max=1".into(),
            capture: CapturedExperiment {
                metrics_sha256: "a".repeat(64),
                manifest_sha256: None,
                manifest: None,
                issue: None,
                split_evidence: None,
                observed_samples: None,
                prediction_evidence: None,
            },
        };
        store
            .record_observation(
                job,
                "succeeded".into(),
                String::new(),
                None,
                Some(0),
                Some(receipt),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn overview_checks_the_active_session_and_binds_jobs_and_artifacts_to_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::new(folder.path().into());
        queue(&store, "source-a", Some("project-a")).await;
        queue(&store, "source-b", Some("project-b")).await;
        queue(&store, "without-project", Some("")).await;
        queue(&store, "legacy-unbound", None).await;
        for id in ["source-a", "source-b", "legacy-unbound"] {
            finish_metrics(&store, id).await;
        }
        let (revision, mut chat) = store.load().await.unwrap();
        let plan = chat.record_research_plan("old-plan", "research", "saved".into());
        store
            .reserve_mixed(
                revision,
                chat,
                plan,
                "query".into(),
                "project-a".into(),
                vec![("node-a".into(), "/lab/study".into(), "helper.py".into())],
            )
            .await
            .unwrap();
        store.run(|conn| {
            conn.execute_batch(
                "DELETE FROM workspace_research_tasks WHERE task_id='old-plan';
                 INSERT INTO literature_summaries(session_id,project,receipt,title,markdown)
                 VALUES(1,'project-a','id:local-summary','Local study','Summary'),
                       (1,'project-b','id:other-project','Other project','Other text'),
                       (1,'','id:no-project-summary','Saved anyway','Separate text'),
                       (2,'project-a','id:other-session','Other session','Other text');
                 INSERT INTO research_report_exports(request_id,session_id,project,task_id,question,sha256,byte_count)
                 VALUES('delivered',1,'project-a','old-plan','export',printf('%064d',1),3),
                       ('other-export',2,'project-a','old-plan','export',printf('%064d',2),3);",
            ).map_err(db)?;
            conn.pragma_update(None, "query_only", true).map_err(db)?;
            let view = snapshot(&conn, "project-a", 1, true)?;
            assert_eq!(view.tasks.iter().map(|task| task.id.as_str()).collect::<Vec<_>>(), ["old-plan","source-a"]);
            assert_eq!(view.tasks[1].state, "succeeded");
            assert_eq!(view.local.iter().map(|delivery| delivery.artifact.kind).collect::<Vec<_>>(), ["report","literature"]);
            assert_eq!(view.local[0].artifact.task_id.as_deref(), Some("old-plan"));
            assert_eq!(view.local[0].artifact.request_id.as_deref(), Some("delivered"));
            assert!(view.local[0].artifact.verified_sha256.is_none());
            assert_eq!(view.local[1].artifact.request_id.as_deref(), Some("local-summary"));
            assert_eq!(view.remote.len(), 1);
            assert_eq!(view.remote[0].task_id.as_deref(), Some("source-a"));
            assert_eq!(view.remote[0].path.as_deref(), Some("/lab/study/metrics.csv"));
            assert!(view.remote[0].verified_sha256.is_none());
            assert!(snapshot(&conn, "project-a", 2, true).is_err());
            let free = snapshot(&conn, "", 1, true)?;
            assert_eq!(free.tasks.len(), 1);
            assert_eq!(free.tasks[0].id, "without-project");
            assert_eq!(free.local[0].artifact.request_id.as_deref(), Some("no-project-summary"));
            assert!(free.remote.is_empty());
            let progress = snapshot(&conn, "project-a", 1, false)?;
            assert_eq!(progress.tasks.len(), 2);
            assert!(progress.local.is_empty() && progress.remote.is_empty());
            conn.pragma_update(None, "query_only", false).map_err(db)?;
            conn.execute(
                "INSERT INTO research_report_exports(request_id,session_id,project,task_id,question,sha256,byte_count)
                 VALUES('duplicate-export',1,'project-a','old-plan','repeat export',printf('%064d',1),3)",
                [],
            ).map_err(db)?;
            let repeated = snapshot(&conn, "project-a", 1, true)?;
            assert_eq!(repeated.local[0].artifact.task_id.as_deref(), Some("old-plan"));
            assert!(repeated.local[0].artifact.request_id.is_none());
            conn.execute(
                "UPDATE metric_artifacts SET output='unmatched receipt' WHERE request_id='source-a'", [],
            ).map_err(db)?;
            assert!(snapshot(&conn, "project-a", 1, true)?.remote.is_empty());
            Ok(())
        }).await.unwrap();
        store
            .record_workspace_report("old-plan".into(), "project-a".into(), "a".repeat(64), 5)
            .await
            .unwrap();
        store
            .run(|conn| {
                let view = snapshot(&conn, "project-a", 1, true)?;
                assert!(view
                    .local
                    .iter()
                    .any(|delivery| delivery.digest == "a".repeat(64)));
                conn.execute_batch(
                    "UPDATE desktop_chat_sessions SET snapshot='{}' WHERE id=1;
                 INSERT INTO desktop_chat_sessions (id,title,snapshot) VALUES(2,'',NULL);
                 UPDATE conversation SET body='{}' WHERE id=1;",
                )
                .map_err(db)?;
                assert!(snapshot(&conn, "project-a", 1, true).is_err());
                let view = snapshot(&conn, "project-a", 2, true)?;
                assert!(view.tasks.is_empty() && view.remote.is_empty());
                assert_eq!(view.local.len(), 2);
                assert!(view
                    .local
                    .iter()
                    .all(|delivery| delivery.artifact.task_id.is_none()));
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn collect_plan(store: &ChatStore, model: ModelSelection, column: &str) {
        let (rev, mut c) = store.load().await.unwrap();
        let turn = c.record_research_plan("trial", "研究需求", "已记录".into());
        store
            .reserve_mixed_with_decision(
                rev,
                c,
                turn,
                ResearchPlanRegistration {
                    databases: Vec::new(),
                    topic: "public topic".into(),
                    goal: "research goal".into(),
                    project: "project A".into(),
                    targets: vec![("node-a".into(), "/exp".into(), "remote/tool.py".into())],
                    config: Some((model, 5)),
                    required_metrics: vec!["accuracy".into()],
                },
            )
            .await
            .unwrap();
        if let Some(claim) = store.decision_claim().await.unwrap() {
            assert!(store
                .decision_apply(&claim, Ok(Proposal::Plan { steps: vec![1, 2] }))
                .await
                .unwrap());
        }
        let tok = store
            .mixed_claim_local("trial".into(), 1)
            .await
            .unwrap()
            .unwrap();
        store
            .mixed_local_result(
                "trial".into(),
                1,
                tok,
                Ok("1. Example study\nDOI：https://doi.org/10.1234/example".into()),
            )
            .await
            .unwrap();
        assert!(store
            .mixed_remote_ready(
                "trial".into(),
                2,
                Binding {
                    host: "node-a".into(),
                    helper: "remote/tool.py".into(),
                    reason: "checked".into(),
                    fingerprint: "remote-inode".into()
                }
            )
            .await
            .unwrap());
        let mut job = store.jobs(true).await.unwrap().pop().unwrap();
        assert!(store.claim(job.operation.clone()).await.unwrap());
        job.version += 1;
        store
            .observed(
                job,
                "succeeded".into(),
                String::new(),
                Some(format!(
                    "metrics.csv · 1 行数据\n{column}: n=1, mean=1, min=1, max=1"
                )),
                Some(0),
            )
            .await
            .unwrap();
    }

    async fn overview_state(store: &ChatStore) -> &'static str {
        store
            .run(|conn| {
                conn.pragma_update(None, "query_only", true).map_err(db)?;
                let view = snapshot(&conn, "project A", 1, false)?;
                conn.pragma_update(None, "query_only", false).map_err(db)?;
                let task = &view.tasks[0];
                assert_eq!((task.finished, task.total), (3, 3));
                Ok(task.state)
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn local_plan_requires_every_requested_metric_before_showing_success() {
        for (column, expected) in [("loss", "needs_evidence"), ("accuracy", "succeeded")] {
            let folder = tempfile::tempdir().unwrap();
            let store = ChatStore::new(folder.path().into());
            collect_plan(&store, ModelSelection::local(), column).await;
            assert_eq!(overview_state(&store).await, expected);
        }
    }

    #[tokio::test]
    async fn finished_steps_still_need_a_final_model_decision() {
        use kagent_core::agent::decision::Slot;

        let folder = tempfile::tempdir().unwrap();
        let store = ChatStore::new(folder.path().into());
        let model = ModelSelection {
            provider: crate::models::catalog::ModelProvider::Custom,
            model: Some("planner".into()),
            base_url: Some("http://localhost:8080/v1".into()),
        };
        collect_plan(&store, model, "accuracy").await;
        assert_eq!(overview_state(&store).await, "ready");
        let claim = store.decision_claim().await.unwrap().unwrap();
        assert_eq!(overview_state(&store).await, "thinking");
        assert!(store
            .decision_apply(
                &claim,
                Ok(Proposal::Clarify {
                    slot: Slot::Unit,
                    question: "用什么单位？".into()
                })
            )
            .await
            .unwrap());
        assert_eq!(overview_state(&store).await, "needs_clarification");
        let revision = store
            .decision_view("trial".into())
            .await
            .unwrap()
            .unwrap()
            .revision;
        store
            .decision_answer("trial".into(), revision, "百分比".into())
            .await
            .unwrap();
        let claim = store.decision_claim().await.unwrap().unwrap();
        assert!(store
            .decision_apply(&claim, Ok(Proposal::Finish {}))
            .await
            .unwrap());
        assert_eq!(overview_state(&store).await, "succeeded");
    }
}
