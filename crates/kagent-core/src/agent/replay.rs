//! Rebuild the accepted operations of one explicit workflow from its durable events.
use super::workflow::{assess_workflow, OperationReceipt, WorkflowAssessment, WorkflowPhase};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowEvent {
    /// Database sequence. Other tasks can consume the numbers in between.
    pub seq: i64,
    pub task_id: String,
    pub operation: String,
    pub step_index: usize,
    pub host: String,
    pub workdir: String,
    pub state: String,
    /// The operation CAS version. Output-only polls can advance it without a state event.
    pub version: i64,
    pub exit_code: Option<i32>,
    pub origin: String,
    /// UTC Unix milliseconds. A migrated snapshot has no observed transition time.
    pub timestamp: Option<i64>,
}

impl WorkflowEvent {
    fn receipt(&self) -> OperationReceipt<'_> {
        OperationReceipt {
            step: self.step_index,
            host: &self.host,
            operation: &self.operation,
            state: &self.state,
            exit_code: self.exit_code,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct WorkflowReplay {
    pub assessment: WorkflowAssessment,
    /// Last consistent observation per bound operation, ordered by step and host.
    pub operations: Vec<WorkflowEvent>,
    pub issue: Option<String>,
}

#[derive(Default)]
struct Projection<'a> {
    slots: BTreeMap<(usize, &'a str), &'a WorkflowEvent>,
    identities: BTreeSet<&'a str>,
}

impl<'a> Projection<'a> {
    fn apply(
        &mut self,
        event: &'a WorkflowEvent,
        task_id: &str,
        steps: usize,
        hosts: &BTreeSet<&str>,
    ) -> Result<(), &'static str> {
        if event.task_id != task_id
            || event.seq <= 0
            || event.version < 0
            || !(1..=steps).contains(&event.step_index)
            || !hosts.contains(event.host.as_str())
            || event.operation.trim().is_empty()
            || event.workdir.trim().is_empty()
        {
            return Err("事件的任务、步骤或主机绑定无效。");
        }
        if event.receipt().phase() == WorkflowPhase::Unknown
            && !(event.state == "unknown" && event.exit_code.is_none())
        {
            return Err("作业状态和退出码不一致。");
        }
        let slot = (event.step_index, event.host.as_str());
        match self.slots.get(&slot) {
            None => {
                let initial = if event.step_index == 1 {
                    "queued"
                } else {
                    "waiting"
                };
                let is_baseline = event.origin == "legacy_snapshot" && event.timestamp.is_none();
                if !is_baseline && !(event.origin == "created" && event.state == initial) {
                    return Err("缺少有效的初始意图或历史快照。");
                }
                if !self.identities.insert(&event.operation) {
                    return Err("同一操作编号被绑定到了不同步骤或主机。");
                }
            }
            Some(prior) => {
                if event.operation != prior.operation || event.workdir != prior.workdir {
                    return Err("已登记操作的身份或工作目录发生冲突。");
                }
                if event.origin != "transition"
                    || event.version <= prior.version
                    || !can_transition(&prior.state, &event.state)
                {
                    return Err("作业版本或状态转移与之前的回执冲突。");
                }
                if event.step_index > 1
                    && matches!(event.state.as_str(), "queued" | "starting")
                    && !hosts.iter().all(|host| {
                        self.slots
                            .get(&(event.step_index - 1, *host))
                            .is_some_and(|p| p.receipt().phase() == WorkflowPhase::Succeeded)
                    })
                {
                    return Err("前一步的全部主机尚未成功，后续步骤已被放行。");
                }
                if event.state == "blocked"
                    && !self.slots.values().any(|p| {
                        p.step_index < event.step_index
                            && matches!(p.state.as_str(), "blocked" | "failed")
                    })
                {
                    return Err("后续步骤被阻止，但未找到失败的前置步骤。");
                }
            }
        }
        self.slots.insert(slot, event);
        Ok(())
    }
}

fn can_transition(from: &str, to: &str) -> bool {
    match from {
        "pending" | "waiting" => matches!(to, "queued" | "blocked"),
        "queued" => to == "starting",
        "starting" | "running" | "unknown" => {
            matches!(to, "running" | "unknown" | "succeeded" | "failed")
        }
        _ => false,
    }
}

/// Read-only replay. A repeated delivery of the same database event has no effect.
/// On conflicting evidence return the last consistent prefix and mark it unverified.
pub fn replay_workflow(
    task_id: &str,
    expected_steps: usize,
    expected_hosts: &[&str],
    events: &[WorkflowEvent],
) -> WorkflowReplay {
    let hosts: BTreeSet<_> = expected_hosts.iter().copied().collect();
    let mut ordered = events.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|event| event.seq);
    let mut projection = Projection::default();
    let mut issue = None;
    for batch in ordered.chunk_by(|a, b| a.seq == b.seq) {
        let event = batch[0];
        if batch.iter().any(|other| *other != event) {
            issue = Some(format!("事件 {} 的内容互相冲突。", event.seq));
            break;
        }
        if let Err(reason) = projection.apply(event, task_id, expected_steps, &hosts) {
            issue = Some(format!("事件 {}：{reason}", event.seq));
            break;
        }
    }
    let receipts: Vec<_> = projection
        .slots
        .values()
        .map(|event| event.receipt())
        .collect();
    let mut assessment = assess_workflow(expected_steps, expected_hosts, &receipts);
    if issue.is_none() {
        if task_id.trim().is_empty()
            || assessment.expected == 0
            || hosts.len() != expected_hosts.len()
            || hosts.iter().any(|host| host.trim().is_empty())
        {
            issue = Some("任务合同缺少有效的步骤或主机。".into());
        } else if receipts.len() != assessment.expected {
            issue = Some("任务合同中有操作缺少初始意图或历史快照。".into());
        } else if assessment.phase == WorkflowPhase::Unknown
            && !receipts.iter().any(|r| r.state == "unknown")
        {
            issue = Some("步骤的执行证据与任务依赖不一致。".into());
        }
    }
    if issue.is_some() {
        assessment.phase = WorkflowPhase::Unknown;
    }
    WorkflowReplay {
        assessment,
        operations: projection.slots.into_values().cloned().collect(),
        issue,
    }
}
