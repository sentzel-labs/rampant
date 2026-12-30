//! What a host's status says: a few words beside its name, their tone,
//! and a sentence about what to do, as the desktop app's Settings rows
//! and host headers say it.

use rampant_client::sync::state::refusal_text;
use rampant_remote::hosts::{HostStatus, in_use_text};

use crate::status::Tone;

/// A host's status as the TUI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub label: &'static str,
    pub tone: Tone,
    /// What to know or do about it, if there is something.
    pub detail: Option<String>,
}

fn of(label: &'static str, tone: Tone, detail: Option<String>) -> Health {
    Health {
        label,
        tone,
        detail,
    }
}

/// The health of the host `name` whose status is `status`: `outdated` if
/// this build can update it, `failed` if its client couldn't be made, with
/// `pending` launches not yet decided on.
pub fn health(
    name: &str,
    status: &HostStatus,
    outdated: bool,
    failed: Option<&str>,
    pending: usize,
) -> Health {
    if let Some(why) = failed {
        return of("Can't connect", Tone::Bad, Some(why.to_owned()));
    }
    match status {
        HostStatus::ExplicitlyDisconnected => of(
            "Disconnected",
            Tone::Plain,
            Some(format!("Reconnect to see {name}'s agents again.")),
        ),
        HostStatus::IdentityMismatch(_) => of(
            "Identity changed",
            Tone::Bad,
            Some(format!(
                "{name} isn't the server this machine paired with. Add it again to pair with it anew."
            )),
        ),
        HostStatus::Ready if outdated => of(
            "Update available",
            Tone::Busy,
            Some(format!("A newer Rampant can be installed on {name}.")),
        ),
        HostStatus::Ready => of("Connected", Tone::Good, None),
        HostStatus::InUse => of("In use elsewhere", Tone::Busy, Some(in_use_text(name))),
        HostStatus::Incompatible(reason) => {
            of("Update needed", Tone::Busy, Some(refusal_text(reason)))
        }
        HostStatus::CrashLoop { detail } => of("Needs setup", Tone::Bad, Some(detail.clone())),
        HostStatus::Connecting | HostStatus::Synchronizing => of("Connecting…", Tone::Busy, None),
        HostStatus::Unavailable if pending > 0 => of(
            "Offline · pending launch",
            Tone::Busy,
            Some(format!(
                "{name} can't be reached. Its launches are checked on once it can."
            )),
        ),
        HostStatus::Unavailable => of(
            "Offline",
            Tone::Busy,
            Some(format!("{name} can't be reached. Rampant keeps trying.")),
        ),
    }
}

impl super::Info {
    pub fn health(&self) -> Health {
        health(
            self.name(),
            &self.status,
            self.outdated,
            self.failed.as_deref(),
            self.record.pending_launches.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_to_connect_says_why_before_the_status() {
        let h = health("build", &HostStatus::Ready, false, Some("bad host"), 0);
        assert_eq!(h.label, "Can't connect");
        assert_eq!(h.detail.as_deref(), Some("bad host"));
    }

    #[test]
    fn an_offline_server_with_a_launch_says_so() {
        let h = health("build", &HostStatus::Unavailable, false, None, 1);
        assert_eq!(h.label, "Offline · pending launch");
        let h = health("build", &HostStatus::Unavailable, false, None, 0);
        assert_eq!(h.label, "Offline");
        let h = health("build", &HostStatus::Ready, true, None, 0);
        assert_eq!((h.label, h.tone), ("Update available", Tone::Busy));
        let h = health("build", &HostStatus::InUse, false, None, 0);
        assert!(h.detail.unwrap().contains("connected to build"));
    }
}
