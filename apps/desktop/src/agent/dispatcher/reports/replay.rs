use super::{state_label, ChatStore, PAGE_SIZE};
use kagent_core::agent::{replay::WorkflowEvent, workflow::WorkflowPhase};
use serde::Serialize;
use std::fmt::Write;

#[derive(Serialize)]
pub(crate) struct ReplayPage {
    task_id: String,
    page: usize,
    pages: usize,
    total_events: usize,
    phase: &'static str,
    phase_note: Option<&'static str>,
    steps: usize,
    operations: usize,
    accepted: usize,
    expected: usize,
    has_baseline: bool,
    issue: Option<String>,
    /// The sidebar uses the validated projection, independent of the event page.
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_operations: Option<Vec<EventView>>,
    events: Vec<EventView>,
}

#[derive(Serialize)]
struct EventView {
    seq: i64,
    step: usize,
    host: String,
    operation: String,
    workdir: String,
    state: &'static str,
    source: &'static str,
    exit_code: Option<i32>,
    timestamp: Option<i64>,
}

impl From<WorkflowEvent> for EventView {
    fn from(event: WorkflowEvent) -> Self {
        Self {
            seq: event.seq,
            step: event.step_index,
            host: event.host,
            operation: event.operation,
            workdir: event.workdir,
            state: state_label(&event.state, event.exit_code),
            source: match event.origin.as_str() {
                "created" => "作业登记",
                "transition" => "状态变更",
                "legacy_snapshot" => "旧版快照",
                _ => "来源待核实",
            },
            exit_code: event.exit_code,
            timestamp: event.timestamp,
        }
    }
}

pub(super) async fn read(store: &ChatStore, id: &str, page: usize) -> Result<ReplayPage, String> {
    if id.trim().is_empty() || id.chars().any(char::is_control) {
        return Err("请提供有效的任务编号。".into());
    }
    if page == 0 {
        return Err("回放页码从 1 开始。".into());
    }
    let history = store
        .workflow_history(id.to_owned())
        .await?
        .ok_or_else(|| format!("没有找到编号为 {id} 的远端任务。输入“任务列表”查看现有编号。"))?;
    let total_events = history.events.len();
    let pages = total_events.div_ceil(PAGE_SIZE).max(1);
    if page > pages {
        return Err(format!(
            "任务 {id} 共有 {pages} 页事件，请输入 1 至 {pages} 之间的页码。"
        ));
    }
    let replay = history.replay(id);
    let has_baseline = history.events.iter().any(|e| e.origin == "legacy_snapshot");
    let phase_note = match replay.assessment.phase {
        WorkflowPhase::Unknown if replay.issue.is_none() => {
            Some("远端作业的运行结果尚待按原操作编号核对。")
        }
        WorkflowPhase::Failed => Some("已有作业返回失败状态，复查原始输出可查询任务结果。"),
        WorkflowPhase::Blocked => Some("有步骤受前置作业的结果阻止。"),
        _ => None,
    };
    Ok(ReplayPage {
        task_id: id.to_owned(),
        page,
        pages,
        total_events,
        phase: replay.assessment.phase.label(),
        phase_note,
        steps: history.steps,
        operations: replay.operations.len(),
        accepted: replay.assessment.succeeded,
        expected: replay.assessment.expected,
        has_baseline,
        issue: replay.issue,
        latest_operations: (page == 1)
            .then(|| replay.operations.into_iter().map(EventView::from).collect()),
        events: history
            .events
            .into_iter()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(EventView::from)
            .collect(),
    })
}

impl ReplayPage {
    pub(super) fn answer(&self) -> String {
        let mut answer = format!(
            "任务回放 · {}\n{} · {} 步 · {} 项操作 · 已验收 {}/{}",
            self.task_id, self.phase, self.steps, self.operations, self.accepted, self.expected
        );
        if self.has_baseline {
            answer.push_str("\n部分记录从旧版快照开始，快照之前的转换时间和过程未知。");
        }
        if let Some(issue) = &self.issue {
            write!(answer, "\n需核实：{issue}").unwrap();
        } else if let Some(note) = self.phase_note {
            write!(answer, "\n{note}").unwrap();
        }
        write!(
            answer,
            "\n事件 · 第 {}/{} 页 · 共 {} 条",
            self.page, self.pages, self.total_events
        )
        .unwrap();
        for event in &self.events {
            write!(
                answer,
                "\n#{} · {} · 第 {} 步 · {} · {} · {} · {}",
                event.seq,
                event.source,
                event.step,
                event.host,
                event.workdir,
                event.operation,
                event.state
            )
            .unwrap();
            if let Some(code) = event.exit_code {
                write!(answer, " · 退出码 {code}").unwrap();
            }
        }
        if self.page < self.pages {
            write!(
                answer,
                "\n下一页：任务回放 {} 第{}页",
                self.task_id,
                self.page + 1
            )
            .unwrap();
        }
        answer
    }
}
