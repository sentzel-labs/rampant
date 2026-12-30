//! The changes panel: a worktree's changed files as a tree, the diff of the
//! one selected, the branch's commits to choose what is shown, review
//! comments on lines sent to an agent as one prompt, and the git writes
//! the desktop app's panel offers. A port of `rampant-app`'s
//! `changes` on `rampant_view::changes`, asking rampantd the same.
//!
//! What it shows ([`ChangeScope`]) is chosen in the timeline: everything
//! since the base, the uncommitted changes, a commit, a range of them, the
//! latest turn. rampantd lists the files ([`FetchReq::Changes`]) after
//! telling the worktree's state ([`FetchReq::GitState`]), which every write
//! names; the file selected and those beside it have their patches read
//! ([`FetchReq::ChangedFile`]); the branch's commits are read with
//! [`FetchReq::WorktreeHistory`]; and a [`FetchReq::FilesMoved`] kept asked
//! reads it all again when the files change ([`reading`]).
//!
//! The keys are the GUI panel's where it has them (`[` `]` older and
//! newer commit, `b` `l` `u` everything, last turn, uncommitted, `n` `p`
//! next and previous file, `c` asks the agent to commit, `o` the whole
//! file, `s` who gets the comments, `h` `f` the commits and the files,
//! Tab the next area, `?` the keys) and the TUI's own for what the GUI
//! does with the pointer: Enter on a line writes a comment on it (`v`
//! marks a range first), on a comment edits it and `d` deletes it, on a
//! hunk's bar discards it; `{` `}` step between hunks; `m` lists the git
//! writes; `/` finds and ⌃G goes to a line ([`find`]).

mod acting;
mod arrival;
mod comments;
mod departure;
mod find;
mod keys;
mod reading;
mod render;
pub mod rows;
mod shown;
pub mod side;
mod tray;
mod unchanged;
mod whole;

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rampant_keymap::Cmd;
use rampant_model::{ActionId, SessionId};
use rampant_protocol::{
    ActResult, ChangeScope, ChangedFile, Changes, FetchBody, FetchError, FetchId, FetchReq,
    GitState, WorktreeHistory, WorktreeRef,
};
use rampant_view::changes::comments::Comment;
use rampant_view::changes::items::Item;
use rampant_view::changes::short_oid;
use rampant_view::changes::timeline::Shown;
use rampant_view::changes::tree::{self, TreeRow};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::pickers::input::Input;
use crate::sidebar::Item as SidebarItem;
use crate::views::{Ctx, Key, Out, Ui, View};

use self::acting::Acting;
use self::comments::{Draft, Sending};
use self::find::Find;
use self::reading::Reads;
use self::rows::Patch;
use self::whole::Viewing;

/// What the keys move in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Area {
    /// The commits, while they are listed.
    List,
    Files,
    #[default]
    Diff,
}

/// The list of changed files.
#[derive(Clone, Debug)]
enum Listing {
    Loading,
    Ready(Changes),
    Failed(String),
}

/// What the bar under the panel takes the keys for, if anything.
enum Bar {
    /// The question before a write, and what it does.
    Confirm(String, acting::Do),
    /// The name of a branch to create at the detached HEAD.
    Naming(Input),
}

pub struct ChangesView {
    worktree: WorktreeRef,
    /// The sidebar item it was opened from, which closing it goes back to.
    back: Option<SidebarItem>,
    /// The agent the panel is aimed at: whose turns it offers, and who
    /// gets the comments unless another was picked.
    recipient: Option<SessionId>,
    /// Who was picked to get them, with `s` ([`tray`]).
    picked: Option<tray::SendTo>,
    /// The tray of comments, open, with the row the keys are on.
    tray: Option<usize>,
    scope: ChangeScope,
    /// The place in the branch a range of commits was begun at.
    span_from: Option<usize>,
    ignore_whitespace: bool,
    hide_tests: bool,
    by_turn: bool,
    /// Every file in one scroll, rather than the selected one.
    all_files: bool,
    /// Side by side, where there is room.
    split: bool,
    /// Long lines wrap; none wraps them in a narrow panel.
    wrap: Option<bool>,
    /// Where the worktree's files came from, if they came from another
    /// machine, and how far the branch they left has moved ([`departure`]).
    departure: departure::Departure,
    /// The choices as last read or kept ([`shown`]).
    kept_prefs: rampant_view::changes::prefs::ChangesPrefs,
    timeline_open: bool,
    tree_open: bool,
    area: Area,

    listing: Listing,
    /// By path.
    patches: HashMap<String, Patch>,
    /// Grows each time the list is read: a patch asked for before is
    /// stale.
    generation: u64,
    history: Option<WorktreeHistory>,
    history_error: Option<String>,
    reads: Reads,

    /// The tree's rows, of the files shown, by their index in `shown`.
    tree: Vec<TreeRow>,
    /// The files the tree shows, by their index in the listing.
    shown: Vec<usize>,
    collapsed: HashSet<String>,
    /// The tree's row the keys are on, among those visible.
    tree_at: usize,
    /// The file whose diff shows, by its index in the listing.
    selected: Option<usize>,

    /// The diff's item the keys are on, and the first in view.
    diff_at: usize,
    top: Cell<usize>,
    /// The diff's height at the last draw, for paging.
    height: Cell<usize>,
    /// The diff's width at the last draw: side by side needs room.
    width: Cell<u16>,
    /// Columns of the lines scrolled past.
    scroll_x: usize,
    /// The row a range of lines to comment on was begun at.
    mark: Option<usize>,

    comments: Vec<Comment>,
    next_id: u64,
    draft: Option<Draft>,
    sending: Option<Sending>,
    acting: Acting,
    bar: Option<Bar>,
    /// The menu of git writes, open, with the one the keys are on.
    menu: Option<usize>,
    find: Option<Find>,
    viewing: Option<Viewing>,
    /// The Markdown files switched to their source in file mode.
    sources: HashSet<String>,
    /// The sheet of the panel's keys shows.
    keys_open: bool,
    /// Set by a timer thread when the wait for the files to change is to
    /// be asked again.
    retry: Arc<AtomicBool>,
    /// Beside the main area ([`side`]) rather than in it.
    pub(crate) side: bool,
    /// Another worktree's changes, held back until they show together
    /// ([`arrival`]).
    arrival: Option<arrival::Arrival>,
    /// Set by a timer thread when the parts held back are waited for no
    /// longer.
    late: Arc<AtomicBool>,
}

impl ChangesView {
    /// The panel on `worktree`, aimed at `recipient` if it was opened from
    /// an agent's chat, and `back` the sidebar item it was opened from.
    pub fn new(
        worktree: WorktreeRef,
        recipient: Option<SessionId>,
        back: Option<SidebarItem>,
    ) -> Self {
        let (comments, next_id) = comments::take_kept(&worktree);
        Self {
            worktree,
            back,
            recipient,
            picked: None,
            tray: None,
            scope: ChangeScope::Branch {},
            span_from: None,
            ignore_whitespace: false,
            hide_tests: false,
            by_turn: false,
            all_files: false,
            split: false,
            wrap: None,
            departure: Default::default(),
            kept_prefs: Default::default(),
            timeline_open: true,
            tree_open: true,
            area: Area::Files,
            listing: Listing::Loading,
            patches: HashMap::new(),
            generation: 0,
            history: None,
            history_error: None,
            reads: Reads::default(),
            tree: Vec::new(),
            shown: Vec::new(),
            collapsed: HashSet::new(),
            tree_at: 0,
            selected: None,
            diff_at: 0,
            top: Cell::new(0),
            height: Cell::new(20),
            width: Cell::new(80),
            scroll_x: 0,
            mark: None,
            comments,
            next_id,
            draft: None,
            sending: None,
            acting: Acting::default(),
            bar: None,
            menu: None,
            find: None,
            viewing: None,
            sources: HashSet::new(),
            keys_open: false,
            retry: Arc::default(),
            side: false,
            arrival: None,
            late: Arc::default(),
        }
    }

    /// Opens on `scope`, as a chat's link to a commit opens the panel.
    pub fn at_scope(mut self, scope: ChangeScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn worktree(&self) -> &WorktreeRef {
        &self.worktree
    }

    pub fn scope(&self) -> &ChangeScope {
        &self.scope
    }

    fn files(&self) -> &[ChangedFile] {
        match &self.listing {
            Listing::Ready(changes) => &changes.files,
            _ => &[],
        }
    }

    fn selected_file(&self) -> Option<&ChangedFile> {
        self.files().get(self.selected?)
    }

    /// The patch of the file at `index`, if read.
    fn patch(&self, index: usize) -> Option<&Patch> {
        self.patches.get(&self.files().get(index)?.path)
    }

    /// The timeline's view of the history, if read.
    fn shown_history(&self) -> Option<Shown<'_>> {
        Some(Shown {
            history: self.history.as_ref()?,
            scope: &self.scope,
            last: matches!(self.scope, ChangeScope::Turn { .. }),
            session: self.recipient,
            by_turn: self.by_turn,
            open: self.timeline_open,
            base_open: false,
        })
    }

    /// The scope as a comment's prompt names it, as the GUI's panel does.
    fn scope_label(&self) -> String {
        match &self.scope {
            ChangeScope::Branch {} => "the branch's changes".into(),
            ChangeScope::Uncommitted {} => "the uncommitted changes".into(),
            ChangeScope::Commits { first, last } if first == last => {
                format!("the changes of commit {}", short_oid(last))
            }
            ChangeScope::Commits { first, last } => format!(
                "the changes of commits {} to {}",
                short_oid(first),
                short_oid(last)
            ),
            ChangeScope::Since { first } => {
                format!("the changes since commit {}", short_oid(first))
            }
            ChangeScope::From { commit } => {
                format!("the changes since commit {}", short_oid(commit))
            }
            ChangeScope::Stopped {} => "the files of the stopped rebase".into(),
            ChangeScope::Turn { session, prompt } => match self.turn_title(*session, *prompt) {
                Some(title) => format!("the changes of the turn “{title}”"),
                None => "the changes of one turn".into(),
            },
        }
    }

    /// The title of the turn `prompt` of `session` started, where the
    /// history or the list names it.
    fn turn_title(&self, session: SessionId, prompt: ActionId) -> Option<String> {
        let history = self.history.as_ref();
        let last = history
            .and_then(|h| h.last_turn.as_ref())
            .filter(|t| t.prompt == prompt && self.recipient == Some(session))
            .map(|t| t.title.clone());
        let turns = history.and_then(|h| {
            (h.turns.iter())
                .find(|t| t.prompt == prompt && t.session == session)
                .map(|t| t.title.clone())
        });
        let listed = match &self.listing {
            Listing::Ready(c) => (c.turns.iter())
                .find(|t| t.prompt == prompt)
                .map(|t| t.title.clone()),
            _ => None,
        };
        last.or(turns).or(listed)
    }

    /// Builds the tree of the files shown, keeping the selection on its
    /// file.
    fn retree(&mut self) {
        let hide = self.hide_tests;
        self.shown = (0..self.files().len())
            .filter(|i| !(hide && rampant_view::changes::review::is_test(&self.files()[*i].path)))
            .collect();
        let paths: Vec<&str> = (self.shown.iter())
            .map(|i| self.files()[*i].path.as_str())
            .collect();
        self.tree = tree::rows(&paths);
        if self.selected.is_some_and(|s| !self.shown.contains(&s)) {
            self.selected = None;
        }
        if self.selected.is_none() {
            self.selected = self.listed_order().first().copied();
        }
        self.reveal_selected();
    }

    /// The visible rows of the tree, by index.
    fn visible(&self) -> Vec<usize> {
        tree::visible(&self.tree, &self.collapsed)
    }

    /// The file a tree row is of, by its index in the listing.
    fn file_of(&self, row: &TreeRow) -> Option<usize> {
        match row {
            TreeRow::File { index, .. } => self.shown.get(*index).copied(),
            TreeRow::Dir { .. } => None,
        }
    }

    /// The files in the tree's order, by their index in the listing.
    fn listed_order(&self) -> Vec<usize> {
        (self.tree.iter()).filter_map(|r| self.file_of(r)).collect()
    }

    /// Puts the tree's keys on the selected file.
    fn reveal_selected(&mut self) {
        let Some(selected) = self.selected else {
            return;
        };
        let visible = self.visible();
        if let Some(at) = visible
            .iter()
            .position(|&r| self.file_of(&self.tree[r]) == Some(selected))
        {
            self.tree_at = at;
        }
    }

    /// Shows the diff of the file at `index`, from its top; with every
    /// file in one scroll, goes to its header.
    fn select(&mut self, index: usize, out: &mut Out) {
        if self.all_files {
            self.selected = Some(index);
            if let Some(at) = self.items().iter().position(|i| *i == Item::Header(index)) {
                self.diff_at = at;
                self.top.set(at);
            }
            self.mark = None;
            self.reveal_selected();
            return self.follow_keys(out);
        }
        if self.selected != Some(index) {
            self.selected = Some(index);
            self.diff_at = 0;
            self.top.set(0);
            self.scroll_x = 0;
            self.mark = None;
        }
        self.reveal_selected();
        self.want_selected(out);
    }

    /// The diff's items, of the selected file or of every file, as drawn
    /// ([`shown`]).
    fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if self.about().is_some() {
            items.push(Item::About);
        }
        let Some(f) = self.selected.filter(|_| !self.files().is_empty()) else {
            if matches!(self.listing, Listing::Ready(_)) {
                items.push(Item::Nothing);
            }
            return items;
        };
        match self.all_files {
            true => {
                for f in self.listed_order() {
                    self.file_items(f, &mut items);
                }
            }
            false => self.file_items(f, &mut items),
        }
        items
    }

    /// What the card over the files says of the scope, for a commit or a
    /// turn.
    fn about(&self) -> Option<String> {
        let history = self.history.as_ref()?;
        match &self.scope {
            ChangeScope::Commits { first, last } if first == last => {
                let (_, commit) = rampant_view::changes::timeline::find(history, last)?;
                Some(format!(
                    "Commit {} · {} · {}",
                    short_oid(&commit.oid),
                    commit.subject,
                    commit.author
                ))
            }
            ChangeScope::Turn { session, prompt } => {
                let title = self.turn_title(*session, *prompt)?;
                Some(format!("Turn “{title}”"))
            }
            _ => None,
        }
    }

    /// The agents in the worktree, in the sidebar's order: who comments can
    /// go to.
    fn chats<'a>(&self, ctx: &'a Ctx) -> Vec<&'a rampant_view::sidebar::model::AgentRow> {
        let mut chats: Vec<_> = (ctx.sidebar.worktree(&self.worktree))
            .map(|(_, w)| w.agents.iter().collect())
            .unwrap_or_default();
        if let Some(id) = self.recipient
            && !chats.iter().any(|s| s.id == id)
            && let Some(s) = ctx.sidebar.agent(id)
        {
            chats.insert(0, s);
        }
        chats
    }

    /// Who gets what is sent now: the chat picked, else the one the panel
    /// is aimed at, else the worktree's first.
    fn goes<'a>(&self, ctx: &'a Ctx) -> Option<&'a rampant_view::sidebar::model::AgentRow> {
        let chats = self.chats(ctx);
        let find = |id: Option<SessionId>| chats.iter().copied().find(|s| Some(s.id) == id);
        let picked = match self.picked {
            Some(tray::SendTo::Chat(id)) => Some(id),
            _ => None,
        };
        find(picked)
            .or_else(|| find(self.recipient))
            .or_else(|| chats.first().copied())
    }
}

impl Drop for ChangesView {
    fn drop(&mut self) {
        comments::keep(
            &self.worktree,
            std::mem::take(&mut self.comments),
            self.next_id,
        );
    }
}

impl View for ChangesView {
    fn title(&self, ctx: &Ctx) -> String {
        let label = (ctx.sidebar.worktree(&self.worktree))
            .map_or_else(|| self.worktree.path.clone(), |(_, w)| w.label.clone());
        format!("Changes · {label}")
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.read_prefs(ctx);
        self.read_departure(ctx);
        self.refresh(out);
    }

    fn closed(&mut self, _ctx: &Ctx, out: &mut Out) {
        self.unwatch(out);
    }

    fn woken(&mut self, _ctx: &Ctx, out: &mut Out) {
        self.poll_departure();
        self.arrival_woken();
        if self.retry.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.watch(out);
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        render::render(self, ctx, area, buf);
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        render::cursor(self, ctx, area)
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let took = keys::key(self, ctx, key.pressed, out);
        if took && self.area() == Area::Diff {
            self.follow_keys(out);
        }
        self.keep_prefs(ctx, out);
        took
    }

    fn paste(&mut self, _ctx: &Ctx, text: &str, _out: &mut Out) -> bool {
        let input = match (&mut self.draft, &mut self.bar, &mut self.find) {
            (Some(draft), _, _) => &mut draft.input,
            (_, Some(Bar::Naming(input)), _) => input,
            (_, _, Some(find)) => &mut find.input,
            _ => return false,
        };
        input.insert(text);
        if let Some(find) = &mut self.find {
            find.stale = true;
        }
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            // Beside the main area, the app shows and hides it.
            Cmd::ToggleChanges | Cmd::MaximiseChanges if self.side => false,
            Cmd::ToggleChanges | Cmd::MaximiseChanges => {
                self.close(out);
                true
            }
            Cmd::Find => {
                self.open_find(false);
                out.ui(Ui::FocusMain);
                true
            }
            Cmd::FindNext | Cmd::FindPrev if self.find.is_some() => {
                self.find_step(ctx, cmd == Cmd::FindNext);
                true
            }
            _ => false,
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.reads.sent(id, req);
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        self.took(ctx, id, body, out);
        self.arrived(ctx, out);
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        self.acted(ctx, id, result, out);
        self.comments_acked(id, result, out);
    }
}

impl ChangesView {
    /// Closes the panel: back to what it was opened from, else the
    /// sidebar.
    fn close(&mut self, out: &mut Out) {
        if self.side {
            return out.ui(Ui::Command(Cmd::ToggleChanges));
        }
        match self.back.clone() {
            Some(item) => out.ui(Ui::Select(item)),
            None => out.ui(Ui::FocusSidebar),
        }
    }

    /// The state's version the user acts on, and the state: from before
    /// the files shown, or the commits where those never change.
    fn seen(&self) -> Option<&Rc<GitState>> {
        let files = (self.reads.listing_seen.as_ref())
            .filter(|_| !settled(&self.scope) && matches!(self.listing, Listing::Ready(_)));
        files.or(self.reads.history_seen.as_ref())
    }
}

/// The changes of `scope` never change: those of commits.
fn settled(scope: &ChangeScope) -> bool {
    matches!(scope, ChangeScope::Commits { .. })
}
