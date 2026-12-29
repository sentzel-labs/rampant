//! The window's commands and the keys that run them, as tmux has them: a
//! prefix key arms the prefix and the next key runs one command, or starts
//! a sequence of two; direct keys run theirs without it.
//!
//! [`Keymap`] is the config's key tables made into what a key does
//! ([`Keymap::step`] after the prefix, [`Keymap::direct_command`] without
//! it), and [`card`] what the help card and strip say of the keys. A front
//! end turns its key events into [`Pressed`] keys, arms the prefix itself
//! and draws what [`card`] gives it.

pub mod card;
mod cmd;
mod keymap;

pub use cmd::Cmd;
pub use keymap::{Bound, Call, Keymap, Leader, Lost, Pressed, PromptKeys, Step};
