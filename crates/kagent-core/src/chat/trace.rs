use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Running,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExecutionStep {
    pub id: u64,
    pub label: String,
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
