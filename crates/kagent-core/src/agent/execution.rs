//! The worker persists and claims a job before dispatch. Recovery only needs
//! its original location and identifier, never an executable payload.
use crate::dispatch::JobKind;
use std::{future::Future, num::NonZeroU8};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationRef<'a> {
    pub id: &'a str,
    pub host: &'a str,
    pub helper: &'a str,
}

/// A view of the committed job row, assembled after its queued → starting claim.
pub struct PersistedIntent<'a> {
    pub operation: OperationRef<'a>,
    pub kind: JobKind,
    pub workdir: &'a str,
    pub fingerprint: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DispatchError {
    /// The binding was locally invalid or the helper confirmed rejection.
    Rejected(String),
    /// The request might already have reached the helper.
    Unknown(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub operation_id: String,
    pub session: String,
    pub reused: bool,
}

impl Receipt {
    pub fn verify(&self, expected: &str) -> Result<(), DispatchError> {
        if self.operation_id == expected && self.session == format!("kagent-{expected}") {
            Ok(())
        } else {
            Err(DispatchError::Unknown(
                "启动回执与请求的操作或 tmux 会话不符".into(),
            ))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    Unknown,
    Running,
    Succeeded,
    Failed(NonZeroU8),
}

impl Progress {
    /// Decode the helper's state and exit code as a single consistent value.
    pub fn from_wire(phase: &str, code: Option<i32>) -> Result<Self, QueryError> {
        match (phase, code) {
            ("unknown", None) => Ok(Self::Unknown),
            ("running", None) => Ok(Self::Running),
            ("succeeded", Some(0)) => Ok(Self::Succeeded),
            ("failed", Some(code)) => u8::try_from(code)
                .ok()
                .and_then(NonZeroU8::new)
                .map(Self::Failed)
                .ok_or(QueryError::InvalidReceipt),
            _ => Err(QueryError::InvalidReceipt),
        }
    }

    pub fn state_and_exit(&self) -> (&'static str, Option<i32>) {
        match self {
            Self::Unknown => ("unknown", None),
            Self::Running => ("running", None),
            Self::Succeeded => ("succeeded", Some(0)),
            Self::Failed(code) => ("failed", Some(i32::from(code.get()))),
        }
    }
}

#[derive(Debug)]
pub struct JobObservation {
    pub progress: Progress,
    pub output: String,
    pub experiment: Option<MetricArtifactReceipt>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricArtifactReceipt {
    pub workdir: String,
    pub binding: String,
    pub summary: String,
    pub capture: super::comparison::CapturedExperiment,
}

#[derive(Debug)]
pub struct CancelReceipt {
    pub state: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub experiment: Option<MetricArtifactReceipt>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueryError {
    Unavailable(String),
    InvalidReceipt,
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(reason) => f.write_str(reason),
            Self::InvalidReceipt => f.write_str("远端回执格式、操作编号或退出状态不一致"),
        }
    }
}

pub trait JobBackend: Sync {
    fn dispatch(
        &self,
        intent: &PersistedIntent<'_>,
    ) -> impl Future<Output = Result<Receipt, DispatchError>> + Send;
    fn observe(
        &self,
        operation: &OperationRef<'_>,
    ) -> impl Future<Output = Result<JobObservation, QueryError>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextAction {
    ClaimAndDispatch,
    Observe,
    Idle,
}

pub fn next_action(persisted_state: &str) -> NextAction {
    match persisted_state {
        "queued" => NextAction::ClaimAndDispatch,
        "starting" | "unknown" | "running" => NextAction::Observe,
        _ => NextAction::Idle,
    }
}
