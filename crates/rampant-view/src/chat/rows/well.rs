//! The parts of a row that scroll on their own.

/// A tool card's wells, each scrolled on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Well {
    Input,
    Output,
    /// A sent prompt's pasted text, by its index among the attachments.
    Pasted(usize),
    /// A file of a files row, by its path's hash.
    File(u64),
    /// The instructions a skill gave.
    Instructions,
    /// The system prompt of a subagent type the agent defined.
    SystemPrompt,
    /// A note's details.
    Detail,
    /// The thoughts of a row.
    Thought,
    /// The layout sent with a browser note's crop, by the image's number.
    Layout(usize),
    /// The callouts drawn on a marked-up image, by the image's number.
    Callouts(usize),
}
