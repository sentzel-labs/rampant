//! Corrections the user repeats to agents (`FetchReq::RuleSuggestions`):
//! prompts that told an agent it was wrong, alike across sessions of a
//! project, which could become a lint rule or a test in the codebase.

use serde::{Deserialize, Serialize};

/// A correction said in several sessions of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSuggestion {
    /// The correction as the user said it once, the shortest of them.
    pub text: String,
    /// How many sessions it was said in.
    pub sessions: u32,
    /// Other ways it was said, a few at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}
