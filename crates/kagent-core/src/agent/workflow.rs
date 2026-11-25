//! A plan fixes one working directory and host scope for an ordered list of jobs.
use crate::dispatch::{parse_request, split_workdir, JobKind, JobRequest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowPlan {
    pub steps: Vec<JobRequest>,
}

const MAX_STEPS: usize = 8;

/// A conversational question yields None. An incomplete or ambiguous command
/// yields an error and never yields an executable prefix of the request.
pub fn parse_workflow(question: &str) -> Result<Option<WorkflowPlan>, String> {
    let error = match parse_request(question) {
        Ok(job) => return Ok(job.map(|job| WorkflowPlan { steps: vec![job] })),
        Err(error) => error,
    };
    let text = question
        .trim()
        .trim_end_matches(['。', '！', '!'])
        .trim_end();
    if text.len() > 4096 || text.chars().any(char::is_control) {
        return Err(error);
    }
    let (_, _, tail) = split_workdir(text).ok_or_else(|| error.clone())?;
    // Split only after the full path. Quoted paths may themselves contain 再 or 然后.
    let scope_and_path = &text[..text.len() - tail.len()];
    let tail = tail.trim_start();
    let tail = tail.strip_prefix(['下', '中']).unwrap_or(tail).trim_start();
    let normalized = tail.replace("然后", "再");
    let mut clauses = normalized.split('再').peekable();
    let first = clauses.next().unwrap_or_default().trim_end();
    if clauses.peek().is_none() {
        return Err(error);
    }
    let first = first.strip_suffix(['，', ',']).unwrap_or(first).trim();
    let first = first.strip_prefix('先').unwrap_or(first).trim_start();
    let first =
        parse_request(&format!("{scope_and_path} {first}"))?.ok_or_else(|| error.clone())?;
    let mut steps = vec![first.clone()];
    while let Some(clause) = clauses.next() {
        if steps.len() >= MAX_STEPS {
            return Err(format!("单个任务最多 {MAX_STEPS} 步，请拆分任务后提交。"));
        }
        let clause = clause.trim_end();
        let clause = if clauses.peek().is_some() {
            clause.strip_suffix(['，', ',']).unwrap_or(clause)
        } else {
            clause
        };
        let kind = JobKind::from_instruction(clause).ok_or_else(|| error.clone())?;
        steps.push(JobRequest {
            kind,
            ..first.clone()
        });
    }
    Ok(Some(WorkflowPlan { steps }))
}

/// Latest durable observation for one assigned operation. Steps are numbered from one.
#[derive(Clone, Copy, Debug)]
pub struct OperationReceipt<'a> {
    pub step: usize,
    pub host: &'a str,
    pub operation: &'a str,
    pub state: &'a str,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowPhase {
    Queued,
    Active,
    Blocked,
    Failed,
    Unknown,
    Succeeded,
}

impl WorkflowPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "已排队",
            Self::Active => "进行中",
            Self::Blocked => "受阻",
            Self::Failed => "失败",
            Self::Unknown => "待核实",
            Self::Succeeded => "已完成",
        }
    }
}

impl OperationReceipt<'_> {
    pub(super) fn phase(self) -> WorkflowPhase {
        match (self.state, self.exit_code) {
            ("succeeded", Some(0)) => WorkflowPhase::Succeeded,
            ("failed", Some(1..=255) | None) => WorkflowPhase::Failed,
            ("queued" | "pending" | "waiting", None) => WorkflowPhase::Queued,
            ("running" | "starting", None) => WorkflowPhase::Active,
            ("blocked", None) => WorkflowPhase::Blocked,
            _ => WorkflowPhase::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WorkflowAssessment {
    pub phase: WorkflowPhase,
    pub succeeded: usize,
    pub expected: usize,
}

/// Assess current receipts against the host/step contract saved at submission.
/// Ambiguous identity or a gap in the ledger takes precedence over any status.
pub fn assess_workflow(
    expected_steps: usize,
    expected_hosts: &[&str],
    receipts: &[OperationReceipt<'_>],
) -> WorkflowAssessment {
    use WorkflowPhase::*;

    let mut assessment = WorkflowAssessment {
        phase: Unknown,
        succeeded: 0,
        expected: expected_steps
            .checked_mul(expected_hosts.len())
            .unwrap_or(0),
    };
    let hosts: BTreeSet<_> = expected_hosts.iter().copied().collect();
    if assessment.expected == 0
        || hosts.len() != expected_hosts.len()
        || hosts.iter().any(|host| host.trim().is_empty())
    {
        return assessment;
    }
    let mut slots = BTreeMap::new();
    let mut operations = BTreeSet::new();
    for row in receipts {
        if !(1..=expected_steps).contains(&row.step)
            || !hosts.contains(row.host)
            || row.operation.trim().is_empty()
            || !operations.insert(row.operation)
            || slots.insert((row.host, row.step), row.phase()).is_some()
        {
            return assessment;
        }
    }
    let mut accepted_per_step = BTreeMap::<usize, usize>::new();
    for (&(_, step), &phase) in &slots {
        if phase == Succeeded {
            *accepted_per_step.entry(step).or_default() += 1;
        }
    }
    for (&(_, step), &phase) in &slots {
        // Every host must finish the preceding step before the next step runs.
        if step > 1
            && matches!(phase, Active | Failed | Succeeded)
            && accepted_per_step.get(&(step - 1)) != Some(&hosts.len())
        {
            return assessment;
        }
    }
    assessment.succeeded = slots.values().filter(|phase| **phase == Succeeded).count();
    let has = |phase| slots.values().any(|value| *value == phase);
    assessment.phase = if slots.len() != assessment.expected || has(Unknown) {
        Unknown
    } else if has(Failed) {
        Failed
    } else if has(Blocked) {
        Blocked
    } else if assessment.succeeded == assessment.expected {
        Succeeded
    } else if has(Active) || assessment.succeeded > 0 {
        Active
    } else {
        Queued
    };
    assessment
}
