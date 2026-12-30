//! agy's `define_subagent` call, which names a type of worker that later
//! `invoke_subagent` calls start by its name, and shows as a line of the
//! transcript of its own.

use rampant_model::ItemBody;

/// agy's tool that defines a subagent type.
pub const DEFINE_SUBAGENT: &str = "define_subagent";

/// Whether `body` is a call defining a subagent type, which shows as a
/// line of its own rather than a card.
pub fn defines_subagent(body: &ItemBody) -> bool {
    matches!(body, ItemBody::ToolCall { name, .. } if name == DEFINE_SUBAGENT)
}
