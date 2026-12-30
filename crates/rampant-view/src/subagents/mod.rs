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

/// The name of model `id` among `options`, and the effort it names: an
/// agent that lists each effort of a model as a model of its own, as agy
/// does, names a model at an effort `<model>-<effort>`, at any effort of
/// its own, listed for the session or not.
pub fn model_variant(id: &str, options: &[rampant_model::ModelOption]) -> (String, Option<String>) {
    match listed_variant(id, options) {
        Some((option, effort)) => (option.name.clone(), effort.map(str::to_owned)),
        None => (rampant_model::model_short_name(id), None),
    }
}

/// The listed model agy model `id` is, or is of at an effort.
pub fn variant_of<'a>(
    id: &str,
    options: &'a [rampant_model::ModelOption],
) -> Option<&'a rampant_model::ModelOption> {
    listed_variant(id, options).map(|(option, _)| option)
}

/// The option model `id` is, with no effort, or is of at the effort its
/// ID names ([`model_variant`]).
fn listed_variant<'a, 'i>(
    id: &'i str,
    options: &'a [rampant_model::ModelOption],
) -> Option<(&'a rampant_model::ModelOption, Option<&'i str>)> {
    if let Some(option) = options.iter().find(|o| o.id == id) {
        return Some((option, None));
    }
    options.iter().find_map(|option| {
        (id.strip_prefix(option.id.as_str()))
            .and_then(|rest| rest.strip_prefix('-'))
            .filter(|e| {
                !option.efforts.is_empty()
                    && !e.is_empty()
                    && e.chars().all(|c| c.is_ascii_alphanumeric())
            })
            .map(|effort| (option, Some(effort)))
    })
}

/// What subagent model `model` of a session of `harness` is called, with
/// `options` its session's models, as the session's model pill names its
/// lead's: by its listed name where the harness reports its models. agy
/// names a model at an effort `<model>-<effort>`, which reads as the
/// model it is of.
pub fn model_name_in(
    model: &str,
    harness: Harness,
    options: &[rampant_model::ModelOption],
) -> String {
    match harness {
        Harness::Agy => model_variant(model, options).0,
        h if h.caps().reported_models => rampant_model::ModelOption::find(options, model)
            .map_or_else(
                || rampant_model::model_short_name(model),
                |o| o.name.clone(),
            ),
        _ => rampant_model::model_short_name(model),
    }
}
