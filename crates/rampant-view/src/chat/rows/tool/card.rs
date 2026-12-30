//! What an open tool card is made of, as paragraphs of its row's selection:
//! the one enumeration drawing the card and searching it both go by, so the
//! keys they number its text with can't drift apart.

use rampant_model::ToolKind;

use super::details::OutputText;
use super::input::{ToolQuestion, question_lines};
use crate::chat::rows::well::Well;

/// The text of a card's header, each part `None` where the card leaves it
/// out. Its name is paragraph 0 of the row's first body and its argument
/// paragraph 1.
pub struct CardHeader {
    pub title: Option<String>,
    pub arg: Option<String>,
}

/// What a card shows below its header: its input, whose paragraphs are
/// numbered from 2, then its output from `output_at`.
pub struct CardBody {
    pub input: Option<InputWell>,
    pub output_at: usize,
    /// `None` where the card draws no output, as where a diff is the result.
    pub output: Option<OutputText>,
}

/// The input well of a card, by what it holds.
pub enum InputWell {
    /// A patch's changes, as text.
    Patch(String),
    /// An edit drawn as a diff, which numbers its own `rows` paragraphs.
    Diff {
        rows: usize,
    },
    /// A command, as it is shown.
    Command(String),
    Questions(Vec<ToolQuestion>),
    Fields(Vec<(String, String)>),
    Json(String),
}

impl InputWell {
    /// How many paragraph keys the well takes up.
    pub fn keys(&self) -> usize {
        match self {
            Self::Patch(_) | Self::Command(_) | Self::Json(_) => 1,
            Self::Diff { rows } => *rows,
            Self::Questions(questions) => 2 * questions.len(),
            Self::Fields(fields) => 2 * fields.len(),
        }
    }
}

/// Whether a card's header shows its name and its argument. A run's own row
/// already names an MCP tool, and a command it opens.
pub fn header_shows(tool: ToolKind, under_run: bool, open: bool, patch: bool) -> (bool, bool) {
    let name = patch || !(under_run && tool == ToolKind::Mcp);
    // A patch's name is its summary, and its changes are below.
    let arg = !patch && !(under_run && open && tool == ToolKind::Bash);
    (name, arg)
}

/// The card's selectable text: each paragraph's key, the well it is in and
/// its text. Paragraphs without text keep their keys and are left out.
pub fn card_paragraphs(
    header: CardHeader,
    body: CardBody,
) -> impl Iterator<Item = (usize, Option<Well>, String)> {
    let input = |at: usize, text: String| (at, Some(Well::Input), text);
    let mut paras = Vec::new();
    paras.extend(header.title.map(|title| (0, None, title)));
    paras.extend(header.arg.map(|arg| (1, None, arg)));
    match body.input {
        Some(InputWell::Patch(text) | InputWell::Command(text) | InputWell::Json(text)) => {
            paras.push(input(2, text));
        }
        Some(InputWell::Diff { .. }) | None => {}
        Some(InputWell::Questions(questions)) => {
            for (i, (text, options)) in question_lines(&questions).enumerate() {
                paras.push(input(2 + 2 * i, text));
                paras.push(input(2 + 2 * i + 1, options));
            }
        }
        Some(InputWell::Fields(fields)) => {
            for (i, (key, value)) in fields.into_iter().enumerate() {
                paras.push(input(2 + 2 * i, key));
                paras.push(input(2 + 2 * i + 1, value));
            }
        }
    }
    paras.extend(
        body.output
            .map(|output| (body.output_at, Some(Well::Output), output.text)),
    );
    paras.into_iter().filter(|(_, _, text)| !text.is_empty())
}
