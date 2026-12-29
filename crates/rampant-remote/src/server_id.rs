//! A registered server's identifier.

use std::fmt;

/// Stable local identifier for a registered remote server entry, independent
/// of its display name or SSH alias.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerId(String);

impl ServerId {
    /// Generates a new stable server registration identifier.
    pub fn generate() -> Self {
        Self(rampant_client::new_action_id().0.to_string())
    }

    /// Parses a non-empty persisted server identifier.
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let raw = raw.into();
        if raw.trim().is_empty() || raw.chars().any(char::is_control) {
            return Err(format!("invalid server id {raw:?}"));
        }
        Ok(Self(raw))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
