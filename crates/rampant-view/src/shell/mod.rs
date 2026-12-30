//! The window's state between frames that isn't drawn by itself: rows
//! chosen together, terminal marks, link policy, closing a project, where a
//! split goes, what a rebase says, and what a worktree without tabs says
//! of its branch.

pub mod chosen;
pub mod link_policy;
pub mod marks;
pub mod menu_commands;
pub mod open_close;
pub mod rebase;
pub mod worktree_log;
