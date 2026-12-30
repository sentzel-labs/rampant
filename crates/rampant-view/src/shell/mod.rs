//! The window's state between frames that isn't drawn by itself: rows
//! chosen together, terminal marks, link policy, closing a project, where a
//! split goes, and what a rebase says.

pub mod chosen;
pub mod link_policy;
pub mod marks;
pub mod menu_commands;
pub mod open_close;
pub mod rebase;
