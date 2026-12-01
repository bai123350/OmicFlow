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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExecutionStep {
    pub id: u64,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StepSource>,
    pub state: StepState,
    pub output: String,
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
pub struct ExecutionTrace {
    pub steps: Vec<ExecutionStep>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub omitted_steps: usize,
}
