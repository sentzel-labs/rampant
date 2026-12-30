//! Where the reader was in a chat, kept as the chat goes for its
//! session's next chat while the TUI runs: the transcript's place and
//! cursor, the rows opened, the part with the keys and where the
//! transcript ended, which the next chat marks "New" from. A chat that
//! comes back shows what it showed, as the desktop's window keeps each
//! chat's position.

use std::cell::RefCell;
use std::collections::HashMap;

use rampant_model::SessionId;
use rampant_view::chat::model::{ChatModel, RowKey};

use super::Part;
use super::timeline::Scroll;

pub struct Reading {
    pub model: ChatModel,
    pub scroll: Scroll,
    pub cursor: Option<RowKey>,
    pub part: Part,
    /// Where the transcript ended as the reader left, to mark "New" from.
    pub departure: Option<rampant_view::chat::away::Departure>,
}

thread_local! {
    static KEPT: RefCell<HashMap<SessionId, Reading>> = RefCell::default();
}

/// Where the reader was in `session`'s last chat, if one was open.
pub fn take(session: SessionId) -> Option<Reading> {
    KEPT.with(|k| k.borrow_mut().remove(&session))
}

pub fn leave(session: SessionId, reading: Reading) {
    KEPT.with(|k| k.borrow_mut().insert(session, reading));
}
