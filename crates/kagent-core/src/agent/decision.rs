//! Bounded decisions for explicitly bound research projects.
use super::{
    comparison::BoundExperiment,
    mixed::{self, MixedStep},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

const MAX_STALLED_PROPOSALS: usize = 8;

/// Proposal fields are closed: models reference existing step ordinals, never commands or paths.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Proposal {
    Plan { steps: Vec<usize> },
    Clarify { slot: Slot, question: String },
    Finish {},
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Goal,
    Dataset,
    Split,
    Unit,
    MetricDefinition,
    Deliverable,
}

impl Slot {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Goal => "研究目标",
            Self::Dataset => "数据集",
            Self::Split => "数据划分",
            Self::Unit => "单位",
            Self::MetricDefinition => "指标定义",
            Self::Deliverable => "交付要求",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct Clarification {
    pub slot: Slot,
    pub question: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    Ready,
    Thinking,
    WaitingEvidence,
    NeedsClarification,
    Completed,
    NoProgress,
    BudgetExhausted,
    ModelError,
}

impl DecisionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ready => "等待决策",
            Self::Thinking => "正在决策",
            Self::WaitingEvidence => "等待步骤证据",
            Self::NeedsClarification => "待用户澄清",
            Self::Completed => "已验收",
            Self::NoProgress => "无进展停机",
            Self::BudgetExhausted => "已达轮数上限",
            Self::ModelError => "模型决策中断",
        }
    }
}

/// Hash only decision-relevant facts. SSH polls, elapsed time and ordinary output during
/// execution must not invalidate a pending proposal or grant it another round.
pub fn evidence_key(steps: &[MixedStep], captures: &BTreeMap<String, BoundExperiment>) -> String {
    let mut ordered: Vec<_> = steps.iter().collect();
    ordered.sort_unstable_by_key(|s| s.ordinal);
    let mut hash = Sha256::new();
    for step in ordered {
        let state = match step.state.as_str() {
            "waiting" | "queued" | "starting" | "running" => "pending",
            other => other,
        };
        let terminal = settled(step);
        let fact = (
            step.ordinal,
            &step.kind,
            &step.host,
            &step.workdir,
            &step.helper,
            &step.dependencies,
            state,
            terminal.then_some((&step.operation, step.exit_code, &step.evidence)),
        );
        hash.update(serde_json::to_vec(&fact).expect("serializable evidence fields"));
    }
    for (operation, bound) in captures {
        let artifact = (operation, &bound.fingerprint, &bound.capture);
        hash.update(serde_json::to_vec(&artifact).expect("serializable artifact evidence"));
    }
    format!("{:x}", hash.finalize())
}

fn settled(step: &MixedStep) -> bool {
    matches!(step.state.as_str(), "succeeded" | "failed" | "blocked")
}

fn executable(step: &MixedStep) -> bool {
    matches!(step.kind.as_str(), "literature" | "metrics") && step.dependencies.is_empty()
}

/// Each settled metrics branch must independently supply every requested numeric column.
pub fn missing_metrics(steps: &[MixedStep], required: &[String]) -> Vec<(usize, String)> {
    let mut missing = Vec::new();
    if required.is_empty() {
        return missing;
    }
    for step in steps.iter().filter(|s| s.kind == "metrics" && settled(s)) {
        let labels = mixed::verified_metric_labels(step).unwrap_or_default();
        for name in required {
            if !labels.contains(name.as_str()) {
                missing.push((step.ordinal, name.clone()));
            }
        }
    }
    missing
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct Checkpoint {
    pub rounds: u32,
    pub limit: u32,
    pub status: DecisionStatus,
    pub approved: Vec<usize>,
    #[serde(default)]
    pub required_metrics: Vec<String>,
    pub question: Option<Clarification>,
    pub answers: BTreeMap<Slot, String>,
    pub detail: String,
    last_stall: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stalled_proposals: Vec<String>,
}

impl Checkpoint {
    pub fn new(limit: u32) -> Result<Self, String> {
        if limit == 0 {
            return Err("决策轮数上限须为正整数。".into());
        }
        Ok(Self {
            rounds: 0,
            limit,
            status: DecisionStatus::Ready,
            approved: vec![],
            required_metrics: Vec::new(),
            question: None,
            answers: BTreeMap::new(),
            detail: "等待研究计划提案。".into(),
            last_stall: None,
            stalled_proposals: Vec::new(),
        })
    }

    /// A v0.2 plan already authorized all its existing branches, including waiting nodes.
    pub fn adopt(limit: u32, steps: &[MixedStep]) -> Result<Self, String> {
        let mut checkpoint = Self::new(limit)?;
        checkpoint.approved = steps
            .iter()
            .filter(|s| executable(s))
            .map(|s| s.ordinal)
            .collect();
        checkpoint.status = DecisionStatus::WaitingEvidence;
        checkpoint.detail = "继续使用原计划的绑定和已取得的证据。".into();
        checkpoint.reconcile(steps);
        Ok(checkpoint)
    }

    fn batch_settled(&self, steps: &[MixedStep]) -> bool {
        self.approved
            .iter()
            .all(|id| steps.iter().any(|s| s.ordinal == *id && settled(s)))
    }

    pub fn verified(&self, steps: &[MixedStep]) -> bool {
        mixed::verified_complete(steps)
            && steps
                .iter()
                .filter(|s| executable(s))
                .all(|s| self.approved.contains(&s.ordinal))
            && missing_metrics(steps, &self.required_metrics).is_empty()
    }

    fn evidence_gap(&self, steps: &[MixedStep]) -> String {
        let missing = missing_metrics(steps, &self.required_metrics);
        if missing.is_empty() {
            return "尚缺原计划的可核对书目、指标或退出回执，无法验收。".into();
        }
        let labels = missing
            .iter()
            .take(8)
            .map(|(step, name)| format!("步骤 {step} · {name}"))
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "待补证：缺少 {} 项必需的数值指标（{labels}）。",
            missing.len()
        )
    }

    /// Refresh without spending a decision. The caller persists any changed checkpoint.
    pub fn reconcile(&mut self, steps: &[MixedStep]) {
        if self.status == DecisionStatus::WaitingEvidence && self.batch_settled(steps) {
            self.ready("已放行的步骤有了结果，可复核证据或选择下一批步骤。");
        } else if self.status == DecisionStatus::Completed && !self.verified(steps) {
            self.ready(&self.evidence_gap(steps));
        }
    }

    pub fn needs_decision(&self, steps: &[MixedStep]) -> bool {
        self.rounds < self.limit
            && (self.status == DecisionStatus::Ready
                || self.status == DecisionStatus::WaitingEvidence && self.batch_settled(steps))
    }

    /// Start only after reconcile and the durable request claim. Reads and polls never call this.
    pub fn begin_round(&mut self) -> Result<(), String> {
        if self.status != DecisionStatus::Ready || self.rounds >= self.limit {
            return Err("当前没有可领取的科研决策。".into());
        }
        self.rounds += 1;
        self.status = DecisionStatus::Thinking;
        // The next model sees the last validation feedback as the reason for this round.
        Ok(())
    }

    fn ready(&mut self, detail: &str) {
        if self.rounds >= self.limit {
            self.status = DecisionStatus::BudgetExhausted;
            self.detail = format!("{detail} 已达到本任务的 {} 轮上限。", self.limit);
        } else {
            self.status = DecisionStatus::Ready;
            self.detail = detail.into();
        }
    }

    fn clear_stalls(&mut self) {
        self.last_stall = None;
        self.stalled_proposals.clear();
    }

    fn stall(&mut self, action: String, evidence: &str, reason: &str) {
        if let Some((previous, observed)) = &self.last_stall {
            if observed != evidence {
                self.stalled_proposals.clear();
            } else if self.stalled_proposals.is_empty() {
                // Checkpoints written before cycle detection retained one stalled action.
                self.stalled_proposals.push(previous.clone());
            }
        }
        if self.stalled_proposals.len() == MAX_STALLED_PROPOSALS {
            self.stalled_proposals.remove(0);
        }
        self.stalled_proposals.push(action.clone());
        self.last_stall = Some((action, evidence.to_owned()));

        let count = self.stalled_proposals.len();
        let repeated = (1..=count / 2).any(|len| {
            self.stalled_proposals[count - 2 * len..count - len]
                == self.stalled_proposals[count - len..]
        });
        if repeated {
            self.status = DecisionStatus::NoProgress;
            self.detail = format!("相同证据下反复出现同一组无效提案，模型决策已停止。{reason}");
        } else {
            self.ready(reason);
        }
    }

    pub fn apply(&mut self, proposal: Proposal, steps: &[MixedStep], evidence: &str) {
        // The storage adapter also compares the claimed revision, model and evidence key.
        if self.status != DecisionStatus::Thinking {
            return;
        }
        match proposal {
            Proposal::Plan {
                steps: mut requested,
            } => {
                requested.sort_unstable();
                requested.dedup();
                if requested.is_empty()
                    || requested
                        .iter()
                        .any(|id| !steps.iter().any(|s| s.ordinal == *id && executable(s)))
                {
                    self.stall(
                        format!("plan:{requested:?}"),
                        evidence,
                        "提案须选择原计划中有效的书目或指标步骤编号。",
                    );
                    return;
                }
                let new: Vec<_> = requested
                    .iter()
                    .copied()
                    .filter(|i| !self.approved.contains(i))
                    .collect();
                if new.is_empty() {
                    self.stall(
                        format!("plan:{requested:?}"),
                        evidence,
                        "这些步骤已经放行。请复核现有证据或选择未放行的步骤。",
                    );
                    return;
                }
                self.approved.extend(&new);
                self.approved.sort_unstable();
                self.clear_stalls();
                self.status = DecisionStatus::WaitingEvidence;
                self.detail = format!("已放行步骤 {new:?}，等待执行证据。");
                self.reconcile(steps);
            }
            Proposal::Clarify { slot, question } => {
                let question = question.trim();
                if question.is_empty()
                    || question.len() > 512
                    || question.chars().any(char::is_control)
                    || self.answers.contains_key(&slot)
                {
                    self.stall(
                        format!("clarify:{slot:?}"),
                        evidence,
                        "澄清问题必须针对尚未回答的研究条件，且应为一条简短问题。",
                    );
                    return;
                }
                if self.rounds >= self.limit {
                    self.ready("继续澄清需要额外的决策轮次。");
                    return;
                }
                self.clear_stalls();
                self.status = DecisionStatus::NeedsClarification;
                self.detail = question.into();
                self.question = Some(Clarification {
                    slot,
                    question: question.into(),
                });
            }
            Proposal::Finish {} => {
                if !self.verified(steps) {
                    self.stall("finish".into(), evidence, &self.evidence_gap(steps));
                    return;
                }
                self.status = DecisionStatus::Completed;
                self.clear_stalls();
                self.detail = "已核实本机书目和各指定节点的指标产物。".into();
            }
        }
    }

    pub fn answer(&mut self, text: &str) -> Result<(), String> {
        if self.status != DecisionStatus::NeedsClarification {
            return Err("当前没有待回答的问题。".into());
        }
        let text = text.trim();
        if text.is_empty() || text.len() > 1024 || text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err("请填写 1 至 1024 字节的澄清答复。".into());
        }
        let question = self.question.take().ok_or("缺少待回答的问题。")?;
        self.answers.insert(question.slot, text.into());
        self.clear_stalls();
        self.ready("已记录本次澄清，可以继续决策。");
        Ok(())
    }

    pub fn discard_stale(&mut self) {
        if self.status == DecisionStatus::Thinking {
            self.ready("决策期间证据或模型已更新，过期提案已丢弃。");
        }
    }

    pub fn supplement(&mut self) {
        self.clear_stalls();
        self.question = None;
        if self.status == DecisionStatus::WaitingEvidence {
            self.detail = "已记录补充要求，等待已放行步骤的证据。".into();
        } else {
            self.ready("研究要求已更新，请按新要求复核原有证据。");
        }
    }

    pub fn model_error(&mut self, message: String) {
        if self.status == DecisionStatus::Thinking {
            self.status = DecisionStatus::ModelError;
            self.detail = message;
        }
    }

    pub fn retry_model(&mut self) {
        if matches!(
            self.status,
            DecisionStatus::ModelError | DecisionStatus::Thinking | DecisionStatus::NoProgress
        ) {
            self.ready("将从已有证据继续科研决策。");
        }
    }
}
