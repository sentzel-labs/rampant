//! A terminal view's model of a PTY shim's screen, without GPUI: what any
//! front end that shows a terminal needs, whatever paints it.
//!
//! [`viewport`] says which rows are shown, the live screen or a place in
//! scrollback, and names each by a [`viewport::LineId`]. [`selection`]
//! selects text across those rows and copies it; [`links`] finds OSC 8
//! hyperlinks, URLs and file references in them.

pub mod links;
pub mod selection;
pub mod viewport;
