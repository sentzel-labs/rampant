//! Tool call cards: how far a call is, and the text its card shows.

use rampant_model::{ItemStatus, ToolOutcome, ToolResult};

pub mod card;
pub mod details;
pub mod input;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Done,
    Failed,
    /// The run ended before a result arrived, or the user stopped it.
    Interrupted,
}

pub fn tool_state(status: ItemStatus, result: Option<&ToolResult>) -> ToolState {
    match result.map(|r| r.outcome) {
        Some(ToolOutcome::Success) => ToolState::Done,
        Some(ToolOutcome::Error) => ToolState::Failed,
        Some(ToolOutcome::Interrupted) => ToolState::Interrupted,
        None if status == ItemStatus::Interrupted => ToolState::Interrupted,
        None => ToolState::Running,
    }
}
