//! Rows chosen together in the sidebar, session lines or worktrees' branch
//! rows but never both: ⇧-click chooses the rows from the last one chosen
//! to the one clicked, ⌥-click (Alt-click off macOS) adds or drops one.
//! Choosing a row of one kind lets go of the other. A right click on a
//! chosen row opens the menu that acts on them all, and the commands that
//! have a version for several act on them too: the app's `Shell::acts_on` is where
//! both learn which rows those are. A plain click, Esc, hiding the sidebar
//! or acting on them lets go.

use rampant_model::SessionId;
use rampant_protocol::WorktreeRef;

/// Said when the rows chosen are out of sight, as in a folded project.
pub const CHOSEN_HIDDEN: &str =
    "The rows chosen are folded away in the sidebar. Click a row to let go of them.";

/// What a command with a version for several rows acts on.
#[derive(Debug, PartialEq, Eq)]
pub enum ActsOn {
    /// What is in view, as nothing is chosen.
    InView,
    /// The sessions chosen, in the sidebar's order.
    Sessions(Vec<SessionId>),
    /// The worktrees chosen, in the sidebar's order.
    Worktrees(Vec<WorktreeRef>),
    /// Nothing: rows are chosen but none shows, and what is in view isn't
    /// what the user chose.
    Hidden,
}

/// The rows chosen, in the order they were, and where a range starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen<T> {
    ids: Vec<T>,
    anchor: Option<T>,
    /// Let go of once what was asked of them is answered.
    going: bool,
}

impl<T> Default for Chosen<T> {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            anchor: None,
            going: false,
        }
    }
}

impl<T: Clone + PartialEq> Chosen<T> {
    /// Lets go of every one. Returns whether any was chosen.
    pub fn clear(&mut self) -> bool {
        self.anchor = None;
        self.going = false;
        !std::mem::take(&mut self.ids).is_empty()
    }

    /// Keeps them only until what was asked of them is answered.
    pub fn let_go_later(&mut self) {
        self.going = true;
    }

    /// Whether they are let go of once what was asked of them is answered.
    pub fn going(&self) -> bool {
        self.going
    }

    pub fn ids(&self) -> &[T] {
        &self.ids
    }

    /// Adds `id` or drops it. Starting a choice, the row shown (`shown`)
    /// is chosen first, as it is already highlighted.
    pub fn toggle(&mut self, id: T, shown: Option<T>) {
        self.going = false;
        if self.ids.is_empty()
            && let Some(shown) = shown
        {
            self.ids.push(shown);
        }
        match self.ids.iter().position(|c| *c == id) {
            Some(at) => {
                self.ids.remove(at);
            }
            None => self.ids.push(id.clone()),
        }
        self.anchor = Some(id);
    }

    /// Chooses the rows of `order` from the range's start to `id`, in
    /// place of what was chosen: the start is the last row toggled, else
    /// the row shown. Without a start in `order`, adds `id` alone.
    pub fn extend(&mut self, id: T, shown: Option<T>, order: &[T]) {
        self.going = false;
        let anchor = (self.anchor.clone())
            .or_else(|| shown.clone())
            .unwrap_or_else(|| id.clone());
        let at = |s: &T| order.iter().position(|o| o == s);
        match (at(&anchor), at(&id)) {
            (Some(a), Some(b)) => {
                self.ids = order[a.min(b)..=a.max(b)].to_vec();
                self.anchor = Some(anchor);
            }
            _ => self.toggle(id, shown),
        }
    }

    /// Keeps those still listed in `order`, in its order.
    pub fn listed(&self, order: &[T]) -> Vec<T> {
        (order.iter())
            .filter(|id| self.ids.contains(id))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Chosen;
    use rampant_model::SessionId;

    fn sid(n: u16) -> SessionId {
        format!("01JEB6Q8Z3M4N5P6Q7R8S9T{n:03}").parse().unwrap()
    }

    #[test]
    fn a_toggle_starts_from_the_session_shown_and_drops_a_second_time() {
        let mut c = Chosen::default();
        c.toggle(sid(2), Some(sid(1)));
        assert_eq!(c.ids(), [sid(1), sid(2)]);
        c.toggle(sid(3), Some(sid(1)));
        c.toggle(sid(1), Some(sid(1)));
        assert_eq!(c.ids(), [sid(2), sid(3)]);
    }

    #[test]
    fn a_range_runs_from_the_last_toggled_or_the_session_shown() {
        let order: Vec<_> = (1..=6).map(sid).collect();
        let mut c = Chosen::default();
        c.extend(sid(4), Some(sid(2)), &order);
        assert_eq!(c.ids(), [sid(2), sid(3), sid(4)]);
        // Extending again keeps the start and replaces the range.
        c.extend(sid(1), Some(sid(2)), &order);
        assert_eq!(c.ids(), [sid(1), sid(2)]);
        c.toggle(sid(5), None);
        c.extend(sid(6), None, &order);
        assert_eq!(c.ids(), [sid(5), sid(6)]);
        assert_eq!(c.listed(&[sid(6), sid(1), sid(5)]), [sid(6), sid(5)]);
        assert!(c.clear());
        assert!(!c.clear());
    }
}
