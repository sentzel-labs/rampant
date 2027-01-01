//! What a session's subagents are called, and what its lead and they do
//! together ([`status`]).

pub mod agents;
pub mod status;

#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
#[cfg(test)]
mod tests;

pub use agents::{Subagent, Tape, phase_word, stop_action, subagents};
pub use status::{Crew, Status};

use rampant_model::Harness;

/// What a subagent is called where no model is known.
pub const FALLBACK_NAME: &str = "Agent";

/// `model` as people say it, else [`FALLBACK_NAME`].
pub fn display_name(model: Option<&str>) -> String {
    match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(model) => rampant_model::model_short_name(model),
        None => FALLBACK_NAME.to_owned(),
    }
}

/// What subagent model `model` of a session of `harness` is called, with
/// `options` its session's models, as the session's model pill names its
/// lead's: by its listed name where the harness reports its models.
pub fn model_name_in(
    model: &str,
    harness: Harness,
    options: &[rampant_model::ModelOption],
) -> String {
    match harness {
        h if h.caps().reported_models => rampant_model::ModelOption::find(options, model)
            .map_or_else(
                || rampant_model::model_short_name(model),
                |o| o.name.clone(),
            ),
        _ => rampant_model::model_short_name(model),
    }
}
