//! Carrying a session on elsewhere, as the desktop app's menus do: fork it
//! (`ForkSession`), hand it over to another agent (`HandOver`, from a menu
//! of the harnesses), or move it to another worktree, a new one by the
//! name typed or one that exists (`MoveSession`, from a picker that asks
//! `MoveOptions`), and call off a move that waits for its turn to end.

use rampant_model::{Harness, SessionId};
use rampant_protocol::{
    CheckoutBranch, FetchBody, FetchError, FetchId, FetchReq, MoveOptions, MoveTarget,
    SessionStatus, WorktreeOpState,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::invalid_name;
use crate::app::App;
use crate::keys::is;
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::shell::Pick;
use crate::shell::menu::{Entry as MenuEntry, Menu};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};
use crate::worktree::{Do, fetch_error};

/// Why the session can't be forked now, if it can't.
pub fn fork_blocked(app: &App, session: SessionId) -> Option<&'static str> {
    let Some(a) = app.sidebar.model.agent(session) else {
        return Some("The session is archived.");
    };
    if !app.sync.state().can_act() {
        return Some("rampantd isn't connected.");
    }
    if a.archived() {
        return Some("The session is archived.");
    }
    if a.status == (SessionStatus::New {}) && !a.titled {
        return Some("nothing to fork yet");
    }
    if matches!(
        a.status,
        SessionStatus::Working {} | SessionStatus::Blocked {}
    ) {
        return Some("Available when the agent is idle.");
    }
    None
}

/// Why the session can't be handed over to `to`, if it can't.
pub fn handover_blocked(app: &App, session: SessionId, to: Harness) -> Option<String> {
    let a = app.sidebar.model.agent(session)?;
    if a.status == (SessionStatus::New {}) && !a.titled {
        return Some("nothing to carry yet".into());
    }
    if a.open_request.is_some() || a.status == (SessionStatus::Blocked {}) {
        return Some("waiting for you".into());
    }
    if a.status == (SessionStatus::Working {}) {
        return Some("turn running".into());
    }
    let availability = rampant_view::chat::harness::availability(&app.sidebar.model.harnesses, to);
    rampant_view::chat::harness::unavailable(to, &availability).map(|(why, _)| why)
}

/// The harnesses to hand `session` over to.
pub fn handover_menu(app: &App, session: SessionId) -> Option<Menu> {
    let own = app.sidebar.model.agent(session)?.harness;
    let order =
        (app.sync.workspace().and_then(|w| w.config.as_ref())).and_then(|c| c.agent_order.clone());
    let offered = order.unwrap_or_else(|| Harness::ALL.to_vec());
    let entries = (offered.into_iter())
        .filter(|h| *h != own)
        .map(|h| MenuEntry {
            label: h.display_name().to_owned(),
            disabled: handover_blocked(app, session, h),
            pick: Pick::Work(Box::new(Do::HandOver(session, h))),
        })
        .collect();
    Some(Menu::new("Continue in…", entries))
}

/// Why the session can't move now, if it can't.
pub fn move_blocked(app: &App, session: SessionId) -> Option<String> {
    let a = app.sidebar.model.agent(session)?;
    if a.side_chat_of.is_some() {
        return Some("A side chat moves with its chat.".into());
    }
    if let Some(op) = app.sidebar.model.move_of(session) {
        return Some(match op.stopped() {
            true => "its last move failed".into(),
            false => "moving".into(),
        });
    }
    if app.sidebar.model.setup_of(session).is_some() {
        return Some("its worktree is being set up".into());
    }
    if !a.harness.caps().moves {
        return Some(format!(
            "{} can't continue in another directory",
            a.harness.display_name()
        ));
    }
    let Some(project) = &a.project else {
        return Some("it isn't in a project".into());
    };
    let git = (app.sidebar.model.projects.iter())
        .any(|p| p.id == *project && p.kind == rampant_protocol::ProjectKind::Git);
    if !git {
        return Some("the project has no git".into());
    }
    None
}

/// `MoveToWorktree`: the move picker, or calling off a move that waits.
pub fn move_command(app: &mut App, session: SessionId, out: &mut Out) {
    if let Some(op) = app.sidebar.model.move_of(session)
        && op.state == (WorktreeOpState::Waiting {})
    {
        return crate::worktree::run(app, Do::CancelMove(session), out);
    }
    if let Some(why) = move_blocked(app, session) {
        let why = why.trim_end_matches('.');
        return out.message(Tone::Plain, format!("The session can't move now: {why}."));
    }
    let Some(a) = app.sidebar.model.agent(session) else {
        return;
    };
    let project = a.project.clone().expect("checked");
    let here = a.worktree.as_ref().map(|w| w.path.clone());
    let title = a.titled.then(|| a.title.clone());
    let worktrees: Vec<(String, String, bool)> = (app.sidebar.model.projects.iter())
        .filter(|p| p.id == project)
        .flat_map(|p| p.worktrees.iter())
        .map(|w| (w.path.clone(), w.label.clone(), w.main))
        .collect();
    let main = here
        .as_ref()
        .is_some_and(|h| worktrees.iter().any(|(p, _, m)| p == h && *m));
    let picker = Moving::new(session, project, here, title, worktrees, main, out);
    out.ui(Ui::Overlay(Box::new(picker)));
}

/// What a row of the move picker does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    New(String),
    Worktree(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Options,
    Branches,
}

/// Where to move a session.
pub struct Moving {
    session: SessionId,
    pub list: FuzzyList<To>,
    here: Option<String>,
    worktrees: Vec<(String, String, bool)>,
    options: Option<Result<MoveOptions, String>>,
    branches: Vec<CheckoutBranch>,
    pub bring: bool,
    asking: Vec<(FetchReq, Ask)>,
    asked: Vec<(FetchId, Ask)>,
}

/// A name for the new worktree from the session's title: free among
/// branches and worktrees, with `-2`, `-3` after it when taken.
pub fn suggest(title: Option<&str>, taken: impl Fn(&str) -> bool) -> String {
    let base = title
        .and_then(rampant_worktree::naming::fallback)
        .unwrap_or_else(|| "new-worktree".to_owned());
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .expect("some number is free")
}

impl Moving {
    fn new(
        session: SessionId,
        project: rampant_protocol::ProjectId,
        here: Option<String>,
        title: Option<String>,
        worktrees: Vec<(String, String, bool)>,
        main: bool,
        out: &mut Out,
    ) -> Self {
        let list = FuzzyList::new("› ", "a worktree, or a new branch name").filter(Filter::AsGiven);
        let mut picker = Self {
            session,
            list,
            here,
            worktrees,
            options: None,
            branches: Vec::new(),
            bring: false,
            asking: Vec::new(),
            asked: Vec::new(),
        };
        if main {
            let taken = |name: &str| {
                (picker.worktrees.iter()).any(|(_, l, _)| l.eq_ignore_ascii_case(name))
            };
            let name = suggest(title.as_deref(), taken);
            picker.list.set_query(name);
        }
        let reqs = [
            (FetchReq::MoveOptions { session }, Ask::Options),
            (
                FetchReq::CheckoutBranches {
                    project,
                    ask_remotes: false,
                },
                Ask::Branches,
            ),
        ];
        for (req, ask) in reqs {
            picker.asking.push((req.clone(), ask));
            out.fetch(req);
        }
        picker.refill();
        picker
    }

    fn refill(&mut self) {
        let query = self.list.query().trim().to_owned();
        let mut entries = Vec::new();
        if let Some(Ok(MoveOptions {
            blocked: Some(why), ..
        })) = &self.options
        {
            self.list.empty = format!("It can't move: {why}.");
            self.list.set_entries(Vec::new());
            return;
        }
        let named = (self.worktrees.iter()).find(|(_, l, _)| *l == query);
        let base = match &self.options {
            Some(Ok(o)) => o.base.clone(),
            _ => None,
        };
        if let Some((path, label, _)) = named {
            let here = self.here.as_deref() == Some(path.as_str());
            let entry = Entry::new(To::Worktree(path.clone()), label.clone());
            entries.push(match here {
                true => entry.dim(Some("the chat is here".into())),
                false => entry,
            });
        } else if !query.is_empty() {
            let short = |b: &CheckoutBranch| {
                (b.remote.as_deref())
                    .and_then(|r| b.name.strip_prefix(r)?.strip_prefix('/'))
                    .unwrap_or(&b.name)
                    .to_owned()
            };
            let branch = (self.branches.iter()).any(|b| short(b).eq_ignore_ascii_case(&query));
            let entry = Entry::new(To::New(query.clone()), "New worktree");
            entries.push(if invalid_name(&query) {
                entry
                    .detail(query.clone())
                    .dim(Some("not a valid branch name".into()))
            } else if branch {
                entry
                    .detail(query.clone())
                    .dim(Some("there is a branch of that name".into()))
            } else {
                let from = base
                    .clone()
                    .map(|b| format!(" from {b}"))
                    .unwrap_or_default();
                entry.detail(format!("{query}{from}"))
            });
        }
        let typed = !query.is_empty() && named.is_none();
        let mut others: Vec<&(String, String, bool)> = (self.worktrees.iter())
            .filter(|(p, _, _)| self.here.as_deref() != Some(p.as_str()))
            .filter(|(_, l, _)| !typed || l.to_lowercase().contains(&query.to_lowercase()))
            .collect();
        others.sort_by_key(|(_, _, main)| !main);
        for (path, label, main) in others {
            if named.is_some_and(|(p, ..)| p == path) {
                continue;
            }
            let entry = Entry::new(To::Worktree(path.clone()), label.clone()).group("Worktrees");
            entries.push(match main {
                true => entry.detail("main checkout"),
                false => entry,
            });
        }
        self.list.empty = "No other worktree. Type a name for a new one.".into();
        self.list.set_entries(entries);
    }

    /// The lines under the list: the changes that come or stay, the tasks
    /// that stop.
    fn lines(&self) -> Vec<String> {
        let Some(Ok(o)) = &self.options else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        let new = matches!(self.list.selected(), Some(To::New(_)));
        if o.changed > 0 {
            let n = rampant_core::fmt::plural(
                o.changed as usize,
                "uncommitted change",
                "uncommitted changes",
            );
            let stays = match o.changed {
                1 => "stays",
                _ => "stay",
            };
            match (new, &o.changes_blocked) {
                (false, _) => lines.push(format!("⚠ {n} {stays} in {}", o.from)),
                (true, Some(why)) => lines.push(format!("⚠ {n} {stays} in {}: {why}", o.from)),
                (true, None) => {
                    let tick = if self.bring { "[x]" } else { "[ ]" };
                    let files: Vec<&str> = o
                        .files
                        .iter()
                        .map(|f| rampant_view::paths::basename(f))
                        .collect();
                    lines.push(format!("{tick} Bring {n}  {}  (Tab)", files.join(", ")));
                }
            }
        }
        if let Some(first) = o.tasks.first() {
            let n = rampant_core::fmt::plural(o.tasks.len(), "background task", "background tasks");
            lines.push(format!("⚠ Stops {n}: {first}"));
        }
        lines
    }
}

impl View for Moving {
    fn title(&self, _: &Ctx) -> String {
        "Move to".into()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let lines = self.lines();
        let foot = lines.len() as u16 + 1;
        let list = Rect {
            height: area.height.saturating_sub(foot),
            ..area
        };
        self.list.render(ctx.theme, list, buf, None);
        let waits = matches!(&self.options, Some(Ok(o)) if o.waits);
        let enter = match waits {
            true => "move when this turn ends",
            false => "move",
        };
        let mut shown: Vec<ratatui::text::Line> = (lines.into_iter())
            .map(|l| ratatui::text::Line::styled(format!(" {l}"), ctx.theme.muted()))
            .collect();
        shown.push(ratatui::text::Line::styled(
            format!(" ↑↓ choose · Enter {enter} · Esc close"),
            ctx.theme.faint(),
        ));
        let at = Rect::new(area.x, area.bottom().saturating_sub(foot), area.width, foot);
        ratatui::widgets::Widget::render(ratatui::widgets::Paragraph::new(shown), at, buf);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if is(key.pressed, "tab") {
            let offered = matches!(&self.options,
                Some(Ok(o)) if o.changed > 0 && o.changes_blocked.is_none());
            if offered {
                self.bring = !self.bring;
            }
            return true;
        }
        match self.list.key(key.pressed) {
            Outcome::Chose => {
                let Some(to) = self.list.selected_entry().filter(|e| e.dim.is_none()) else {
                    return true;
                };
                let (to, new) = match &to.value {
                    To::New(name) => (
                        MoveTarget::NewBranch {
                            name: name.clone(),
                            base: None,
                        },
                        true,
                    ),
                    To::Worktree(path) => (MoveTarget::Worktree { path: path.clone() }, false),
                };
                let offered = matches!(&self.options,
                    Some(Ok(o)) if o.changed > 0 && o.changes_blocked.is_none());
                out.ui(Ui::Close);
                let what = Do::Move {
                    session: self.session,
                    to,
                    with_changes: new && self.bring && offered,
                };
                out.ui(Ui::Shell(Pick::Work(Box::new(what))));
            }
            Outcome::Typed => self.refill(),
            Outcome::Cancel => out.ui(Ui::Close),
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.refill();
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, ask) = self.asking.remove(at);
            self.asked.push((id, ask));
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        let Some(at) = self.asked.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let (_, ask) = self.asked.remove(at);
        match (ask, body) {
            (Ask::Options, Ok(FetchBody::MoveOptions { options })) => {
                self.options = Some(Ok(options.clone()))
            }
            (Ask::Options, Err(e)) => self.options = Some(Err(fetch_error(e))),
            (Ask::Branches, Ok(FetchBody::CheckoutBranches { branches, .. })) => {
                self.branches = branches.clone()
            }
            _ => {}
        }
        self.refill();
    }
}
