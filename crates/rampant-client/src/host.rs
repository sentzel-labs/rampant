//! Which daemon owns something: this machine's, or a registered server's.

use std::fmt;

/// Stable local identifier for a registered remote server entry, independent
/// of its display name or SSH alias.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerId(String);

impl ServerId {
    /// Generates a new stable server registration identifier.
    pub fn generate() -> Self {
        Self(crate::new_action_id().0.to_string())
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

/// Identifies the daemon owning a session, project, worktree, draft, or view.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HostId {
    Local,
    Remote(ServerId),
}

impl HostId {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }

    pub fn remote_id(&self) -> Option<&ServerId> {
        match self {
            Self::Local => None,
            Self::Remote(id) => Some(id),
        }
    }

    /// Qualifies a native daemon identifier with this host.
    pub fn bind<T>(&self, value: T) -> Hosted<T> {
        Hosted {
            host: self.clone(),
            value,
        }
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => f.write_str("local"),
            Self::Remote(id) => write!(f, "remote:{id}"),
        }
    }
}

/// A native daemon identifier qualified by its owning [`HostId`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hosted<T> {
    pub host: HostId,
    pub value: T,
}

impl<T> Hosted<T> {
    pub fn new(host: HostId, value: T) -> Self {
        Self { host, value }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Hosted<U> {
        Hosted {
            host: self.host,
            value: f(self.value),
        }
    }
}
