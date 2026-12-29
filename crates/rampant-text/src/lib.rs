//! The model of a plain-text editor: its text, selection and undo history,
//! caret movement and deletion, and chip ranges. No UI: a view lays out
//! and draws it, and supplies the wrapped rows vertical movement needs.

pub mod buffer;
pub mod chips;
pub mod movement;
