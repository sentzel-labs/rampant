//! What the app's views show, with no UI toolkit: models built from what
//! rampantd publishes, and the state a front end keeps between frames. The
//! desktop app draws them with GPUI; a terminal UI can draw the same ones.

pub mod actions;
pub mod display_blob;
pub mod fmt;
pub mod intent;
pub mod opened_files;
pub mod paths;
pub mod shell;
pub mod sidebar;
pub mod subagents;
pub mod visits;
pub mod workspace;
