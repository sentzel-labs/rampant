//! History (`show-history`): every harness's past sessions in the main
//! pane, a page at a time, with the selected one's conversation beside
//! them ([`preview`]). The desktop app's History is the model.
//!
//! The list asks rampantd for a page ([`FetchReq::BrowseHistory`]) as the
//! query or a filter changes and for the next as the selection nears its
//! end; only the latest question's answer shows. Without a query the rows
//! group by day or by project; a query's matches come best first. While
//! rampantd still reads the history it asks again every while.
//!
//! Keys: typing edits the query, ↑ ↓ PageUp PageDown move, Enter continues
//! the session (shows the rampant session running it, restores an archived
//! one, else resumes it in a new session, at the message it was found by),
//! Tab gives the preview the keyboard, ⌃O opens the row's menu (fork, read
//! an archived transcript, open its worktree, copy its link, ID or resume
//! command, move it to the Trash), ⌃T the filters, ⌃G groups by day or
//! project, ⌃X moves the session to the Trash, after asking. Esc clears the
//! query, then gives the sidebar the keyboard.
//!
//! Also here: an archived session's transcript, read-only ([`archive`]),
//! the list of archived sessions to restore ([`restore`]), and the
//! commands that open them ([`commands`]).

pub mod archive;
pub mod commands;
pub mod popup;
pub mod preview;
pub mod restore;
#[cfg(test)]
pub(crate) mod tests;

use std::time::{Duration, Instant};

use chrono::Local;
use rampant_client::host::{HostId, Hosted};
use rampant_keymap::Cmd;
use rampant_model::{ActionId, Harness, SessionId, UNTITLED};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, HistoryCursor,
    HistoryDeletion, HistoryFilter, HistoryHit, HistoryOrder, WorktreeRef,
};
use rampant_view::history::filter::{self, Filters, Group, Kind, Place, Status, When};
use rampant_view::intent::FoundMessage;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};

use self::popup::{Entry as PopEntry, Picked, Popup};
use self::preview::Preview;
use crate::app::Effect;
use crate::keys::is;
use crate::pickers::history::{Continue, continuation};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::pickers::path::fetch_error;
use crate::pickers::project::{ago, now_ms};
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Sessions asked for per page.
pub const PAGE: u32 = 50;
/// How close to the list's end the selection asks for the next page.
const AHEAD: usize = 15;
/// How often History asks again while the index is being built.
const REFRESH: Duration = Duration::from_secs(2);

/// What a page was asked for.
#[derive(Clone, Debug, PartialEq)]
struct Question {
    query: String,
    filter: HistoryFilter,
    order: HistoryOrder,
}

/// Whether `query` has a word to find.
fn searches(query: &str) -> bool {
    query.contains(char::is_alphanumeric)
}

/// Which part has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    List,
    Preview,
}

/// What a row's menu does to its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAct {
    Continue,
    Fork,
    Read,
    OpenWorktree,
    CopyLink,
    CopyId,
    CopyResume,
    Delete,
}

/// A filter the filters' menu steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterAct {
    Harness,
    When,
    Place,
    Kind,
    Status,
    Tools,
    /// The shown profile's sessions, or every profile's.
    Profiles,
    Group,
    Clear,
}

/// What the confirmation of a deletion does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    Delete,
    Cancel,
}

/// The menu open over the page.
enum Menu {
    Row(Popup<RowAct>),
    Filters(Popup<FilterAct>),
    Confirm(Popup<Confirm>),
}

/// A session being deleted.
struct Deleting {
    hit: HistoryHit,
    /// Asking what deleting would do: waiting for the fetch's ID, then
    /// its answer.
    waiting: bool,
    asked: Option<FetchId>,
    deletion: Option<HistoryDeletion>,
}

/// What an action sent is for.
enum Sent {
    /// Shows the session once done, at the message found, if any.
    Open(Option<SessionId>, Option<FoundMessage>),
    /// Drops the deleted session from the list.
    Deleted(Harness, String),
}

pub struct HistoryView {
    pub list: FuzzyList<usize>,
    pub hits: Vec<HistoryHit>,
    pub filters: Filters,
    /// How rows group without a query: by day or by project.
    pub group: Group,
    profile: Option<String>,
    home: Option<String>,
    /// The question whose rows show.
    shown: Option<Question>,
    /// A browse waiting for its ID, and whether it asks the next page.
    waiting: Option<(Question, bool)>,
    asked: Option<(FetchId, Question, bool)>,
    next: Option<HistoryCursor>,
    indexing: bool,
    error: Option<String>,
    pub preview: Preview,
    pub part: Part,
    menu: Option<Menu>,
    deleting: Option<Deleting>,
    sent: Option<(ActionId, Sent)>,
    refresh_at: Option<Instant>,
    /// The preview's width at the last draw, for its keys.
    preview_width: std::cell::Cell<u16>,
    /// It shows only the session it opened with, until a query is typed.
    only: bool,
    /// It lists every profile's sessions, not only the shown profile's.
    everywhere: bool,
}

impl HistoryView {
    /// History of `profile`'s sessions; it asks for the first page as it
    /// opens.
    pub fn new(profile: Option<String>) -> Self {
        let mut list = FuzzyList::new("› ", "Search past sessions…").filter(Filter::AsGiven);
        list.empty = "Loading…".into();
        Self {
            list,
            hits: Vec::new(),
            filters: Filters::default(),
            group: Group::Day,
            profile,
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
            shown: None,
            waiting: None,
            asked: None,
            next: None,
            indexing: false,
            error: None,
            preview: Preview::default(),
            part: Part::List,
            menu: None,
            deleting: None,
            sent: None,
            refresh_at: None,
            preview_width: std::cell::Cell::new(60),
            only: false,
            everywhere: false,
        }
    }

    /// History showing only the archived sessions.
    pub fn archived(profile: Option<String>) -> Self {
        let mut view = Self::new(profile);
        view.filters.status = Status::Archived;
        view
    }

    /// History of the sessions in `worktree`, as a worktree's "Past
    /// sessions" opens it.
    pub fn of_worktree(profile: Option<String>, worktree: WorktreeRef) -> Self {
        let mut view = Self::new(profile);
        view.filters.place = Place::Worktree(Hosted::new(HostId::Local, worktree));
        view
    }

    /// History showing `hit` alone, as the usage page opens a session that
    /// ran outside rampant; typing lists the rest.
    pub fn with_hit(profile: Option<String>, hit: HistoryHit) -> Self {
        let mut view = Self::new(profile);
        view.hits = vec![hit];
        view.only = true;
        view
    }

    fn question(&self, ctx: &Ctx) -> Question {
        let query = self.list.query().to_owned();
        let mut filter = self.filters.request(ctx.sidebar, Local::now());
        filter.profile = self.profile.clone().filter(|_| !self.everywhere);
        let order = match searches(&query) {
            true => HistoryOrder::Best,
            false => HistoryOrder::Newest,
        };
        Question {
            query,
            filter,
            order,
        }
    }

    /// Asks for the first page of what the query and filters say.
    fn ask(&mut self, ctx: &Ctx, out: &mut Out) {
        let question = self.question(ctx);
        out.fetch(FetchReq::BrowseHistory {
            query: question.query.clone(),
            filter: question.filter.clone(),
            after: None,
            limit: PAGE,
            order: question.order,
        });
        self.waiting = Some((question, false));
        self.refresh_at = None;
        self.list.status = Some("Searching…".into());
    }

    /// Asks for the next page if the selection is near the end.
    fn ask_more(&mut self, out: &mut Out) {
        let (Some(next), Some(shown)) = (self.next, &self.shown) else {
            return;
        };
        if self.waiting.is_some() || self.asked.is_some() {
            return;
        }
        let at = self.selected_place().unwrap_or(0);
        if at + AHEAD < self.list.len() {
            return;
        }
        out.fetch(FetchReq::BrowseHistory {
            query: shown.query.clone(),
            filter: shown.filter.clone(),
            after: Some(next),
            limit: PAGE,
            order: shown.order,
        });
        self.waiting = Some((shown.clone(), true));
    }

    /// The selected row's place in the list.
    fn selected_place(&self) -> Option<usize> {
        let sel = *self.list.selected()?;
        self.list.entries().iter().position(|e| e.value == sel)
    }

    pub fn selected_hit(&self) -> Option<&HistoryHit> {
        self.hits.get(*self.list.selected()?)
    }

    fn place(&self, cwd: &str) -> String {
        match &self.home {
            Some(home) if cwd.starts_with(home.as_str()) => format!("~{}", &cwd[home.len()..]),
            _ => cwd.to_owned(),
        }
    }

    /// The groups rows are arranged in now.
    fn grouping(&self) -> Group {
        match self.shown.as_ref().is_some_and(|q| searches(&q.query)) {
            true => Group::Best,
            false => self.group,
        }
    }

    /// Lists the hits, arranged, keeping the selection on its session.
    fn arrange(&mut self, ctx: &Ctx, keep: bool) {
        let now = now_ms();
        let hosted: Vec<Hosted<HistoryHit>> = (self.hits.iter())
            .map(|h| Hosted::new(HostId::Local, h.clone()))
            .collect();
        let model = ctx.sidebar;
        let groups = filter::arrange(
            &hosted,
            self.grouping(),
            &self.filters.place,
            |_| (model, None),
            Local::now(),
        );
        let mut entries = Vec::with_capacity(self.hits.len());
        for (label, rows) in groups {
            for at in rows {
                let hit = &self.hits[at];
                let title = match hit.title.trim() {
                    "" => UNTITLED.to_owned(),
                    _ => hit.title.clone(),
                };
                let mut detail = vec![hit.harness.display_name().to_owned()];
                if self.grouping() != Group::Project {
                    detail.extend(hit.cwd.as_deref().map(|c| self.place(c)));
                }
                detail.push(ago(now, hit.last_ms));
                if hit.session.is_some() {
                    detail.push("open".into());
                } else if hit.archived.is_some() {
                    detail.push("archived".into());
                }
                let mut entry = Entry::new(at, title).detail(detail.join(" · "));
                if let Some(label) = &label {
                    entry = entry.group(label.clone());
                }
                entries.push(entry);
            }
        }
        let was = self
            .selected_hit()
            .map(|h| (h.harness, h.native_id.clone()));
        self.list.set_entries(entries);
        if keep && let Some((harness, id)) = was {
            let hits = &self.hits;
            self.list
                .select_where(|at| hits[*at].harness == harness && hits[*at].native_id == id);
        }
        self.list.empty = match &self.error {
            Some(e) => format!("Can't list past sessions: {e}"),
            None if self.filters.count() > 0 => "No past session matches these filters".into(),
            None => "No past session matches".into(),
        };
        let n = self.hits.len();
        let mut status = match (n, self.next.is_some()) {
            (1, _) => "1 session".to_owned(),
            (n, false) => format!("{n} sessions"),
            (n, true) => format!("{n}+ sessions"),
        };
        let filters = self.filters.count();
        if filters > 0 {
            status.push_str(&format!(" · {filters} filters on"));
        }
        if self.indexing {
            status.push_str(" · still reading the history, older ones may be missing");
        }
        self.list.status = Some(status);
    }

    /// Shows the selected session's conversation.
    fn follow(&mut self, out: &mut Out) {
        match self.selected_hit().cloned() {
            Some(hit) => self.preview.show(&hit, out),
            None => self.preview.clear(),
        }
        self.ask_more(out);
    }

    /// Continues the selected session.
    fn continue_selected(&mut self, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if self.sent.is_some() {
            return;
        }
        let found = FoundMessage::of(&hit).map(|f| (*f).clone());
        match continuation(&hit) {
            Err(why) => out.message(Tone::Plain, why),
            Ok(Continue::Show(session)) => {
                out.ui(Ui::Select(Item::Session(session)));
                if let Some(found) = found {
                    out.ui(Ui::Seek(found));
                }
            }
            Ok(Continue::Restore(session)) => {
                let id = out.act(Action::Restore { session });
                self.sent = Some((id, Sent::Open(Some(session), found)));
                out.message(Tone::Busy, "Restoring…");
            }
            Ok(Continue::Resume {
                harness,
                native_id,
                cwd,
            }) => {
                if !std::path::Path::new(&cwd).is_dir() {
                    return out.message(Tone::Plain, "The directory this session ran in is gone.");
                }
                let id = out.act(new_session(cwd, harness, native_id, false));
                self.sent = Some((id, Sent::Open(None, found)));
                out.message(Tone::Busy, "Starting…");
            }
        }
    }

    /// Starts a rampant session of its own from the selected one, which
    /// stays as it was.
    fn fork_selected(&mut self, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if self.sent.is_some() {
            return;
        }
        if let Some(why) = &hit.no_fork {
            return out.message(Tone::Plain, format!("This session can't be forked: {why}."));
        }
        let Some(cwd) = hit.cwd.clone() else {
            return out.message(
                Tone::Plain,
                "The agent didn't record where this session ran.",
            );
        };
        if !std::path::Path::new(&cwd).is_dir() {
            return out.message(Tone::Plain, "The directory this session ran in is gone.");
        }
        let id = out.act(new_session(cwd, hit.harness, hit.native_id.clone(), true));
        self.sent = Some((id, Sent::Open(None, None)));
        out.message(Tone::Busy, "Starting…");
    }

    /// The listed worktree `hit` ran in.
    fn worktree(ctx: &Ctx, hit: &HistoryHit) -> Option<WorktreeRef> {
        let cwd = hit.cwd.as_deref()?;
        let (w, ..) = rampant_view::sidebar::model::worktree_holding(ctx.sidebar, cwd)?;
        Some(w)
    }

    fn row_menu(&self, ctx: &Ctx, hit: &HistoryHit) -> Popup<RowAct> {
        let live = hit.session.is_some();
        let no = |on: bool, why: &str| (!on).then(|| why.to_owned());
        let entries = vec![
            PopEntry::new(if live { "Show" } else { "Continue" }, RowAct::Continue),
            PopEntry::new("Fork", RowAct::Fork).disabled(match (&hit.no_fork, &hit.cwd) {
                (Some(why), _) => Some(why.clone()),
                (None, None) => Some("no directory known".into()),
                _ => None,
            }),
            PopEntry::new("Read the transcript", RowAct::Read)
                .disabled(no(hit.archived.is_some(), "not archived")),
            PopEntry::new("Open worktree", RowAct::OpenWorktree)
                .disabled(no(Self::worktree(ctx, hit).is_some(), "not listed")),
            PopEntry::new("Copy session link", RowAct::CopyLink).disabled(no(
                hit.session.or(hit.archived).is_some(),
                "Rampant didn't run it",
            )),
            PopEntry::new("Copy session ID", RowAct::CopyId),
            PopEntry::new("Copy resume command", RowAct::CopyResume)
                .disabled(no(!hit.resume_command.is_empty(), "none")),
            PopEntry::new("Move to Trash…", RowAct::Delete).disabled(deletes(hit).err()),
        ];
        Popup::new(hit.title.trim().to_owned(), entries)
    }

    fn row_act(&mut self, ctx: &Ctx, act: RowAct, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        match act {
            RowAct::Continue => self.continue_selected(out),
            RowAct::Fork => self.fork_selected(out),
            RowAct::Read => {
                if let Some(session) = hit.archived {
                    out.ui(Ui::Open(Box::new(archive::ArchiveView::new(session))));
                    out.ui(Ui::FocusMain);
                }
            }
            RowAct::OpenWorktree => {
                if let Some(w) = Self::worktree(ctx, &hit) {
                    out.ui(Ui::Select(Item::Worktree(w)));
                }
            }
            RowAct::CopyLink => {
                if let Some(session) = hit.session.or(hit.archived) {
                    let channel = ctx.env.paths.as_ref().map(|p| p.channel.to_string());
                    let link =
                        crate::diagnostics::debug_info::session_link(channel.as_deref(), session);
                    out.effect(Effect::Copy(link));
                    out.message(Tone::Good, "Session link copied");
                }
            }
            RowAct::CopyId => {
                out.effect(Effect::Copy(hit.native_id.clone()));
                out.message(Tone::Good, "Session ID copied");
            }
            RowAct::CopyResume => {
                out.effect(Effect::Copy(hit.resume_command.clone()));
                out.message(Tone::Good, "Resume command copied");
            }
            RowAct::Delete => self.delete_selected(out),
        }
    }

    /// Asks what deleting the selected session would do, to confirm it.
    fn delete_selected(&mut self, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if let Err(why) = deletes(&hit) {
            return out.message(Tone::Plain, format!("It can't be deleted here: {why}"));
        }
        out.fetch(FetchReq::HistoryDeletion {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
        });
        self.deleting = Some(Deleting {
            hit,
            waiting: true,
            asked: None,
            deletion: None,
        });
    }

    fn confirm_delete(&mut self, out: &mut Out) {
        let Some(Deleting {
            hit,
            deletion: Some(deletion),
            ..
        }) = self.deleting.take()
        else {
            return;
        };
        let id = out.act(Action::DeleteHistory {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
            paths: deletion.paths,
            archived: deletion.archived,
        });
        self.sent = Some((id, Sent::Deleted(hit.harness, hit.native_id)));
    }

    /// Drops the session from the list, selecting the row after it.
    fn forget(&mut self, ctx: &Ctx, harness: Harness, native_id: &str, out: &mut Out) {
        let place = self.selected_place();
        self.hits
            .retain(|h| !(h.harness == harness && h.native_id == native_id));
        self.arrange(ctx, false);
        if let Some(place) = place {
            self.list
                .step(place.min(self.list.len().saturating_sub(1)) as isize);
        }
        self.follow(out);
    }

    fn filters_menu(&self, ctx: &Ctx) -> Popup<FilterAct> {
        let f = &self.filters;
        let harness = f.harness.map_or("Any agent", |h| h.display_name());
        let place = match &f.place {
            Place::Any => "Anywhere".to_owned(),
            Place::Project(p) => crate::sidebar::project(ctx.sidebar, &p.value)
                .map_or_else(|| "A project".to_owned(), |p| p.name.clone()),
            Place::Worktree(w) => filter::worktree_name(ctx.sidebar, &w.value),
            Place::Other => "Elsewhere".to_owned(),
        };
        let group = match self.group {
            Group::Project => "Project",
            _ => "Day",
        };
        let tools = if f.tools { "Listed" } else { "Hidden" };
        let profiles = if self.everywhere {
            "Every one's"
        } else {
            "This one's"
        };
        let mut entries = vec![
            PopEntry::new("Agent", FilterAct::Harness).value(harness),
            PopEntry::new("When", FilterAct::When).value(f.when.label()),
            PopEntry::new("Where", FilterAct::Place).value(place),
            PopEntry::new("Worktree", FilterAct::Kind).value(f.kind.label()),
            PopEntry::new("Status", FilterAct::Status).value(f.status.label()),
            PopEntry::new("Other tools' sessions", FilterAct::Tools).value(tools),
            PopEntry::new("Group by", FilterAct::Group).value(group),
            PopEntry::new("Clear the filters", FilterAct::Clear)
                .disabled((f.count() == 0).then(|| "none on".to_owned())),
        ];
        // As the desktop app's toggle beside the filters, with profiles.
        if ctx.sidebar.multi() && self.profile.is_some() {
            let at = entries.len() - 2;
            entries.insert(
                at,
                PopEntry::new("Profiles", FilterAct::Profiles).value(profiles),
            );
        }
        Popup::new("Filters", entries)
    }

    /// Steps `act`'s filter by `by`; returns whether the rows need asking
    /// again, rather than arranging.
    fn step_filter(&mut self, ctx: &Ctx, act: FilterAct, by: i8) -> bool {
        let f = &mut self.filters;
        match act {
            FilterAct::Harness => {
                let all: Vec<Option<Harness>> = std::iter::once(None)
                    .chain(Harness::ALL.map(Some))
                    .collect();
                f.harness = step(&all, &f.harness, by);
            }
            FilterAct::When => f.when = step(&When::ALL, &f.when, by),
            FilterAct::Place => {
                let mut all = vec![Place::Any];
                for p in &ctx.sidebar.projects {
                    all.push(Place::Project(Hosted::new(HostId::Local, p.id.clone())));
                    if p.worktrees.len() > 1 {
                        all.extend(p.worktrees.iter().map(|w| {
                            Place::Worktree(Hosted::new(
                                HostId::Local,
                                WorktreeRef {
                                    project: p.id.clone(),
                                    path: w.path.clone(),
                                },
                            ))
                        }));
                    }
                }
                all.push(Place::Other);
                f.place = step(&all, &f.place, by);
            }
            FilterAct::Kind => f.kind = step(&Kind::ALL, &f.kind, by),
            FilterAct::Status => f.status = step(&Status::ALL, &f.status, by),
            FilterAct::Tools => f.tools = !f.tools,
            FilterAct::Profiles => self.everywhere = !self.everywhere,
            FilterAct::Group => {
                self.group = match self.group {
                    Group::Project => Group::Day,
                    _ => Group::Project,
                };
                return false;
            }
            FilterAct::Clear => *f = Filters::default(),
        }
        true
    }

    fn menu_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        match menu {
            Menu::Row(popup) => match popup.key(key) {
                Picked::Close => self.menu = None,
                Picked::Act(act, _) => {
                    self.menu = None;
                    self.row_act(ctx, act, out);
                }
                Picked::Nothing => {}
            },
            Menu::Filters(popup) => match popup.key(key) {
                Picked::Close => self.menu = None,
                Picked::Act(act, by) => {
                    match self.step_filter(ctx, act, by) {
                        true => self.ask(ctx, out),
                        false => {
                            self.arrange(ctx, true);
                            self.follow(out);
                        }
                    }
                    let entries = self.filters_menu(ctx).entries;
                    if let Some(Menu::Filters(popup)) = &mut self.menu {
                        popup.set_entries(entries);
                    }
                }
                Picked::Nothing => {}
            },
            Menu::Confirm(popup) => match popup.key(key) {
                Picked::Act(Confirm::Delete, _) => {
                    self.menu = None;
                    self.confirm_delete(out);
                }
                Picked::Close | Picked::Act(Confirm::Cancel, _) => {
                    self.menu = None;
                    self.deleting = None;
                }
                Picked::Nothing => {}
            },
        }
    }

    fn list_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "ctrl-o") {
            if let Some(hit) = self.selected_hit().cloned() {
                self.menu = Some(Menu::Row(self.row_menu(ctx, &hit)));
            }
            return true;
        }
        if is(p, "ctrl-t") {
            self.menu = Some(Menu::Filters(self.filters_menu(ctx)));
            return true;
        }
        if is(p, "ctrl-g") {
            self.step_filter(ctx, FilterAct::Group, 1);
            self.arrange(ctx, true);
            return true;
        }
        if is(p, "ctrl-x") {
            self.delete_selected(out);
            return true;
        }
        match self.list.key(p) {
            Outcome::Cancel => {
                if self.list.query().is_empty() {
                    out.ui(Ui::FocusSidebar);
                } else {
                    self.list.set_query("");
                    self.ask(ctx, out);
                }
            }
            Outcome::Chose => self.continue_selected(out),
            Outcome::Typed => self.ask(ctx, out),
            Outcome::Moved => self.follow(out),
            Outcome::Complete => self.part = Part::Preview,
            Outcome::Ignored => return false,
        }
        true
    }

    fn areas(&self, area: Rect) -> (Rect, Option<Rect>) {
        if area.width < 70 {
            return (area, None);
        }
        let [list, preview] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(area);
        (list, Some(preview))
    }
}

/// The action that continues `native_id` in a new session, or forks it.
fn new_session(cwd: String, harness: Harness, native_id: String, fork: bool) -> Action {
    Action::NewSession {
        parent: None,
        cwd,
        harness,
        resume: Some(native_id),
        fork,
        ask_approvals: false,
        model: None,
        effort: None,
        mode: None,
        last_picked: false,
    }
}

/// Whether `hit` can be deleted from here, or why not.
pub fn deletes(hit: &HistoryHit) -> Result<(), String> {
    if hit.session.is_some() {
        return Err("open in Rampant".into());
    }
    if hit.harness == Harness::OpenCode {
        return Err("delete in OpenCode".into());
    }
    Ok(())
}

/// What deleting says it moves to the Trash and deletes.
pub fn deletion_text(deletion: &HistoryDeletion) -> String {
    let files = match deletion.paths.len() {
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    match deletion.archived {
        0 => format!("Moves {files} to the Trash."),
        1 => format!("Moves {files} to the Trash and deletes the archived session that ran it."),
        n => {
            format!("Moves {files} to the Trash and deletes the {n} archived sessions that ran it.")
        }
    }
}

/// The value `by` steps from `now` in `all`, round the ends.
fn step<T: Clone + PartialEq>(all: &[T], now: &T, by: i8) -> T {
    let n = all.len() as isize;
    let at = all.iter().position(|v| v == now).unwrap_or(0) as isize;
    all[(at + isize::from(by)).rem_euclid(n) as usize].clone()
}

impl View for HistoryView {
    fn title(&self, _: &Ctx) -> String {
        "History".to_owned()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.only {
            self.only = false;
            self.arrange(ctx, false);
            self.list.status = Some("1 session · type to search every one".into());
            self.follow(out);
            return;
        }
        self.ask(ctx, out);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let (list, preview) = self.areas(area);
        self.list.render(theme, list, buf, None);
        if let Some(side) = preview {
            let block = Block::new()
                .borders(Borders::LEFT)
                .border_style(theme.border());
            let inner = block.inner(side);
            block.render(side, buf);
            let inner = Rect {
                x: inner.x + 1,
                width: inner.width.saturating_sub(1),
                ..inner
            };
            self.preview_width.set(inner.width);
            if let Some(hit) = self.selected_hit() {
                let head = head_lines(self, hit, ctx);
                let h = (head.len() as u16).min(inner.height);
                Paragraph::new(head)
                    .wrap(Wrap { trim: false })
                    .render(Rect { height: h, ..inner }, buf);
                let body = Rect {
                    y: inner.y + h,
                    height: inner.height - h,
                    ..inner
                };
                let focused = ctx.focused && self.part == Part::Preview;
                self.preview.render(theme, focused, body, buf);
            }
        }
        if let Some(menu) = &self.menu {
            match menu {
                Menu::Row(p) => p.render(theme, area, buf),
                Menu::Filters(p) => p.render(theme, area, buf),
                Menu::Confirm(p) => p.render(theme, area, buf),
            }
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        if self.menu.is_some() {
            return None;
        }
        let (list, preview) = self.areas(area);
        match self.part {
            Part::List => Some(self.list.cursor(list)),
            Part::Preview => self.preview.cursor(preview?),
        }
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if self.menu.is_some() {
            self.menu_key(ctx, key, out);
            return true;
        }
        match self.part {
            Part::List => self.list_key(ctx, key, out),
            Part::Preview => {
                let p = key.pressed;
                let width = self.preview_width.get();
                if self.preview.key(ctx.theme, width, key, out) {
                    return true;
                }
                if is(p, "tab") || is(p, "shift-tab") || is(p, "escape") {
                    self.part = Part::List;
                    return true;
                }
                if is(p, "enter") {
                    self.continue_selected(out);
                    return true;
                }
                // Typing goes back to the query.
                if p.typed.is_some() && !p.key.ctrl && !p.key.alt {
                    self.part = Part::List;
                    return self.list_key(ctx, key, out);
                }
                self.list_key(ctx, key, out)
            }
        }
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        self.part = Part::List;
        self.list.paste(text);
        self.ask(ctx, out);
        true
    }

    fn command(&mut self, _: &Ctx, cmd: Cmd, _: &mut Out) -> bool {
        if cmd == Cmd::Find && self.preview.key.is_some() {
            self.part = Part::Preview;
            self.preview.finding = Some(preview::Finding {
                typing: true,
                ..preview::Finding::default()
            });
            return true;
        }
        false
    }

    fn poll(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        if self.refresh_at.is_some_and(|at| ctx.now >= at) && self.waiting.is_none() {
            self.refresh_at = None;
            // The same question again: the rows keep their places.
            let question = self.question(ctx);
            if self.shown.as_ref() == Some(&question) {
                out.fetch(FetchReq::BrowseHistory {
                    query: question.query.clone(),
                    filter: question.filter.clone(),
                    after: None,
                    limit: PAGE.max(self.hits.len() as u32),
                    order: question.order,
                });
                self.waiting = Some((question, false));
            }
        }
        false
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        match req {
            FetchReq::BrowseHistory { .. } => {
                if let Some((question, more)) = self.waiting.take() {
                    self.asked = Some((id, question, more));
                }
            }
            FetchReq::HistoryDeletion { .. } => {
                if let Some(d) = self.deleting.as_mut().filter(|d| d.waiting) {
                    d.waiting = false;
                    d.asked = Some(id);
                }
            }
            _ => self.preview.fetch_sent(id, req),
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.preview.fetched(id, body) {
            return;
        }
        if let Some(d) = self.deleting.as_mut().filter(|d| d.asked == Some(id)) {
            d.asked = None;
            match body {
                Ok(FetchBody::HistoryDeletion { deletion }) => match &deletion.refused {
                    Some(why) => {
                        out.message(Tone::Plain, format!("It can't be deleted now: {why}"));
                        self.deleting = None;
                    }
                    None => {
                        let text = deletion_text(deletion);
                        d.deletion = Some(deletion.clone());
                        self.menu = Some(Menu::Confirm(Popup::new(
                            text,
                            vec![
                                PopEntry::new("Move to Trash", Confirm::Delete),
                                PopEntry::new("Cancel", Confirm::Cancel),
                            ],
                        )));
                    }
                },
                Err(e) => {
                    out.message(Tone::Bad, format!("Can't delete it: {}", fetch_error(e)));
                    self.deleting = None;
                }
                Ok(_) => self.deleting = None,
            }
            return;
        }
        let Some((_, question, more)) = self.asked.take_if(|(asked, ..)| *asked == id) else {
            return;
        };
        match body {
            Ok(FetchBody::BrowseHistory {
                hits,
                next,
                indexing,
            }) => {
                self.error = None;
                let same = self.shown.as_ref() == Some(&question);
                if more {
                    self.hits.extend(hits.iter().cloned());
                } else {
                    self.hits = hits.clone();
                }
                self.next = *next;
                self.indexing = *indexing;
                self.shown = Some(question);
                self.arrange(ctx, more || same);
                self.refresh_at = indexing.then(|| ctx.now + REFRESH);
                self.follow(out);
            }
            Err(FetchError::Superseded {}) => {}
            Err(e) => {
                self.error = Some(fetch_error(e));
                if !more {
                    self.hits.clear();
                    self.shown = Some(question);
                    self.arrange(ctx, false);
                    self.preview.clear();
                } else {
                    self.list.status = Some(format!(
                        "Can't list more: {}",
                        self.error.clone().unwrap_or_default()
                    ));
                }
            }
            Ok(_) => {}
        }
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((_, sent)) = self.sent.take_if(|(sent, _)| *sent == id) else {
            return;
        };
        match (sent, result) {
            (Sent::Open(shows, found), ActResult::Done { created, .. }) => {
                let session = match created {
                    Some(Created::Session { session }) => Some(*session),
                    _ => shows,
                };
                if let Some(session) = session {
                    out.ui(Ui::Select(Item::Session(session)));
                    if let Some(found) = found {
                        out.ui(Ui::Seek(found));
                    }
                }
            }
            (Sent::Deleted(harness, native_id), ActResult::Done { .. }) => {
                out.message(Tone::Good, "Moved to the Trash");
                self.forget(ctx, harness, &native_id, out);
            }
            (_, ActResult::Rejected { reason }) => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, why);
            }
        }
    }
}

/// The lines over the preview: the session's title, where it ran, what it
/// holds and what the query found missing.
fn head_lines(view: &HistoryView, hit: &HistoryHit, ctx: &Ctx) -> Vec<Line<'static>> {
    let theme = ctx.theme;
    let title = match hit.title.trim() {
        "" => UNTITLED.to_owned(),
        t => t.to_owned(),
    };
    let mut lines = vec![Line::from(Span::styled(title, theme.strong()))];
    let mut about = vec![hit.harness.display_name().to_owned()];
    about.extend(hit.cwd.as_deref().map(|c| view.place(c)));
    about.push(rampant_view::fmt::clock(hit.last_ms, now_ms()));
    lines.push(Line::from(Span::styled(about.join(" · "), theme.muted())));
    if let Some(counts) = hit.counts {
        lines.push(Line::from(Span::styled(
            format!(
                "{} prompts · {} replies · {} tool calls",
                counts.prompts, counts.replies, counts.tool_calls
            ),
            theme.faint(),
        )));
    }
    if !hit.missing.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("Doesn't have: {}", hit.missing.join(" ")),
            theme.faint(),
        )));
    }
    let keys = "↵ continue · ⌃O actions · ⌃T filters · Tab read";
    lines.push(Line::from(Span::styled(keys, theme.faint())));
    lines.push(Line::default());
    lines
}
