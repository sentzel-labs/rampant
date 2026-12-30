//! Optional file copies, repository seeding/pairing, reverse return, and
//! `Since departure` provenance tracking (Plan E.3).
//!
//! The state machines, the failure text and the provenance store are in
//! [`rampant_remote::transfer`]; here are the GPUI parts:
//! - [`origin`]: the provenance store installed as a GPUI global.
//! - [`runner`]: thin GPUI orchestrator executing `SyncHub` RPCs via
//!   `fetch_then`/`act_then`, running the blocking SSH bundle transfers of
//!   [`rampant_remote::transfer`] off the command stream on background
//!   threads, and handing off snapshot launches to
//!   [`crate::remote_launch::RemoteLaunchCoordinator`].
//! - [`sheet`]: GPUI modal sheets rendering the state machines with shared
//!   [`crate::sheet`] widgets, `style::ty` roles, and theme color tokens.

pub(crate) use rampant_remote::transfer::{failure, machine};
pub(crate) mod origin;
pub(crate) mod runner;
pub(crate) mod sheet;

pub(crate) use machine::{
    BringBackContext, LocalGitProject, SeedContext, UseCurrentFilesContext, local_git_projects,
};
pub(crate) use origin::{TransferOrigin, TransferOriginStore};
pub(crate) use runner::attached;
pub(crate) use sheet::{TransferSheet, TransferSheetEvent};

#[cfg(test)]
mod tests;
