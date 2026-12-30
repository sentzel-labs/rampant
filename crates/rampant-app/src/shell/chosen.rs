//! Rows chosen together in the sidebar, session lines or worktrees' branch
//! rows but never both: ⇧-click chooses the rows from the last one chosen
//! to the one clicked, ⌥-click (Alt-click off macOS) adds or drops one.
//! Choosing a row of one kind lets go of the other. A right click on a
//! chosen row opens the menu that acts on them all, and the commands that
//! have a version for several act on them too: [`Shell::acts_on`] is where
//! both learn which rows those are. A plain click, Esc, hiding the sidebar
//! or acting on them lets go.

use rampant_model::SessionId;

pub(super) use rampant_view::shell::chosen::{ActsOn, CHOSEN_HIDDEN, Chosen};

use super::*;
use crate::sidebar::{ChooseBy, focus::Stop, model::AgentRow};

impl Shell {
    /// Lets go of the sessions chosen once nothing asked of them is on its
    /// way.
    pub(super) fn let_go_answered(&mut self) {
        let actions = &self.actions_shown.sidebar;
        if self.chosen.going() && !self.chosen.ids().iter().any(|id| actions.is_pending(*id)) {
            self.chosen.clear();
        }
    }

    /// The sessions whose lines the sidebar shows, top to bottom.
    fn listed_sessions(&self, cx: &App) -> Vec<SessionId> {
        let focus = self.focus_model(cx);
        (focus.stops())
            .filter_map(|stop| match stop {
                Stop::Line(line) => match line.selection() {
                    Selection::Agent(id) => Some(id),
                    _ => None,
                },
                Stop::Snoozed(row) => Some(row.id),
            })
            .collect()
    }

    /// The worktrees whose branch rows the sidebar shows, top to bottom.
    pub(super) fn listed_worktrees(&self, cx: &App) -> Vec<WorktreeRef> {
        self.focus_model(cx).shown_worktrees().cloned().collect()
    }

    /// The sessions chosen that the sidebar still lists, in its order.
    pub(super) fn chosen_listed(&self, cx: &App) -> Vec<SessionId> {
        if self.chosen.ids().is_empty() {
            return Vec::new();
        }
        self.chosen.listed(&self.listed_sessions(cx))
    }

    /// The worktrees chosen that the sidebar still lists, in its order.
    pub(super) fn chosen_worktrees_listed(&self, cx: &App) -> Vec<WorktreeRef> {
        if self.chosen_worktrees.ids().is_empty() {
            return Vec::new();
        }
        self.chosen_worktrees.listed(&self.listed_worktrees(cx))
    }

    /// The rows a command with a version for several acts on now. Rows
    /// gone since they were chosen don't count.
    pub(super) fn acts_on(&self, cx: &App) -> ActsOn {
        let live = |id: &SessionId| self.model.agent(*id).is_some_and(|r| !r.archived());
        let mut sessions = self.chosen_listed(cx);
        sessions.retain(live);
        if !sessions.is_empty() {
            return ActsOn::Sessions(sessions);
        }
        let there = |w: &WorktreeRef| self.model.worktree(w).is_some();
        let mut worktrees = self.chosen_worktrees_listed(cx);
        worktrees.retain(there);
        if !worktrees.is_empty() {
            return ActsOn::Worktrees(worktrees);
        }
        match self.chosen.ids().iter().any(live) || self.chosen_worktrees.ids().iter().any(there) {
            true => ActsOn::Hidden,
            false => ActsOn::InView,
        }
    }

    /// The sessions archive, snooze and mark read act on: those chosen,
    /// else the one shown. Or why there is none.
    pub(super) fn acted_agents(&self, cx: &App) -> Result<Vec<&AgentRow>, &'static str> {
        match self.acts_on(cx) {
            ActsOn::InView => self.shown_agent().map(|row| vec![row]),
            ActsOn::Sessions(ids) => Ok(self.live_agents(&ids)),
            ActsOn::Worktrees(_) => Err("The rows chosen are worktrees, not sessions."),
            ActsOn::Hidden => Err(CHOSEN_HIDDEN),
        }
    }

    /// The rows of those of `ids` not archived.
    pub(super) fn live_agents(&self, ids: &[SessionId]) -> Vec<&AgentRow> {
        (ids.iter())
            .filter_map(|id| self.model.agent(*id).filter(|r| !r.archived()))
            .collect()
    }

    fn worktree_kind(&self, worktree: &WorktreeRef) -> Option<menu::WorktreeKind> {
        let (_, group) = self.model.worktree(worktree)?;
        Some(match () {
            _ if group.folder => menu::WorktreeKind::Folder,
            _ if group.main => menu::WorktreeKind::Main,
            _ => menu::WorktreeKind::Linked,
        })
    }

    /// Those of `worktrees` still listed, each with what it is.
    pub(super) fn with_kinds<'a>(
        &self,
        worktrees: &'a [WorktreeRef],
    ) -> Vec<(&'a WorktreeRef, menu::WorktreeKind)> {
        (worktrees.iter())
            .filter_map(|w| Some((w, self.worktree_kind(w)?)))
            .collect()
    }

    /// Removing the worktrees `rows` are in, each once.
    pub(super) fn removal_of_sessions(&self, rows: &[&AgentRow]) -> menu::Removal {
        let mut worktrees = Vec::new();
        let mut outside = 0;
        for row in rows {
            let at = (row.worktree.as_ref()).and_then(|w| Some((w, self.worktree_kind(w)?)));
            match at {
                Some(at) if !worktrees.contains(&at) => worktrees.push(at),
                Some(_) => {}
                None => outside += 1,
            }
        }
        menu::Removal::of(&worktrees, outside)
    }

    /// Removing the worktrees of the rows chosen; `None` without any that
    /// show.
    pub(super) fn chosen_removal(&self, cx: &App) -> Option<menu::Removal> {
        match self.acts_on(cx) {
            ActsOn::Sessions(ids) => Some(self.removal_of_sessions(&self.live_agents(&ids))),
            ActsOn::Worktrees(worktrees) => {
                Some(menu::Removal::of(&self.with_kinds(&worktrees), 0))
            }
            ActsOn::InView | ActsOn::Hidden => None,
        }
    }

    /// What the palette calls the commands that act on the rows chosen, by
    /// their names.
    pub(super) fn chosen_titles(&self, cx: &App) -> Vec<(&'static str, String)> {
        let mut titles = Vec::new();
        if let Some(removal) = self.chosen_removal(cx) {
            titles.push(("remove-worktree", removal.label()));
        }
        if let Ok(rows) = self.acted_agents(cx)
            && rows.len() > 1
        {
            let ctx = |id| self.menu_ctx(id, cx);
            let snooze = format!("Snooze {} sessions…", rows.len());
            titles.push(("archive-session", menu::Archival::of(&rows, ctx).label()));
            titles.push(("snooze-session", snooze));
            let title = match menu::unread_of(&rows, ctx).len() {
                0 => "Mark as read".to_owned(),
                unread => menu::read_label(unread),
            };
            titles.push(("toggle-read", title));
        }
        titles
    }

    /// Asks to remove `worktrees`: one in its own sheet, several in the
    /// sheet that lists them.
    pub(super) fn ask_to_remove(
        &mut self,
        mut worktrees: Vec<WorktreeRef>,
        cx: &mut Context<Self>,
    ) {
        self.pending_sheet = match worktrees.len() {
            0 => return,
            1 => Some(PendingSheet::Remove {
                worktree: worktrees.remove(0),
                merge: false,
            }),
            _ => Some(PendingSheet::Cleanup(crate::cleanup::Scope::Picked(
                worktrees,
            ))),
        };
        cx.notify();
    }

    /// A ⇧- or ⌥-click on session `id`'s line.
    pub(super) fn choose(&mut self, id: SessionId, by: ChooseBy, cx: &mut Context<Self>) {
        self.chosen_worktrees.clear();
        let shown = match self.selected() {
            Some(Selection::Agent(s)) => Some(s),
            _ => None,
        };
        match by {
            ChooseBy::Toggle => self.chosen.toggle(id, shown),
            ChooseBy::Range => {
                let order = self.listed_sessions(cx);
                self.chosen.extend(id, shown, &order);
            }
        }
        cx.notify();
    }

    /// A ⇧- or ⌥-click on `worktree`'s branch row. A range starts at the
    /// worktree in view; a toggle adds the row alone, as the worktree in
    /// view isn't highlighted as a chosen row is.
    pub(super) fn choose_worktree(
        &mut self,
        worktree: WorktreeRef,
        by: ChooseBy,
        cx: &mut Context<Self>,
    ) {
        self.chosen.clear();
        match by {
            ChooseBy::Toggle => self.chosen_worktrees.toggle(worktree, None),
            ChooseBy::Range => {
                let shown = self.shown_worktree().cloned();
                let order = self.listed_worktrees(cx);
                self.chosen_worktrees.extend(worktree, shown, &order);
            }
        }
        cx.notify();
    }

    /// Lets go of the rows chosen. Returns whether any was.
    pub(super) fn unchoose(&mut self, cx: &mut Context<Self>) -> bool {
        let any = self.chosen.clear() | self.chosen_worktrees.clear();
        if any {
            cx.notify();
        }
        any
    }
}
