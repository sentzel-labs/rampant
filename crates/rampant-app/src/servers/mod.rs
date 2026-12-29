//! The GPUI side of remote server setup: the modal that drives
//! [`rampant_remote::servers::SetupMachine`] with an injectable
//! [`ServerRunner`], its step list, and what a Settings row says of a
//! registered server.
//!
//! The state machine, its types and the SSH runner live in
//! [`rampant_remote::servers`]; they are re-exported here for the rest of
//! the app.

mod modal;
mod progress;
mod view;

#[cfg(test)]
mod tests;

use gpui::{App, KeyBinding, actions};

use crate::style;

pub use modal::ServerSetupModal;
pub use rampant_remote::servers::{
    InstallationStatus, Preflight, ServerRunner, SetupError, SetupModalEvent, SetupTarget,
    SkewKind, SshServerRunner, classify_protocol_skew, may_push_headless,
};

#[cfg(test)]
pub use rampant_remote::servers::{CheckResult, InstallReceipt, VerifiedServer, Versions};
#[cfg(test)]
use rampant_remote::servers::{SetupEvent, SetupPhase};

actions!(server_setup, [Dismiss, Confirm, Next, Previous]);

pub(super) const KEY_CONTEXT: &str = "ServerSetup";

pub fn init(cx: &mut App) {
    let field = format!("{KEY_CONTEXT} > Editor");
    for ctx in [Some(KEY_CONTEXT), Some(field.as_str())] {
        cx.bind_keys([
            KeyBinding::new("escape", Dismiss, ctx),
            KeyBinding::new("enter", Confirm, ctx),
            KeyBinding::new("down", Next, ctx),
            KeyBinding::new("ctrl-n", Next, ctx),
            KeyBinding::new("up", Previous, ctx),
            KeyBinding::new("ctrl-p", Previous, ctx),
        ]);
    }
}

pub(super) fn field_style() -> rampant_editor::EditorStyle {
    rampant_editor::EditorStyle {
        font_size: style::ty::CODE.design_size(),
        line_height: style::ty::CODE.design_line(),
        ..rampant_ui::find_bar::query_style()
    }
}

/// The status a Settings row shows for a registered host, with what the
/// registry is doing about its version.
pub fn server_status_label(
    host_status: &crate::hosts::HostStatus,
    update: &crate::hosts::RemoteUpdate,
    pending_launches: usize,
) -> (&'static str, gpui::Rgba) {
    use crate::hosts::{HostStatus, UpdateHint};
    match host_status {
        HostStatus::ExplicitlyDisconnected => ("Disconnected", style::muted()),
        HostStatus::IdentityMismatch(_) => ("Identity mismatch", style::fail()),
        _ if update.is_updating() => ("Updating…", style::wait()),
        HostStatus::Ready if matches!(update.hint(), UpdateHint::Failed(_)) => {
            ("Connected · update failed", style::fail())
        }
        HostStatus::Ready => ("Connected", style::run()),
        // Rather than only that it is away.
        HostStatus::Unavailable | HostStatus::Connecting | HostStatus::Synchronizing
            if matches!(update.hint(), UpdateHint::Failed(_)) =>
        {
            ("Update failed", style::fail())
        }
        HostStatus::InUse => ("In use elsewhere", style::wait()),
        HostStatus::Incompatible(_) => match update.hint() {
            UpdateHint::Failed(_) => ("Update failed", style::fail()),
            UpdateHint::ThisApp => ("Update this app", style::wait()),
            UpdateHint::RemoteDesktop => ("Update on server", style::wait()),
            UpdateHint::Blocked(_) => ("Update needed", style::wait()),
            UpdateHint::Updating | UpdateHint::Needed => ("Update available", style::wait()),
        },
        HostStatus::CrashLoop { .. } => ("Needs setup", style::fail()),
        HostStatus::Connecting | HostStatus::Synchronizing => ("Connecting…", style::wait()),
        HostStatus::Unavailable if pending_launches > 0 => {
            ("Offline · pending launch", style::wait())
        }
        HostStatus::Unavailable => ("Offline", style::wait()),
    }
}
