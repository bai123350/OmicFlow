//! Application-level agent contract shared by the desktop and future clients.
pub mod comparison;
pub mod dataset;
pub mod decision;
pub mod execution;
pub mod intervention;
pub mod memory;
pub mod mixed;
pub mod node;
pub mod replay;
pub mod reports;
pub mod research;
pub mod research_loop;
mod runtime;
pub mod workflow;
pub use runtime::valid_id as valid_request_id;
pub use runtime::{respond, AgentServices, ChatProposal};
