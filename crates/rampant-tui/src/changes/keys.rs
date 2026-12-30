//! The panel's keys: those of the GUI's panel where it has them, and the
//! TUI's own for what the GUI does with the pointer. [`LISTED`] is the
//! sheet `?` shows.

use rampant_keymap::Pressed;
use rampant_protocol::ChangeScope;
use rampant_view::changes::items::Item;
use rampant_view::changes::timeline::Row as TimelineRow;
use rampant_view::changes::tree::TreeRow;

use super::acting::Do;
use super::{Area, Bar, ChangesView};
use crate::app::Effect;
use crate::keys::is;
use crate::pickers::input::Edit;
use crate::views::{Ctx, Out};

/// The keys as the sheet lists them.
pub const LISTED: &[(&str, &str)] = &[
    ("↑ ↓  j k", "Move in the commits, the files or the diff"),
    ("⇧↑ ⇧↓", "Take in more commits; in the diff, mark lines"),
    ("[ ]", "Older, newer commit from anywhere"),
    ("Tab ⇧Tab", "Commits, files, diff"),
    ("n p", "Next, previous file"),
    ("{ }", "Previous, next hunk"),
    ("b l u", "Everything, last turn, uncommitted"),
    ("e", "Since the files left another machine"),
    ("t", "Group the commits by turn"),
    ("h f", "Show or hide the commits, the files"),
    ("y", "Copy the commit's hash"),
    ("c", "Ask the agent to commit"),
    (
        "Enter",
        "Comment on the line, edit a comment, discard a part",
    ),
    ("v", "Mark lines to comment on"),
    ("d", "Delete the comment"),
    ("s", "Choose who gets the comments: a chat, a new one"),
    ("C", "List the comments, to go to, remove or send them"),
    ("S  ⌃Enter", "Send the comments"),
    ("o", "Open the whole file"),
    ("r", "In the whole file: Markdown rendered, or its source"),
    ("D", "Discard the file's changes"),
    ("U", "Undo the last discard or rebase"),
    ("P", "Push"),
    ("m", "What can be done"),
    ("w T", "Hide whitespace changes, test files"),
    ("a", "Every file in one scroll, or one at a time"),
    ("|", "Side by side, where there is room"),
    ("z", "Wrap long lines"),
    ("Enter  E", "On unchanged lines: show some, all"),
    ("/  ⌃G", "Find, go to a line"),
    ("← →", "Scroll the lines sideways"),
    ("r", "Read the changes again"),
    ("Esc", "Back to everything, then close"),
];

pub(super) fn key(view: &mut ChangesView, ctx: &Ctx, pressed: &Pressed, out: &mut Out) -> bool {
    if view.bar.is_some() {
        return bar_key(view, ctx, pressed, out);
    }
    if view.draft.is_some() {
        draft_key(view, ctx, pressed, out);
        return true;
    }
    if view.find.is_some() && find_key(view, ctx, pressed) {
        return true;
    }
    if let Some(at) = view.menu {
        menu_key(view, ctx, at, pressed, out);
        return true;
    }
    if let Some(at) = view.tray {
        view.tray_key(ctx, at, pressed, out);
        return true;
    }
    if view.keys_open {
        view.keys_open = false;
        return true;
    }
    if let Some(viewing) = &view.viewing
        && viewing.picture
        && is(pressed, "enter")
    {
        let path = viewing.full.to_string_lossy().into_owned();
        out.effect(Effect::OpenUrl(path));
        return true;
    }
    if view.viewing.is_some() {
        return whole_key(view, pressed);
    }
    panel_key(view, ctx, pressed, out)
}

fn bar_key(view: &mut ChangesView, ctx: &Ctx, pressed: &Pressed, out: &mut Out) -> bool {
    match view.bar.take() {
        Some(Bar::Confirm(question, what)) => {
            if is(pressed, "y") || is(pressed, "enter") {
                view.confirmed(ctx, what, out);
            } else if !(is(pressed, "n") || is(pressed, "escape")) {
                view.bar = Some(Bar::Confirm(question, what));
            }
        }
        Some(Bar::Naming(mut input)) => {
            if is(pressed, "enter") {
                let name = input.text().to_owned();
                view.create_branch(ctx, name, out);
            } else if !is(pressed, "escape") {
                input.key(pressed);
                view.bar = Some(Bar::Naming(input));
            }
        }
        None => {}
    }
    true
}

fn draft_key(view: &mut ChangesView, ctx: &Ctx, pressed: &Pressed, out: &mut Out) {
    if is(pressed, "ctrl-enter") || is(pressed, "alt-enter") || is(pressed, "cmd-enter") {
        view.send_comment(ctx, out);
    } else if is(pressed, "enter") {
        view.add_comment();
    } else if is(pressed, "escape") {
        view.close_draft();
    } else if let Some(draft) = &mut view.draft {
        draft.input.key(pressed);
    }
}

/// The find bar's keys; false for one it leaves to the panel.
fn find_key(view: &mut ChangesView, ctx: &Ctx, pressed: &Pressed) -> bool {
    let line = view.find.as_ref().is_some_and(|f| f.line);
    if is(pressed, "escape") {
        view.find = None;
    } else if is(pressed, "enter") && line {
        view.go_to_line();
        view.find = None;
    } else if is(pressed, "enter") || is(pressed, "down") || is(pressed, "ctrl-n") {
        view.find_step(ctx, true);
    } else if is(pressed, "shift-enter") || is(pressed, "up") || is(pressed, "ctrl-p") {
        view.find_step(ctx, false);
    } else if let Some(find) = &mut view.find {
        match find.input.key(pressed) {
            Edit::Changed => view.find_typed(ctx),
            Edit::Moved => {}
            Edit::Ignored => return false,
        }
    }
    true
}

fn menu_key(view: &mut ChangesView, ctx: &Ctx, at: usize, pressed: &Pressed, out: &mut Out) {
    let offers = view.offers(ctx);
    let last = offers.len().saturating_sub(1);
    if is(pressed, "down") || is(pressed, "j") || is(pressed, "ctrl-n") {
        view.menu = Some((at + 1).min(last));
    } else if is(pressed, "up") || is(pressed, "k") || is(pressed, "ctrl-p") {
        view.menu = Some(at.saturating_sub(1));
    } else if is(pressed, "escape") || is(pressed, "m") {
        view.menu = None;
    } else if is(pressed, "enter") {
        view.menu = None;
        if let Some(offer) = offers.into_iter().nth(at) {
            match offer.blocked {
                Some(why) => out.message(crate::status::Tone::Plain, format!("Not now: {why}")),
                None => view.run(ctx, offer.what, out),
            }
        }
    }
}

fn whole_key(view: &mut ChangesView, pressed: &Pressed) -> bool {
    let page = view.height.get().max(2) as isize - 1;
    let Some(viewing) = &mut view.viewing else {
        return false;
    };
    if is(pressed, "r") && viewing.switch() {
        let path = viewing.path.clone();
        match viewing.rendering().is_some() {
            true => view.sources.remove(&path),
            false => view.sources.insert(path),
        };
        return true;
    }
    if let Some(rendered) = viewing.rendering() {
        let by = match () {
            _ if is(pressed, "down") || is(pressed, "j") => 1,
            _ if is(pressed, "up") || is(pressed, "k") => -1,
            _ if is(pressed, "pagedown") || is(pressed, "space") || is(pressed, "ctrl-d") => page,
            _ if is(pressed, "pageup") || is(pressed, "shift-space") || is(pressed, "ctrl-u") => {
                -page
            }
            _ if is(pressed, "home") || is(pressed, "g") => isize::MIN / 2,
            _ if is(pressed, "end") || is(pressed, "shift-g") => isize::MAX / 2,
            _ => 0,
        };
        if by != 0 {
            rendered.step(by);
            return true;
        }
        // Find and going to a line are of the source.
        if is(pressed, "/") || is(pressed, "ctrl-g") {
            viewing.switch();
            view.sources.insert(viewing.path.clone());
        }
    }
    let Some(viewing) = &mut view.viewing else {
        return false;
    };
    if is(pressed, "down") || is(pressed, "j") {
        viewing.step(1);
    } else if is(pressed, "up") || is(pressed, "k") {
        viewing.step(-1);
    } else if is(pressed, "pagedown") || is(pressed, "space") || is(pressed, "ctrl-d") {
        viewing.step(page);
    } else if is(pressed, "pageup") || is(pressed, "shift-space") || is(pressed, "ctrl-u") {
        viewing.step(-page);
    } else if is(pressed, "home") || is(pressed, "g") {
        viewing.at = 0;
    } else if is(pressed, "end") || is(pressed, "shift-g") {
        viewing.step(isize::MAX / 2);
    } else if is(pressed, "o") || is(pressed, "escape") {
        view.close_whole();
    } else if is(pressed, "/") {
        view.open_find(false);
    } else if is(pressed, "ctrl-g") {
        view.open_find(true);
    } else if is(pressed, "?") {
        view.keys_open = true;
    } else {
        return false;
    }
    true
}

fn panel_key(view: &mut ChangesView, ctx: &Ctx, pressed: &Pressed, out: &mut Out) -> bool {
    let page = view.height.get().max(2) - 1;
    if is(pressed, "down") || is(pressed, "j") {
        view.move_keys(true, false, out);
    } else if is(pressed, "up") || is(pressed, "k") {
        view.move_keys(false, false, out);
    } else if is(pressed, "shift-down") || is(pressed, "shift-j") {
        view.move_keys(true, true, out);
    } else if is(pressed, "shift-up") || is(pressed, "shift-k") {
        view.move_keys(false, true, out);
    } else if is(pressed, "[") {
        view.step_commit(true, false, out);
    } else if is(pressed, "]") {
        view.step_commit(false, false, out);
    } else if is(pressed, "n") {
        view.step_file(true, out);
    } else if is(pressed, "p") {
        view.step_file(false, out);
    } else if is(pressed, "}") {
        view.step_hunk(true);
    } else if is(pressed, "{") {
        view.step_hunk(false);
    } else if is(pressed, "b") {
        view.choose(TimelineRow::All, out);
    } else if is(pressed, "l") {
        view.choose(TimelineRow::Last, out);
    } else if is(pressed, "u") {
        view.choose(TimelineRow::Work, out);
    } else if is(pressed, "e") {
        view.toggle_departure(ctx, out);
    } else if is(pressed, "t") {
        if view.shown_history().is_some_and(|s| s.has_turns()) {
            view.by_turn = !view.by_turn;
        }
    } else if is(pressed, "h") {
        view.timeline_open = !view.timeline_open;
        view.settle_area();
    } else if is(pressed, "f") {
        view.tree_open = !view.tree_open;
        view.settle_area();
    } else if is(pressed, "y") {
        match view.about_commit() {
            Some(oid) => {
                out.effect(Effect::Copy(oid));
                out.message(crate::status::Tone::Good, "Copied the commit's hash");
            }
            None => out.message(crate::status::Tone::Plain, "No commit is shown"),
        }
    } else if is(pressed, "c") {
        view.ask_to_commit(ctx, out);
    } else if is(pressed, "o") {
        view.open_whole();
    } else if is(pressed, "s") {
        view.choose_recipient(ctx, out);
    } else if is(pressed, "shift-c") {
        view.toggle_tray(out);
    } else if is(pressed, "shift-s") || is(pressed, "ctrl-enter") || is(pressed, "cmd-enter") {
        view.send_all(ctx, out);
    } else if is(pressed, "tab") {
        view.step_area(true);
    } else if is(pressed, "shift-tab") {
        view.step_area(false);
    } else if is(pressed, "enter") {
        view.enter(ctx, out);
    } else if is(pressed, "space") || is(pressed, "pagedown") || is(pressed, "ctrl-d") {
        view.move_by(page as isize, out);
    } else if is(pressed, "shift-space") || is(pressed, "pageup") || is(pressed, "ctrl-u") {
        view.move_by(-(page as isize), out);
    } else if is(pressed, "home") || is(pressed, "g") {
        view.move_by(-(isize::MAX / 2), out);
    } else if is(pressed, "end") || is(pressed, "shift-g") {
        view.move_by(isize::MAX / 2, out);
    } else if is(pressed, "?") {
        view.keys_open = true;
    } else if is(pressed, "v") {
        view.toggle_mark();
    } else if is(pressed, "d") || is(pressed, "delete") || is(pressed, "x") {
        if let Some(Item::Card(_, id)) = view.items().get(view.diff_at).copied() {
            view.delete_comment(id);
        }
    } else if is(pressed, "shift-d") {
        if let Some(index) = view.selected {
            view.run(ctx, Do::DiscardFile(index), out);
        }
    } else if is(pressed, "shift-u") {
        match view.undoable() {
            Some(undo) => view.run(ctx, Do::Undo(undo), out),
            None => out.message(crate::status::Tone::Plain, "Nothing to undo"),
        }
    } else if is(pressed, "shift-p") {
        view.run(ctx, Do::Push, out);
    } else if is(pressed, "m") {
        view.menu = Some(0);
    } else if is(pressed, "w") {
        view.run(ctx, Do::Whitespace, out);
    } else if is(pressed, "shift-t") {
        view.run(ctx, Do::Tests, out);
    } else if is(pressed, "r") {
        view.refresh(out);
    } else if is(pressed, "shift-e") {
        match view.items().get(view.diff_at).copied() {
            Some(item) if view.hidden_in(item).is_some() => view.expand(item, true, out),
            _ => out.message(
                crate::status::Tone::Plain,
                "Put the keys on a row of unchanged lines",
            ),
        }
    } else if is(pressed, "a") {
        view.toggle_all_files(out);
    } else if is(pressed, "|") {
        view.toggle_split();
    } else if is(pressed, "z") {
        view.toggle_wrap();
    } else if is(pressed, "/") {
        view.open_find(false);
    } else if is(pressed, "ctrl-g") {
        view.open_find(true);
    } else if is(pressed, "left") {
        view.scroll_x = view.scroll_x.saturating_sub(8);
    } else if is(pressed, "right") {
        view.scroll_x += 8;
    } else if is(pressed, "escape") {
        view.step_back(out);
    } else {
        return false;
    }
    true
}

impl ChangesView {
    /// The areas the keys can be in now.
    pub(super) fn areas(&self) -> Vec<Area> {
        let mut areas = Vec::new();
        if self.timeline_open && self.history.is_some() {
            areas.push(Area::List);
        }
        if self.tree_open && !self.files().is_empty() {
            areas.push(Area::Files);
        }
        areas.push(Area::Diff);
        areas
    }

    /// The area the keys are in: the one chosen while it shows, else the
    /// diff.
    pub(super) fn area(&self) -> Area {
        match self.areas().contains(&self.area) {
            true => self.area,
            false => Area::Diff,
        }
    }

    fn settle_area(&mut self) {
        self.area = self.area();
    }

    fn step_area(&mut self, next: bool) {
        let (areas, area) = (self.areas(), self.area());
        let at = areas.iter().position(|a| *a == area).unwrap_or(0);
        let step = if next { 1 } else { areas.len() - 1 };
        self.area = areas[(at + step) % areas.len()];
    }

    fn move_keys(&mut self, down: bool, extend: bool, out: &mut Out) {
        match self.area() {
            Area::List => self.step_commit(down, extend, out),
            Area::Files => self.step_tree(if down { 1 } else { -1 }, out),
            Area::Diff => {
                if extend && self.mark.is_none() {
                    self.toggle_mark();
                }
                self.move_diff(if down { 1 } else { -1 });
            }
        }
    }

    fn move_by(&mut self, by: isize, out: &mut Out) {
        match self.area() {
            Area::List => {
                let steps = by.unsigned_abs().min(64);
                for _ in 0..steps {
                    let before = self.scope.clone();
                    self.step_commit(by > 0, false, out);
                    if self.scope == before {
                        break;
                    }
                }
            }
            Area::Files => self.step_tree(by, out),
            Area::Diff => self.move_diff(by),
        }
    }

    fn move_diff(&mut self, by: isize) {
        let len = self.items().len() as isize;
        self.diff_at = (self.diff_at as isize + by).clamp(0, (len - 1).max(0)) as usize;
    }

    /// Moves the tree's keys by `by` rows, showing the file they come to.
    fn step_tree(&mut self, by: isize, out: &mut Out) {
        let visible = self.visible();
        if visible.is_empty() {
            return;
        }
        let last = visible.len() as isize - 1;
        self.tree_at = (self.tree_at as isize + by).clamp(0, last) as usize;
        if let Some(index) = self.file_of(&self.tree[visible[self.tree_at]]) {
            self.select(index, out);
            self.reveal_selected();
        }
    }

    /// Shows the next or the previous file in the tree's order.
    fn step_file(&mut self, next: bool, out: &mut Out) {
        let order = self.listed_order();
        let at = self
            .selected
            .and_then(|c| order.iter().position(|i| *i == c));
        let to = match (at, next) {
            (None, _) => 0,
            (Some(at), true) => (at + 1).min(order.len().saturating_sub(1)),
            (Some(at), false) => at.saturating_sub(1),
        };
        if let Some(index) = order.get(to).copied() {
            self.select(index, out);
        }
    }

    /// Puts the diff's keys on the next hunk's first line, or the one
    /// before's.
    fn step_hunk(&mut self, next: bool) {
        let items = self.items();
        let starts: Vec<usize> = (items.iter().enumerate())
            .filter(|(i, item)| match item {
                Item::Hunk(..) => true,
                Item::Row(..) | Item::Pair(..) => {
                    // A pair starts its hunk with its first line.
                    let (f, row) = match **item {
                        Item::Pair(f, k) => {
                            let pair = self.pairs_of(f).get(k).copied();
                            match pair.and_then(|p| p.old.into_iter().chain(p.new).min()) {
                                Some(row) => (f, row),
                                None => return false,
                            }
                        }
                        Item::Row(f, row) => (f, row),
                        _ => return false,
                    };
                    let rows = self.patch(f).and_then(super::rows::Patch::rows);
                    let first = rows.and_then(|r| r.hunk_of(row).and_then(|k| r.hunk_start(k)));
                    first == Some(row)
                        && !matches!(items.get(i.wrapping_sub(1)), Some(Item::Hunk(..)))
                }
                _ => false,
            })
            .map(|(i, _)| i)
            .collect();
        let to = match next {
            true => starts.iter().find(|s| **s > self.diff_at),
            false => starts.iter().rev().find(|s| **s < self.diff_at),
        };
        if let Some(to) = to {
            self.diff_at = *to;
        }
    }

    /// Steps the scope to the older commit or the newer; with `extend`,
    /// takes it in along with those shown.
    pub(super) fn step_commit(&mut self, older: bool, extend: bool, out: &mut Out) {
        let Some(shown) = self.shown_history() else {
            return;
        };
        let Some(row) = shown.step(older, extend, self.span_from) else {
            return;
        };
        let scope = match extend {
            true => {
                let from = self
                    .span_from
                    .or_else(|| shown.span().map(|(new, old)| if older { new } else { old }));
                let (Some(from), Some(to)) = (from, shown.place_of(row)) else {
                    return;
                };
                let scope = shown.between(from, to);
                self.span_from = Some(from);
                scope
            }
            false => {
                let scope = shown.scope_of(row);
                self.span_from = None;
                scope
            }
        };
        if let Some(scope) = scope {
            self.set_scope(scope, out);
        }
    }

    /// Shows what a row of the timeline is of.
    pub(super) fn choose(&mut self, row: TimelineRow, out: &mut Out) {
        self.span_from = None;
        let none = self
            .shown_history()
            .is_none_or(|s| s.history.base.is_none());
        if row == TimelineRow::All && none {
            return self.set_scope(ChangeScope::Branch {}, out);
        }
        let scope = self.shown_history().and_then(|s| s.scope_of(row));
        match scope {
            Some(scope) => self.set_scope(scope, out),
            None => out.message(
                crate::status::Tone::Plain,
                match row {
                    TimelineRow::Work => "Nothing is uncommitted",
                    TimelineRow::Last => "The last turn changed nothing",
                    _ => "There is nothing to show there",
                },
            ),
        }
    }

    /// The commit shown, by its whole hash.
    fn about_commit(&self) -> Option<String> {
        match &self.scope {
            ChangeScope::Commits { first, last } if first == last => Some(last.clone()),
            _ => None,
        }
    }

    fn toggle_mark(&mut self) {
        let line = self
            .items()
            .get(self.diff_at)
            .and_then(|i| self.line_of(*i));
        self.mark = match (self.mark, line) {
            (None, Some((_, row))) => Some(row),
            _ => None,
        };
    }

    /// Enter: on from the commits to the files and from those to the
    /// diff; in the diff, writes on what the keys are on.
    fn enter(&mut self, ctx: &Ctx, out: &mut Out) {
        match self.area() {
            Area::List => self.step_area(true),
            Area::Files => {
                let visible = self.visible();
                match visible.get(self.tree_at).map(|r| &self.tree[*r]) {
                    Some(TreeRow::Dir { path, .. }) => {
                        let path = path.clone();
                        if !self.collapsed.remove(&path) {
                            self.collapsed.insert(path);
                        }
                    }
                    Some(_) => self.area = Area::Diff,
                    None => {}
                }
            }
            Area::Diff => match self.items().get(self.diff_at).copied() {
                Some(item) if self.gap_of(item).is_some() => self.expand(item, false, out),
                Some(item @ (Item::Row(..) | Item::Pair(..))) if self.line_of(item).is_some() => {
                    self.start_comment(out)
                }
                Some(Item::Card(_, id)) => self.edit_comment(id),
                Some(Item::Hunk(f, k)) => self.run(ctx, Do::DiscardHunk(f, k), out),
                Some(Item::Header(_)) => self.open_whole(),
                _ => {}
            },
        }
    }

    /// Esc: the mark goes, then the scope goes back to everything, then
    /// the panel closes.
    fn step_back(&mut self, out: &mut Out) {
        if self.mark.take().is_some() {
            return;
        }
        let whole = self.scope == ChangeScope::Branch {}
            || self
                .shown_history()
                .is_some_and(|s| s.history.base.is_none() && s.span() == Some((0, 0)));
        if !whole {
            self.span_from = None;
            return self.set_scope(ChangeScope::Branch {}, out);
        }
        self.close(out);
    }
}
