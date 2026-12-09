//! Pin the report bytes before touching the filesystem. Retries of the same
//! request must never silently export a later version of a running experiment.
use super::{chat::ChatStore, control, jobs, sessions};
use crate::projects::evidence_package::FrozenReport;
use kagent_core::chat::{ChatTurn, Conversation};
use rusqlite::{params, Connection, TransactionBehavior};

#[derive(Clone)]
pub(crate) struct ExportRequest {
    pub expected_session: Option<i64>,
    pub id: String,
    pub project: String,
    pub task: Option<String>,
    pub question: String,
}

pub(crate) enum ExportState {
    Pending {
        task: String,
        report: FrozenReport,
    },
    Delivered {
        turn: ChatTurn,
        digest: String,
        size: u64,
        package: Option<String>,
    },
}

fn db(e: rusqlite::Error) -> String {
    format!("读写报告导出记录失败：{e}")
}

fn active_session(conn: &Connection, expected: Option<i64>) -> Result<i64, String> {
    sessions::initialize(conn).map_err(db)?;
    let id = conn
        .query_row(
            "SELECT id FROM desktop_chat_sessions WHERE snapshot IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if expected.is_some_and(|expected| expected != id) {
        return Err("科研会话已切换，请重新打开会话。".into());
    }
    Ok(id)
}

fn saved(
    conn: &Connection,
    request: &ExportRequest,
    session: i64,
) -> Result<Option<ExportState>, String> {
    let mut statement = conn
        .prepare(
            "SELECT session_id, project, task_id, question, pending_markdown, sha256, byte_count, evidence_package
         FROM research_report_exports WHERE request_id=?1",
        )
        .map_err(db)?;
    let mut rows = statement.query([&request.id]).map_err(db)?;
    let Some(row) = rows.next().map_err(db)? else {
        return Ok(None);
    };
    let task: String = row.get(2).map_err(db)?;
    if row.get::<_, i64>(0).map_err(db)? != session
        || row.get::<_, String>(1).map_err(db)? != request.project
        || row.get::<_, String>(3).map_err(db)? != request.question
        || request.task.as_ref().is_some_and(|id| id != &task)
    {
        return Err("该请求编号已用于其他会话、项目或任务，请重新发送。".into());
    }
    let package = row.get(7).map_err(db)?;
    if let Some(markdown) = row.get(4).map_err(db)? {
        return Ok(Some(ExportState::Pending {
            task,
            report: FrozenReport { markdown, package },
        }));
    }
    let turn = jobs::previous(conn, &request.id, &request.question)?.ok_or("导出回执缺失。")?;
    Ok(Some(ExportState::Delivered {
        turn,
        digest: row.get(5).map_err(db)?,
        size: row.get(6).map_err(db)?,
        package,
    }))
}

fn conversation(conn: &Connection) -> Result<(i64, Conversation), String> {
    let (revision, body): (i64, String) = conn
        .query_row(
            "SELECT revision,body FROM conversation WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db)?;
    Ok((
        revision,
        serde_json::from_str(&body).map_err(|e| format!("无法解析当前会话：{e}"))?,
    ))
}

fn resolve_task(conn: &Connection, request: &ExportRequest) -> Result<String, String> {
    if let Some(id) = &request.task {
        return Ok(id.clone());
    }
    let (_, chat) = conversation(conn)?;
    if let Some(id) = chat.project_plan(&request.project) {
        return Ok(id.into());
    }
    // Legacy sessions predate the explicit project-to-plan binding. Only
    // consider IDs actually retained in this session, newest first.
    let mut lookup = conn
        .prepare("SELECT 1 FROM mixed_plans WHERE id=?1 AND project=?2")
        .map_err(db)?;
    for turn in chat.history().iter().rev().chain(chat.latest_task()) {
        if let Some(id) = turn
            .request_id
            .as_deref()
            .filter(|_| turn.mode == "research_plan")
        {
            if lookup.exists(params![id, request.project]).map_err(db)? {
                return Ok(id.into());
            }
        }
    }
    Err(
        "当前会话还没有此项目的研究计划。可从「任务」查看编号，再发送「导出研究报告 任务编号」。"
            .into(),
    )
}

impl ChatStore {
    pub(crate) async fn prepare_report(
        &self,
        request: ExportRequest,
        render: fn(control::ResearchSnapshot) -> Result<FrozenReport, String>,
    ) -> Result<ExportState, String> {
        self.run(move |mut conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            let session = active_session(&tx, request.expected_session)?;
            if let Some(state) = saved(&tx, &request, session)? {
                return Ok(state);
            }
            if jobs::previous(&tx, &request.id, &request.question)?.is_some() {
                return Err("该请求编号已用于其他任务。".into());
            }
            let task = resolve_task(&tx, &request)?;
            let snapshot = control::snapshot(&tx, &task)?.ok_or("未找到该跨节点研究计划。")?;
            if snapshot.0.project != request.project {
                return Err("请在该研究计划所属的项目中导出报告。".into());
            }
            let report = render(snapshot)?;
            tx.execute(
                "INSERT INTO job_requests(id,turn) VALUES (?1,NULL)",
                [&request.id],
            )
            .map_err(db)?;
            tx.execute(
                "INSERT INTO research_report_exports
                (request_id,session_id,project,task_id,question,pending_markdown,byte_count,evidence_package)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    request.id,
                    session,
                    request.project,
                    task,
                    request.question,
                    report.markdown,
                    report.markdown.len(),
                    report.package
                ],
            )
            .map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(ExportState::Pending { task, report })
        })
        .await
    }

    pub(crate) async fn finish_report(
        &self,
        request: ExportRequest,
        digest: String,
        answer: String,
    ) -> Result<ChatTurn, String> {
        self.run(move |mut conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
            let session = active_session(&tx, request.expected_session)?;
            match saved(&tx, &request, session)?.ok_or("导出请求已清除。")? {
                ExportState::Delivered { turn, .. } => return Ok(turn),
                ExportState::Pending { .. } => (),
            }
            let (revision, mut chat) = conversation(&tx)?;
            let turn = chat.record_job_report(&request.question, answer);
            // Replace this request's reservation with the normal idempotent chat receipt.
            tx.execute("DELETE FROM job_requests WHERE id=?1 AND turn IS NULL", [&request.id]).map_err(db)?;
            jobs::insert_turn(&tx, revision, &mut chat, &turn, &request.id)?;
            tx.execute(
                "UPDATE research_report_exports SET sha256=?2,pending_markdown=NULL WHERE request_id=?1",
                params![request.id, digest],
            ).map_err(db)?;
            tx.commit().map_err(db)?;
            Ok(turn)
        }).await
    }
}
