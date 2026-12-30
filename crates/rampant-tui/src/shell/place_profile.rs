//! Asking which profile a place belongs to, as the desktop app's profile
//! switcher does: rampantd rejects a chat or shell asked for in a directory
//! outside every profile's roots (`ProfileRequired`), so the TUI asks which
//! profile it is for, gives the place that profile (`AssignPlaceProfile`)
//! and asks for the chat or shell again, in that profile's window.

use rampant_model::ActionId;
use rampant_protocol::layout::LayoutAction;
use rampant_protocol::{ActResult, Action};
use rampant_view::actions::draft::describe;
use rampant_view::workspace::{AgentIntent, OpensId};

use super::menu::{Entry, Menu};
use super::pick::Pick;
use crate::app::App;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// A layout action rampantd rejected as its place has no profile, to ask
/// for again once it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct Unplaced {
    pub path: String,
    action: LayoutAction,
    intent: AgentIntent,
    /// The new chat or terminal it opens, whose launch sheet waits on it.
    opens: Option<OpensId>,
}

/// The place asked about and the `AssignPlaceProfile` on its way.
#[derive(Debug, Default)]
pub struct Asking {
    unplaced: Option<Unplaced>,
    sent: Option<(ActionId, Unplaced, String)>,
}

impl App {
    /// Asks which profile `path` is for, to ask for `action` again there.
    /// Without profiles to choose from, says why nothing started.
    pub(crate) fn ask_place_profile(
        &mut self,
        path: String,
        action: LayoutAction,
        intent: AgentIntent,
        opens: Option<OpensId>,
        out: &mut Out,
    ) {
        let tilde = rampant_view::paths::tilde(&path);
        if !self.sidebar.model.multi() {
            return out.message(
                Tone::Bad,
                format!("Nothing started: {tilde} has no profile yet"),
            );
        }
        let active = self.sync.workspace().and_then(|w| w.profile.clone());
        let entries = (self.sidebar.model.profiles.iter())
            .map(|p| Entry {
                label: match active.as_deref() == Some(p.id.as_str()) {
                    true => format!("{} (shown)", p.label),
                    false => p.label.clone(),
                },
                disabled: None,
                pick: Pick::AssignPlace(p.id.clone()),
            })
            .collect();
        self.shell.place_profile.unplaced = Some(Unplaced {
            path,
            action,
            intent,
            opens,
        });
        let menu = Menu::new(format!("Which profile is {tilde} for?"), entries);
        out.ui(Ui::Overlay(Box::new(menu)));
    }

    /// Gives the place asked about `profile`.
    pub(crate) fn assign_place(&mut self, profile: String, out: &mut Out) {
        let Some(unplaced) = self.shell.place_profile.unplaced.take() else {
            return;
        };
        let action = Action::AssignPlaceProfile {
            path: unplaced.path.clone(),
            profile: profile.clone(),
        };
        let id = out.act(action);
        self.shell.place_profile.sent = Some((id, unplaced, profile));
    }

    /// Takes rampantd's answer to the `AssignPlaceProfile` on its way,
    /// asking again for what waited on it. Returns whether it was that.
    pub(crate) fn place_assigned(
        &mut self,
        id: ActionId,
        result: &ActResult,
        out: &mut Out,
    ) -> bool {
        let asking = &mut self.shell.place_profile;
        let Some((_, unplaced, profile)) = asking.sent.take_if(|(sent, ..)| *sent == id) else {
            return false;
        };
        if let ActResult::Rejected { reason } = result {
            let tilde = rampant_view::paths::tilde(&unplaced.path);
            out.message(
                Tone::Bad,
                format!(
                    "Couldn't choose a profile for {tilde}: {}",
                    describe(reason)
                ),
            );
            return true;
        }
        let worktree = match &unplaced.action {
            LayoutAction::Place { target, .. } => Some(target.worktree.clone()),
            _ => None,
        };
        match unplaced.opens {
            Some(opens) => self
                .shell
                .ops
                .push_opening(unplaced.action, unplaced.intent, opens),
            None => (self.shell.ops).push_with_intent(unplaced.action, unplaced.intent),
        }
        // In another profile's project now, shown once that profile is.
        let active = self.sync.workspace().and_then(|w| w.profile.clone());
        if let Some(worktree) = worktree.filter(|_| active.as_deref() != Some(profile.as_str())) {
            self.pick(
                Pick::JumpTo(profile, Item::Worktree(worktree)),
                std::time::Instant::now(),
                out,
            );
        }
        true
    }
}
