use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Running,
    Stopped,
    Succeeded,
    NoResults,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepSource {
    PowerShell,
    Research,
    Model,
    Local,
    Skill,
}

/// Only the step material actually forwarded by the orchestrator. The user's
/// original message is already stored on the owning turn.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StepInput {
    pub step_id: String,
    pub answer: String,
    pub excerpted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkflowAssignment {
    pub id: String,
    pub name: String,
    pub goal: String,
    pub step_id: String,
    pub title: String,
    pub predecessor_outputs: Vec<StepInput>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SpecialistRef {
    pub id: String,
    pub name: String,
}

/// Application-level messages only. Never store the provider request or
/// response envelope, background preferences, or credentials here.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AgentDispatch {
    pub project: Option<String>,
    pub workflow: Option<WorkflowAssignment>,
    pub specialist: Option<SpecialistRef>,
    pub instructions: String,
    pub reply: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExecutionStep {
    pub id: u64,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StepSource>,
    pub state: StepState,
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<AgentDispatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<u64>,
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
pub struct ExecutionTrace {
    pub steps: Vec<ExecutionStep>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub omitted_steps: usize,
}
