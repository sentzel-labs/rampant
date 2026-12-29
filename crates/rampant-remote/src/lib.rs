//! Agents on other machines, without GPUI.
//!
//! - [`ServerId`]: a registered server's stable local identifier.
//! - [`servers`]: setting a server up over SSH, as a pure state machine over
//!   an injectable [`servers::ServerRunner`], and the runner that uses SSH.
//! - [`transfer`]: the blocking parts of moving a worktree to and from a
//!   server: its Git bundles, and what to size and offer for one.
//! - [`reconnect`]: paging through what a server did while it was away.
//! - [`ports`]: what forwards a server's ports here and takes files to it.

mod server_id;

pub mod ports;
pub mod reconnect;
pub mod servers;
pub mod transfer;

pub use server_id::ServerId;
