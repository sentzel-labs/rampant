//! Which calls show as the card where an agent made one of the user's
//! status bar items.
//!
//! An agent that made an item puts it in the bar with `rampant statusbar on
//! NAME`, which checks it, as `rampant statusbar check NAME` does by itself.
//! The last check of an item in a turn that drew it shows as the card.

use std::collections::{HashMap, HashSet};

use rampant_client::TimelineView;
use rampant_model::{ItemBody, ItemId, ToolKind, ToolOutcome, TurnId};
use rampant_protocol::{StatusItemRow, StatusItemState};

/// How removing an item from its card went.
#[derive(Clone, Debug, PartialEq)]
pub enum Removal {
    Asked,
    /// rampantd did it just now; the items may still list it for a moment.
    Done,
    /// Done a while ago: an item of that name is another.
    Over,
    Refused(String),
}

/// What is known of a card's item.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Listed {
    /// Nothing: the app doesn't follow the items, or rampantd hasn't said.
    #[default]
    Unknown,
    On,
    /// The bar doesn't have it.
    Off,
    Failed(String),
    Gone,
}

impl Listed {
    pub fn of(row: Option<&StatusItemRow>) -> Self {
        match row.map(|row| &row.state) {
            None => Self::Gone,
            Some(StatusItemState::Off {}) => Self::Off,
            Some(StatusItemState::Failed { error, .. }) => Self::Failed(error.clone()),
            Some(StatusItemState::Running { .. } | StatusItemState::Waiting { .. }) => Self::On,
        }
    }

    /// What the card says of the item, and whether it offers Remove.
    pub fn words(&self, removal: Option<&Removal>) -> (String, bool) {
        match (self, removal) {
            (Self::Unknown | Self::Gone, Some(Removal::Done | Removal::Over)) => {
                ("Removed. The program is in the Trash.".to_owned(), false)
            }
            (Self::Gone, _) => ("No longer in your status bar".to_owned(), false),
            (_, Some(Removal::Asked | Removal::Done)) => ("Removing…".to_owned(), false),
            (Self::Unknown, _) => ("Added to your status bar".to_owned(), false),
            (_, Some(Removal::Refused(why))) => (format!("Not removed: {why}"), true),
            (Self::On, _) => ("In your status bar".to_owned(), true),
            (Self::Off, _) => ("Not in your status bar".to_owned(), true),
            (Self::Failed(error), _) => (format!("Failed: {error}"), true),
        }
    }

    /// Whether the card tells of something wrong.
    pub fn bad(&self, removal: Option<&Removal>, removes: bool) -> bool {
        matches!(removal, Some(Removal::Refused(_))) && removes || matches!(self, Self::Failed(_))
    }
}

/// The file of the status bar item a finished call checked and found
/// drawn, as its output says, when that is the last the call did and
/// nothing before it printed anything.
pub fn item_checked(body: &ItemBody) -> Option<&str> {
    let ItemBody::ToolCall {
        tool: ToolKind::Bash,
        input,
        result: Some(result),
        ..
    } = body
    else {
        return None;
    };
    let mut said = (result.preview.lines()).map(|line| line.strip_prefix("status bar item "));
    let (file, _) = said.next()??.split_once(": drawn")?;
    // Of several checks, a card would show one alone.
    if file.is_empty() || result.outcome != ToolOutcome::Success || said.flatten().next().is_some()
    {
        return None;
    }
    let command = input.get("command").and_then(|c| c.as_str())?;
    ends_in_check(command).then_some(file)
}

/// Whether the last command of `command`, a line or a script, is a
/// `rampant statusbar on` or `rampant statusbar check`.
fn ends_in_check(command: &str) -> bool {
    let line = command.trim().lines().next_back().unwrap_or_default();
    let last = line.trim().trim_end_matches(';');
    let last = last.rsplit("&&").next().unwrap_or_default();
    let last = last.rsplit(';').next().unwrap_or_default().trim();
    let last = last.strip_suffix("2>&1").unwrap_or(last);
    let mut words = last.split_whitespace();
    let rampant = words.next().map(|program| program.rsplit('/').next());
    rampant == Some(Some("rampant"))
        && words.next() == Some("statusbar")
        && matches!(words.next(), Some("on" | "check"))
        && !last.contains(['&', '|', '<', '>', '`', '$', '('])
}

/// The calls of `view` that show as cards: of each turn's checks of an
/// item, the last.
pub fn cards(view: &TimelineView) -> HashSet<&ItemId> {
    let mut last: HashMap<(Option<TurnId>, &str), &ItemId> = HashMap::new();
    for row in view.rows.values() {
        if let Some(file) = item_checked(&row.item.body) {
            last.insert((row.item.turn, file), &row.item.id);
        }
    }
    last.into_values().collect()
}
