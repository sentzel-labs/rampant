//! Remote server setup, SSH preflight, guided headless installation, and
//! explicit server updates.
//!
//! [`SetupMachine`] is a pure state machine decoupled from any UI and from SSH
//! so every transition (missing installation, Cancel returning cleanly, 3-step
//! install staying open until explicit `Done`, rollback before registration,
//! protocol skew, identity mismatch, duplicate alias handling) can be tested
//! deterministically through an injectable [`ServerRunner`].
//!
//! Real SSH execution reuses [`rampant_client::ssh::build_ssh_command`],
//! [`rampant_client::ssh::fetch_status`], and
//! [`rampant_client::bridge::validate_destination`] with no shell interpolation
//! of user input.

mod machine;
mod ssh;
pub mod ssh_config;
mod types;

#[cfg(test)]
mod tests;

use std::time::Duration;

use rampant_update::version::Build;

pub use machine::SetupMachine;
pub use ssh::SshServerRunner;
pub use types::{
    CheckResult, Goal, InstallMode, InstallReceipt, InstallStep, InstallationDetails,
    InstallationStatus, Preflight, ServerRunner, SetupEffect, SetupError, SetupEvent,
    SetupModalEvent, SetupPhase, SetupTarget, SkewKind, StepState, VerifiedServer, Versions,
    classify_protocol_skew, host_label, may_push_headless, may_uninstall,
};

/// Default SSH preflight command timeout.
pub(crate) const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(15);
/// Default SSH install/service command timeout.
pub(crate) const INSTALL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a service that was just started may take to answer. The installer
/// waits as long (`START_TIMEOUT` in `scripts/install-linux`).
pub(crate) const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(20);
/// Pause between two checks of a service that is starting.
pub(crate) const SERVICE_POLL: Duration = Duration::from_millis(500);
/// Cap on captured stdout/stderr from a remote helper command.
pub(crate) const MAX_CMD_OUTPUT: u64 = 256 * 1024;

/// Whether `ours`, the release this app can install, replaces a server's
/// build. It must also be a later build, or the server's rampantd wouldn't
/// give way to it.
pub fn is_outdated(build_id: &str, build_seq: u64, ours: Option<&Build>) -> bool {
    matches!((Build::parse(build_id, build_seq), ours), (Some(theirs), Some(ours))
        if theirs.is_replaced_by(&ours.version, ours.build_seq))
}
