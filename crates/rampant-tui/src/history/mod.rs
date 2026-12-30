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
//! Every connected server's sessions are listed too, merged in by age or
//! by how well they match ([`sources`]); what is done to one of a
//! server's is done there.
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
mod sources;
#[cfg(test)]
pub(crate) mod tests;

use std::time::{Duration, Instant};

use chrono::Local;
use rampant_client::host::{HostId, Hosted};
use rampant_keymap::Cmd;
use rampant_model::{ActionId, Harness, SessionId, UNTITLED};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, HistoryDeletion,
    HistoryFilter, HistoryHit, HistoryOrder, WorktreeRef,
};
use rampant_view::history::filter::{self, Filters, Group, Kind, Place, Status, When};
use rampant_view::intent::FoundMessage;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};

use self::popup::{Entry as PopEntry, Picked, Popup};
use self::preview::Preview;
use self::sources::Source;
use crate::app::Effect;
use crate::keys::is;
use crate::pickers::history::{Continue, continuation};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::pickers::path::fetch_error;
use crate::pickers::project::{ago, now_ms};
use crate::remote::ServerId;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use rampant_view::history::merge::{self, Pages};

/// Sessions asked for per page.
pub const PAGE: u32 = 50;
/// How close to the list's end the selection asks for the next page.
const AHEAD: usize = 15;
/// How often History asks again while the index is being built.
const REFRESH: Duration = Duration::from_secs(2);

/// What a page was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Question {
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

/// What can be done for a session whose directory is gone, as the
/// desktop app offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MissingAct {
    /// Looks among the project's removed worktrees for its snapshot.
    Recover(rampant_protocol::ProjectId),
    /// Continues it in another worktree's directory.
    ResumeIn(String),
}

/// The menu open over the page.
enum Menu {
    Row(Popup<RowAct>),
    Filters(Popup<FilterAct>),
    Confirm(Popup<Confirm>),
    Missing(Popup<MissingAct>),
}

/// A session being deleted.
struct Deleting {
    /// The machine it is on, as its source.
    src: usize,
    hit: HistoryHit,
    /// Asking what deleting would do: waiting for the fetch's ID, then
    /// its answer.
    waiting: bool,
    asked: Option<FetchId>,
    deletion: Option<HistoryDeletion>,
}

/// What an action sent is for.
enum Sent {
    /// Shows the session once done, on the server it went to, at the
    /// message found, if any.
    Open(Option<ServerId>, Option<SessionId>, Option<FoundMessage>),
    /// Drops the deleted session from the list of its source's.
    Deleted(usize, Harness, String),
}

pub struct HistoryView {
    pub list: FuzzyList<usize>,
    /// Every machine's rows, merged, and the source of each.
    pub hits: Vec<HistoryHit>,
    from: Vec<usize>,
    sources: Vec<Source>,
    pub filters: Filters,
    /// How rows group without a query: by day or by project.
    pub group: Group,
    profile: Option<String>,
    home: Option<String>,
    /// The query whose rows show.
    shown: Option<String>,
    pub preview: Preview,
    /// The source of the session the preview shows.
    preview_src: usize,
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
            from: Vec::new(),
            sources: vec![Source::local()],
            shown: None,
            preview: Preview::default(),
            preview_src: 0,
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
        view.sources[0].hits = vec![hit.clone()];
        view.hits = vec![hit];
        view.from = vec![0];
        view.only = true;
        view
    }

    /// What source `src` is asked, its filter made of its own projects;
    /// `None` when the filters leave it out.
    fn question(&self, ctx: &Ctx, src: usize) -> Option<Question> {
        let source = &self.sources[src];
        if !self.filters.takes(&source.host()) {
            return None;
        }
        let model = sources::model(ctx, source.server.as_ref())?;
        let query = self.list.query().to_owned();
        let mut filter = self.filters.request(model, Local::now());
        filter.profile = match &source.server {
            None => self.profile.clone(),
            Some(id) => (ctx.hosts.get(id))
                .and_then(|s| s.sync.workspace())
                .and_then(|w| w.profile.clone()),
        }
        .filter(|_| !self.everywhere);
        let order = match searches(&query) {
            true => HistoryOrder::Best,
            false => HistoryOrder::Newest,
        };
        Some(Question {
            query,
            filter,
            order,
        })
    }

    /// Asks every machine for the first page of what the query and
    /// filters say.
    fn ask(&mut self, ctx: &Ctx, out: &mut Out) {
        sources::refresh(&mut self.sources, ctx);
        for src in 0..self.sources.len() {
            let question = self.question(ctx, src);
            let source = &mut self.sources[src];
            source.asked = None;
            let Some(question) = question else {
                // Left out: its rows go.
                (source.waiting, source.shown, source.next) = (None, None, None);
                source.hits.clear();
                source.error = None;
                continue;
            };
            let req = FetchReq::BrowseHistory {
                query: question.query.clone(),
                filter: question.filter.clone(),
                after: None,
                limit: PAGE,
                order: question.order,
            };
            sources::fetch(source.server.as_ref(), req, out);
            source.waiting = Some((question, false));
        }
        self.refresh_at = None;
        self.list.status = Some("Searching…".into());
    }

    /// Asks the machines with more for their next page if the selection
    /// is near the end.
    fn ask_more(&mut self, out: &mut Out) {
        if self.sources.iter().any(Source::busy) {
            return;
        }
        let at = self.selected_place().unwrap_or(0);
        if at + AHEAD < self.list.len() {
            return;
        }
        for source in &mut self.sources {
            let (Some(next), Some(shown)) = (source.next, &source.shown) else {
                continue;
            };
            let req = FetchReq::BrowseHistory {
                query: shown.query.clone(),
                filter: shown.filter.clone(),
                after: Some(next),
                limit: PAGE,
                order: shown.order,
            };
            source.waiting = Some((shown.clone(), true));
            sources::fetch(source.server.as_ref(), req, out);
        }
    }

    /// The source of the row at `at` of the list's values.
    fn source_of(&self, at: usize) -> usize {
        self.from.get(at).copied().unwrap_or(0)
    }

    /// The server of the selected row, `None` for this machine's.
    fn selected_server(&self) -> Option<ServerId> {
        let at = *self.list.selected()?;
        self.sources[self.source_of(at)].server.clone()
    }

    /// Puts every machine's rows in one order.
    fn merge(&mut self) {
        let best = self.shown.as_deref().is_some_and(searches);
        let pages: Vec<Pages> = (self.sources.iter())
            .map(|s| Pages {
                rows: &s.hits,
                holds: s.next.is_some(),
            })
            .collect();
        let order = merge::merged(&pages, best);
        self.hits = (order.iter())
            .map(|&(src, row)| self.sources[src].hits[row].clone())
            .collect();
        self.from = order.into_iter().map(|(src, _)| src).collect();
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
        match self.shown.as_deref().is_some_and(searches) {
            true => Group::Best,
            false => self.group,
        }
    }

    /// Lists the hits, arranged, keeping the selection on its session.
    fn arrange(&mut self, ctx: &Ctx, keep: bool) {
        let now = now_ms();
        let hosted: Vec<Hosted<HistoryHit>> = (self.hits.iter().zip(&self.from))
            .map(|(h, &src)| Hosted::new(self.sources[src].host(), h.clone()))
            .collect();
        let several = self.sources.len() > 1;
        let named = |host: &HostId| {
            let source = self.sources.iter().find(|s| s.host() == *host);
            source
                .filter(|_| several && !host.is_local())
                .map(|s| s.name.as_str())
        };
        let groups = filter::arrange(
            &hosted,
            self.grouping(),
            &self.filters.place,
            |host| {
                let model = sources::model_of(ctx, host).unwrap_or(ctx.sidebar);
                (model, named(host))
            },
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
                let server = (self.sources[self.from[at]].server.as_ref())
                    .map(|_| &self.sources[self.from[at]].name);
                if self.grouping() != Group::Project {
                    detail.extend(hit.cwd.as_deref().map(|c| match server {
                        Some(name) => format!("{c} on {name}"),
                        None => self.place(c),
                    }));
                } else if let Some(name) = server {
                    detail.push(format!("on {name}"));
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
        let was = (self.list.selected().copied()).and_then(|at| {
            let h = self.hits.get(at)?;
            Some((self.source_of(at), h.harness, h.native_id.clone()))
        });
        self.list.set_entries(entries);
        if keep && let Some((src, harness, id)) = was {
            let (hits, from) = (&self.hits, &self.from);
            self.list.select_where(|at| {
                from[*at] == src && hits[*at].harness == harness && hits[*at].native_id == id
            });
        }
        let error = self.sources.iter().find_map(|s| {
            let e = s.error.as_ref()?;
            Some(match &s.server {
                Some(_) => format!("{}: {e}", s.name),
                None => e.clone(),
            })
        });
        self.list.empty = match &error {
            Some(e) => format!("Can't list past sessions: {e}"),
            None if self.filters.count() > 0 => "No past session matches these filters".into(),
            None => "No past session matches".into(),
        };
        let n = self.hits.len();
        let more = self.sources.iter().any(|s| s.next.is_some());
        let mut status = match (n, more) {
            (1, _) => "1 session".to_owned(),
            (n, false) => format!("{n} sessions"),
            (n, true) => format!("{n}+ sessions"),
        };
        let filters = self.filters.count();
        if filters > 0 {
            status.push_str(&format!(" · {filters} filters on"));
        }
        if self.sources.iter().any(|s| s.indexing) {
            status.push_str(" · still reading the history, older ones may be missing");
        }
        // A server whose rows didn't come says so, the others' showing.
        let failed: Vec<&str> = (self.sources.iter())
            .filter(|s| s.server.is_some() && s.error.is_some())
            .map(|s| s.name.as_str())
            .collect();
        if !failed.is_empty() && n > 0 {
            status.push_str(&format!(" · {} didn't answer", failed.join(", ")));
        }
        self.list.status = Some(status);
    }

    /// Shows the selected session's conversation.
    fn follow(&mut self, out: &mut Out) {
        let at = self.list.selected().copied();
        match self.selected_hit().cloned() {
            Some(hit) => {
                self.preview_src = self.source_of(at.unwrap_or(0));
                let mut inner = Out::default();
                self.preview.show(&hit, &mut inner);
                self.pass_preview(inner, out);
            }
            None => self.preview.clear(),
        }
        self.ask_more(out);
    }

    /// Passes on what the preview asked, its fetches sent to the machine
    /// of the session it shows.
    fn pass_preview(&self, inner: Out, out: &mut Out) {
        let server = self
            .sources
            .get(self.preview_src)
            .and_then(|s| s.server.as_ref());
        sources::pass(server, inner, out);
    }

    /// Shows `session`, on `server` or here.
    fn show_session(
        server: Option<ServerId>,
        session: SessionId,
        found: Option<FoundMessage>,
        out: &mut Out,
    ) {
        match server {
            Some(server) => out.ui(Ui::Remote(crate::remote::Request::Open(
                server,
                Item::Session(session),
            ))),
            None => {
                out.ui(Ui::Select(Item::Session(session)));
                if let Some(found) = found {
                    out.ui(Ui::Seek(found));
                }
            }
        }
    }

    /// What can be done for this machine's session `hit`, whose directory
    /// is gone: look for its worktree's snapshot among a project's removed
    /// ones, or, for Codex, which resumes anywhere, continue it in another
    /// worktree.
    fn missing_menu(ctx: &Ctx, hit: &HistoryHit) -> Popup<MissingAct> {
        let model = ctx.sidebar;
        let mut entries: Vec<PopEntry<MissingAct>> = (model.projects.iter())
            .filter(|p| p.no_git().is_none())
            .map(|p| {
                let label = format!("Find snapshots in {}…", p.name);
                PopEntry::new(label, MissingAct::Recover(p.id.clone()))
            })
            .collect();
        if hit.harness == Harness::Codex {
            for p in &model.projects {
                for w in &p.worktrees {
                    let label = format!("Continue in {} › {}", p.name, w.label);
                    entries.push(PopEntry::new(label, MissingAct::ResumeIn(w.path.clone())));
                }
            }
        }
        if entries.is_empty() {
            entries.push(
                PopEntry::new("Find snapshots in…", MissingAct::ResumeIn(String::new()))
                    .disabled(Some("no git project here".into())),
            );
        }
        Popup::new(
            "Working directory unavailable. Restore it and press Enter to retry.",
            entries,
        )
    }

    fn missing_act(&mut self, act: MissingAct, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        match act {
            MissingAct::Recover(project) => {
                let work = crate::worktree::Do::Removed(project);
                out.ui(Ui::Shell(crate::shell::Pick::Work(Box::new(work))));
            }
            MissingAct::ResumeIn(path) => {
                if self.sent.is_some() || path.is_empty() {
                    return;
                }
                let found = FoundMessage::of(&hit).map(|f| (*f).clone());
                let id = out.act(new_session(path, hit.harness, hit.native_id, false));
                self.sent = Some((id, Sent::Open(None, None, found)));
                out.message(Tone::Busy, "Starting…");
            }
        }
    }

    /// Continues the selected session.
    fn continue_selected(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if self.sent.is_some() {
            return;
        }
        let found = FoundMessage::of(&hit).map(|f| (*f).clone());
        let server = self.selected_server();
        match continuation(&hit) {
            Err(why) => out.message(Tone::Plain, why),
            Ok(Continue::Show(session)) => Self::show_session(server, session, found, out),
            Ok(Continue::Restore(session)) => {
                let id = sources::act(server.as_ref(), Action::Restore { session }, out);
                self.sent = Some((id, Sent::Open(server, Some(session), found)));
                out.message(Tone::Busy, "Restoring…");
            }
            Ok(Continue::Resume {
                harness,
                native_id,
                cwd,
            }) => {
                // A server's directory is the server's to find.
                if server.is_none() && !std::path::Path::new(&cwd).is_dir() {
                    self.menu = Some(Menu::Missing(Self::missing_menu(ctx, &hit)));
                    return;
                }
                let action = new_session(cwd, harness, native_id, false);
                let id = sources::act(server.as_ref(), action, out);
                self.sent = Some((id, Sent::Open(server, None, found)));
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
        let server = self.selected_server();
        if server.is_none() && !std::path::Path::new(&cwd).is_dir() {
            return out.message(Tone::Plain, "The directory this session ran in is gone.");
        }
        let action = new_session(cwd, hit.harness, hit.native_id.clone(), true);
        let id = sources::act(server.as_ref(), action, out);
        self.sent = Some((id, Sent::Open(server, None, None)));
        out.message(Tone::Busy, "Starting…");
    }

    /// The listed worktree `hit`, of `server`'s or this machine's, ran in.
    fn worktree(ctx: &Ctx, server: Option<&ServerId>, hit: &HistoryHit) -> Option<WorktreeRef> {
        let cwd = hit.cwd.as_deref()?;
        let model = sources::model(ctx, server)?;
        let (w, ..) = rampant_view::sidebar::model::worktree_holding(model, cwd)?;
        Some(w)
    }

    fn row_menu(&self, ctx: &Ctx, hit: &HistoryHit) -> Popup<RowAct> {
        let server = self.selected_server();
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
            PopEntry::new("Open worktree", RowAct::OpenWorktree).disabled(no(
                Self::worktree(ctx, server.as_ref(), hit).is_some(),
                "not listed",
            )),
            PopEntry::new("Copy session link", RowAct::CopyLink).disabled(match &server {
                Some(_) => Some("on a server".into()),
                None => no(
                    hit.session.or(hit.archived).is_some(),
                    "Rampant didn't run it",
                ),
            }),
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
        let server = self.selected_server();
        match act {
            RowAct::Continue => self.continue_selected(ctx, out),
            RowAct::Fork => self.fork_selected(out),
            RowAct::Read => {
                if let Some(session) = hit.archived {
                    let view: Box<dyn View> = Box::new(archive::ArchiveView::new(session));
                    let view: Box<dyn View> = match server {
                        Some(server) => Box::new(crate::remote::OnServer::new(server, view)),
                        None => view,
                    };
                    out.ui(Ui::Open(view));
                    out.ui(Ui::FocusMain);
                }
            }
            RowAct::OpenWorktree => {
                if let Some(w) = Self::worktree(ctx, server.as_ref(), &hit) {
                    out.ui(match server {
                        Some(server) => {
                            Ui::Remote(crate::remote::Request::Open(server, Item::Worktree(w)))
                        }
                        None => Ui::Select(Item::Worktree(w)),
                    });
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
        let src = self.source_of(self.list.selected().copied().unwrap_or(0));
        let req = FetchReq::HistoryDeletion {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
        };
        sources::fetch(self.sources[src].server.as_ref(), req, out);
        self.deleting = Some(Deleting {
            src,
            hit,
            waiting: true,
            asked: None,
            deletion: None,
        });
    }

    fn confirm_delete(&mut self, out: &mut Out) {
        let Some(Deleting {
            src,
            hit,
            deletion: Some(deletion),
            ..
        }) = self.deleting.take()
        else {
            return;
        };
        let action = Action::DeleteHistory {
            harness: hit.harness,
            native_id: hit.native_id.clone(),
            paths: deletion.paths,
            archived: deletion.archived,
        };
        let id = sources::act(self.sources[src].server.as_ref(), action, out);
        self.sent = Some((id, Sent::Deleted(src, hit.harness, hit.native_id)));
    }

    /// Drops the session from the list, selecting the row after it.
    fn forget(&mut self, ctx: &Ctx, src: usize, harness: Harness, native_id: &str, out: &mut Out) {
        let place = self.selected_place();
        if let Some(source) = self.sources.get_mut(src) {
            (source.hits).retain(|h| !(h.harness == harness && h.native_id == native_id));
        }
        self.merge();
        self.arrange(ctx, false);
        if let Some(place) = place {
            self.list
                .step(place.min(self.list.len().saturating_sub(1)) as isize);
        }
        self.follow(out);
    }

    /// `name`, of a server's if `host` is one, when several are listed.
    fn on_machine(&self, name: String, host: &HostId) -> String {
        let source = self.sources.iter().find(|s| s.host() == *host);
        let machine = source
            .filter(|s| s.server.is_some())
            .map(|s| s.name.as_str());
        filter::on(name, machine)
    }

    fn filters_menu(&self, ctx: &Ctx) -> Popup<FilterAct> {
        let f = &self.filters;
        let harness = f.harness.map_or("Any agent", |h| h.display_name());
        let place = match &f.place {
            Place::Any => "Anywhere".to_owned(),
            Place::Project(p) => {
                let model = sources::model_of(ctx, &p.host);
                let name = (model.and_then(|m| crate::sidebar::project(m, &p.value)))
                    .map_or_else(|| "A project".to_owned(), |p| p.name.clone());
                self.on_machine(name, &p.host)
            }
            Place::Worktree(w) => {
                let model = sources::model_of(ctx, &w.host).unwrap_or(ctx.sidebar);
                self.on_machine(filter::worktree_name(model, &w.value), &w.host)
            }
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
                for source in &self.sources {
                    let host = source.host();
                    let Some(model) = sources::model(ctx, source.server.as_ref()) else {
                        continue;
                    };
                    for p in &model.projects {
                        all.push(Place::Project(Hosted::new(host.clone(), p.id.clone())));
                        if p.worktrees.len() > 1 {
                            all.extend(p.worktrees.iter().map(|w| {
                                Place::Worktree(Hosted::new(
                                    host.clone(),
                                    WorktreeRef {
                                        project: p.id.clone(),
                                        path: w.path.clone(),
                                    },
                                ))
                            }));
                        }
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
            Menu::Missing(popup) => match popup.key(key) {
                Picked::Close => self.menu = None,
                Picked::Act(act, _) => {
                    self.menu = None;
                    self.missing_act(act, out);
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
            Outcome::Chose => self.continue_selected(ctx, out),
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

impl HistoryView {
    /// A fetch to source `src`'s machine went as `id`.
    fn sent_from(&mut self, src: usize, id: FetchId, req: &FetchReq) {
        match req {
            FetchReq::BrowseHistory { .. } => {
                if let Some(source) = self.sources.get_mut(src)
                    && let Some((question, more)) = source.waiting.take()
                {
                    source.asked = Some((id, question, more));
                }
            }
            FetchReq::HistoryDeletion { .. } => {
                if let Some(d) = self.deleting.as_mut().filter(|d| d.waiting && d.src == src) {
                    d.waiting = false;
                    d.asked = Some(id);
                }
            }
            _ if self.preview_src == src => self.preview.fetch_sent(id, req),
            _ => {}
        }
    }

    /// The answer to `id`, a fetch of source `src`'s machine.
    fn answered(
        &mut self,
        ctx: &Ctx,
        src: usize,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.preview_src == src && self.preview.fetched(id, body) {
            return;
        }
        if let Some(d) = (self.deleting.as_mut()).filter(|d| d.src == src && d.asked == Some(id)) {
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
        let Some(source) = self.sources.get_mut(src) else {
            return;
        };
        let Some((_, question, more)) = source.asked.take_if(|(asked, ..)| *asked == id) else {
            return;
        };
        match body {
            Ok(FetchBody::BrowseHistory {
                hits,
                next,
                indexing,
            }) => {
                source.error = None;
                let same = source.shown.as_ref() == Some(&question);
                if more {
                    source.hits.extend(hits.iter().cloned());
                } else {
                    source.hits = hits.clone();
                }
                source.next = *next;
                source.indexing = *indexing;
                self.shown = Some(question.query.clone());
                source.shown = Some(question);
                if *indexing {
                    self.refresh_at = Some(ctx.now + REFRESH);
                }
                self.merge();
                self.arrange(ctx, more || same || src > 0);
                self.follow(out);
            }
            Err(FetchError::Superseded {}) => {}
            Err(e) => {
                source.error = Some(fetch_error(e));
                if !more {
                    source.hits.clear();
                    source.next = None;
                    self.shown = Some(question.query.clone());
                    source.shown = Some(question);
                    self.merge();
                    self.arrange(ctx, src > 0);
                    if self.hits.is_empty() {
                        self.preview.clear();
                    }
                } else {
                    let why = source.error.clone().unwrap_or_default();
                    self.list.status = Some(format!("Can't list more: {why}"));
                }
            }
            Ok(_) => {}
        }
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
    fn shown(&self) -> Option<crate::shell::last_place::Shown> {
        Some(crate::shell::last_place::Shown::History)
    }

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
                Menu::Missing(p) => p.render(theme, area, buf),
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
                let mut inner = Out::default();
                let took = self.preview.key(ctx.theme, width, key, &mut inner);
                self.pass_preview(inner, out);
                if took {
                    return true;
                }
                if is(p, "tab") || is(p, "shift-tab") || is(p, "escape") {
                    self.part = Part::List;
                    return true;
                }
                if is(p, "enter") {
                    self.continue_selected(ctx, out);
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
        if self.refresh_at.is_some_and(|at| ctx.now >= at) {
            self.refresh_at = None;
            // The same question again of those still reading their
            // history: the rows keep their places.
            for src in 0..self.sources.len() {
                let question = self.question(ctx, src);
                let source = &mut self.sources[src];
                if !source.indexing || source.busy() || source.shown != question {
                    continue;
                }
                let Some(question) = question else {
                    continue;
                };
                let req = FetchReq::BrowseHistory {
                    query: question.query.clone(),
                    filter: question.filter.clone(),
                    after: None,
                    limit: PAGE.max(source.hits.len() as u32),
                    order: question.order,
                };
                sources::fetch(source.server.as_ref(), req, out);
                source.waiting = Some((question, false));
            }
        }
        false
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        self.sent_from(0, id, req);
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        self.answered(ctx, 0, id, body, out);
    }

    fn server_news(&mut self, ctx: &Ctx, news: &crate::remote::News, out: &mut Out) {
        use crate::remote::on_server::What;
        let Some(src) = (self.sources.iter()).position(|s| s.server.as_ref() == Some(&news.server))
        else {
            return;
        };
        match &news.what {
            What::Sent(id, req) => self.sent_from(src, *id, req),
            What::Fetched(id, body) => self.answered(ctx, src, *id, body, out),
            What::Changed(_) => {}
        }
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((_, sent)) = self.sent.take_if(|(sent, _)| *sent == id) else {
            return;
        };
        match (sent, result) {
            (Sent::Open(server, shows, found), ActResult::Done { created, .. }) => {
                let session = match created {
                    Some(Created::Session { session }) => Some(*session),
                    _ => shows,
                };
                if let Some(session) = session {
                    Self::show_session(server, session, found, out);
                }
            }
            (Sent::Deleted(src, harness, native_id), ActResult::Done { .. }) => {
                out.message(Tone::Good, "Moved to the Trash");
                self.forget(ctx, src, harness, &native_id, out);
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
