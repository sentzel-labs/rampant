//! What the app's views show, with no UI toolkit: models built from what
//! rampantd publishes, and the state a front end keeps between frames. The
//! desktop app draws them with GPUI; a terminal UI can draw the same ones.

pub mod actions;
pub mod changes;
pub mod chat;
pub mod device_wait;
pub mod display_blob;
pub mod fmt;
pub mod history;
pub mod intent;
pub mod notify;
pub mod opened_files;
pub mod paths;
pub mod resources;
pub mod settings;
pub mod shell;
pub mod sidebar;
pub mod status;
pub mod subagents;
pub mod text_search;
pub mod usage;
pub mod visits;
pub mod workspace;
