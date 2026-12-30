//! Agents on other machines, without GPUI.
//!
//! - [`ServerId`]: a registered server's stable local identifier.
//! - [`files`]: a server's files as a frontend shows them, and the copies
//!   of them kept here.
//! - [`hosts`]: [`hosts::HostId`], each registered server's persisted
//!   [`hosts::ServerRecord`] in `servers.json`, and a host's status.
//! - [`launch`]: where an agent launched on a server runs, and how far its
//!   launch is.
//! - [`paths`]: paths on a server, resolved there.
//! - [`servers`]: setting a server up over SSH, as a pure state machine over
//!   an injectable [`servers::ServerRunner`], and the runner that uses SSH.
//! - [`transfer`]: the blocking parts of moving a worktree to and from a
//!   server: its Git bundles, and what to size and offer for one.
//! - [`reconnect`]: paging through what a server did while it was away.
//! - [`ports`]: what forwards a server's ports here and takes files to it.

mod server_id;

pub mod files;
pub mod hosts;
pub mod launch;
pub mod paths;
pub mod ports;
pub mod reconnect;
pub mod servers;
pub mod transfer;

pub use server_id::ServerId;
