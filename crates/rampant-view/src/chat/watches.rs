//! What the chat knows of a watch it shows the card of.

/// How far a watch's spec is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Loaded {
    Not,
    Yes,
    Failed,
}
