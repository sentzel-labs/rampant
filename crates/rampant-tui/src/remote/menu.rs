//! A host's menu, over everything, for the row of it the sidebar's cursor
//! is on (`m`, or Enter on this machine's header, a launch or a summary):
//! connect or disconnect, try again now, update Rampant on it, its ports,
//! rename, remove, uninstall Rampant from it, add a server; cancel or
//! dismiss a launch; read and dismiss what a server did while away.
//!
//! Removing and uninstalling ask first; renaming asks for the name.

use rampant_protocol::{LaunchRequestId, WorktreeRef};
use rampant_remote::hosts::{HostId, HostStatus};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::sidebar::RowId;
use super::{Info, Request, ServerId};
use crate::app::App;
use crate::pickers::input::{Edit, Input};
use crate::pickers::list::{Entry, Filter, FuzzyList, Outcome};
use crate::views::{Ctx, Key, Out, Ui, View};

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Add,
    Reconnect(ServerId),
    Disconnect(ServerId),
    Update(ServerId),
    Ports(ServerId),
    Rename(ServerId),
    Remove(ServerId),
    Uninstall(ServerId),
    /// What a confirmation confirms.
    Do(Request),
    DoUninstall(ServerId),
    Back,
    Cancel(LaunchRequestId),
    Dismiss(LaunchRequestId),
    DismissAway(ServerId),
    /// A line to read, which does nothing.
    Read,
    /// Copies one of this machine's projects to the server.
    CopyTo(ServerId),
    /// Starts an agent on the server on this machine's worktree's files.
    UseFiles(ServerId, WorktreeRef),
    /// Brings the server's worktree back here.
    BringBack(ServerId, WorktreeRef),
}

enum Mode {
    List,
    Rename { server: ServerId, input: Input },
}

pub struct Menu {
    title: String,
    list: FuzzyList<Pick>,
    /// What it listed first, to go back to from a confirmation.
    entries: Vec<Entry<Pick>>,
    mode: Mode,
    /// The servers as they were when it opened.
    servers: Vec<Info>,
}

fn entry(pick: Pick, text: impl Into<String>) -> Entry<Pick> {
    Entry::new(pick, text)
}

impl Menu {
    pub fn for_row(app: &App, id: &RowId) -> Self {
        let servers = app.hosts.listing();
        let mut entries = Vec::new();
        let mut title = "Servers".to_owned();
        let mut status = None;
        match id {
            RowId::Launch(_, request) => {
                if let Some(t) = app.hosts.launches.get(*request) {
                    title = t.label.clone();
                    status = t.phase.detail().map(str::to_owned);
                    match t.phase.is_in_flight() {
                        true => entries.push(entry(Pick::Cancel(*request), "Cancel this launch")),
                        false => entries.push(entry(Pick::Dismiss(*request), "Dismiss")),
                    }
                }
            }
            RowId::Away(server) => {
                if let Some(s) = app.hosts.get(server) {
                    title = format!("While {} was away", s.name());
                    if let Some(away) = &s.away {
                        status = Some(away.headline.clone());
                        for line in &away.lines {
                            entries.push(entry(Pick::Read, line.clone()).group("What happened"));
                        }
                    }
                    entries.push(entry(Pick::DismissAway(server.clone()), "Dismiss"));
                }
            }
            _ => match id.host() {
                HostId::Local => {}
                HostId::Remote(server) => {
                    if let Some(info) = servers.iter().find(|s| *s.id() == server) {
                        title = info.name().to_owned();
                        let h = info.health();
                        status = Some(match h.detail {
                            Some(d) => format!("{} · {d}", h.label),
                            None => h.label.to_owned(),
                        });
                        entries.extend(transfer_entries(app, id, info));
                        entries.extend(server_entries(info, &app.env));
                    }
                }
            },
        }
        entries.push(entry(Pick::Add, "Add a server…"));
        let mut list = FuzzyList::new("› ", "").filter(Filter::Fuzzy).ungrouped();
        list.set_entries(entries.clone());
        list.status = status;
        Self {
            title,
            list,
            entries,
            mode: Mode::List,
            servers,
        }
    }

    fn name(&self, id: &ServerId) -> String {
        (self.servers.iter().find(|s| s.id() == id))
            .map_or_else(|| id.to_string(), |s| s.name().to_owned())
    }

    fn confirm(&mut self, question: String, yes: &str, pick: Pick) {
        self.list
            .set_entries(vec![entry(pick, yes), entry(Pick::Back, "Keep it")]);
        self.list.set_query("");
        self.list.status = Some(question);
    }

    fn pick(&mut self, ctx: &Ctx, pick: Pick, out: &mut Out) {
        let close = |out: &mut Out| out.ui(Ui::Close);
        match pick {
            Pick::Add => {
                close(out);
                out.ui(Ui::Command(rampant_keymap::Cmd::AddServer));
            }
            Pick::Reconnect(id) => {
                close(out);
                out.ui(Ui::Remote(Request::Reconnect(id)));
            }
            Pick::Disconnect(id) => {
                close(out);
                out.ui(Ui::Remote(Request::Disconnect(id)));
            }
            Pick::Update(id) => {
                close(out);
                if let Some(info) = ctx.env.hosts.get(&id) {
                    let runner = super::setup::runner(ctx);
                    let view = super::setup::Setup::update(runner, &info.record);
                    out.ui(Ui::Overlay(Box::new(view)));
                }
            }
            Pick::Ports(id) => {
                close(out);
                out.ui(Ui::Overlay(Box::new(super::ports::Ports::new(id))));
            }
            Pick::Rename(id) => {
                let name = self.name(&id);
                self.mode = Mode::Rename {
                    server: id,
                    input: Input::new(name),
                };
            }
            Pick::Remove(id) => {
                let pending = (self.servers.iter().find(|s| *s.id() == id))
                    .map_or(0, |s| s.record.pending_launches.len());
                let name = self.name(&id);
                let question = match pending {
                    0 => format!("Remove {name}? Its agents keep running there."),
                    n => format!(
                        "Remove {name}? {} it hasn't decided on are given up.",
                        rampant_view::fmt::plural(n, "launch", "launches")
                    ),
                };
                let request = Request::Remove {
                    server: id,
                    force: pending > 0,
                };
                self.confirm(question, &format!("Remove {name}"), Pick::Do(request));
            }
            Pick::Uninstall(id) => {
                let name = self.name(&id);
                let question = format!(
                    "Uninstall Rampant from {name}? Its agents end; its data stays. {name} is forgotten here once Rampant is gone."
                );
                self.confirm(
                    question,
                    &format!("Uninstall Rampant from {name}"),
                    Pick::DoUninstall(id),
                );
            }
            Pick::Do(request) => {
                close(out);
                out.ui(Ui::Remote(request));
            }
            Pick::DoUninstall(id) => {
                close(out);
                if let Some(info) = ctx.env.hosts.get(&id) {
                    let runner = super::setup::runner(ctx);
                    let view = super::setup::Uninstall::start(runner, &info.record, ctx);
                    out.ui(Ui::Overlay(Box::new(view)));
                }
            }
            Pick::Back => {
                self.list.set_entries(self.entries.clone());
                self.list.status = None;
            }
            Pick::Cancel(request) => {
                close(out);
                out.ui(Ui::Remote(Request::CancelLaunch(request)));
            }
            Pick::Dismiss(request) => {
                close(out);
                out.ui(Ui::Remote(Request::Dismiss(request)));
            }
            Pick::DismissAway(id) => {
                close(out);
                out.ui(Ui::Remote(Request::DismissAway(id)));
            }
            Pick::Read => {}
            Pick::CopyTo(id) => sheet(super::transfer::Sheet::copy_to(ctx, &id), out),
            Pick::UseFiles(id, worktree) => {
                sheet(super::transfer::Sheet::use_files(ctx, &id, &worktree), out);
            }
            Pick::BringBack(id, worktree) => {
                sheet(super::transfer::Sheet::bring_back(ctx, &id, &worktree), out);
            }
        }
    }
}

/// What moves work between this machine and the server: copying a
/// project there, starting an agent there on the files of the worktree
/// shown here, and, on a worktree or agent of the server's, bringing it
/// back.
fn transfer_entries(app: &App, id: &RowId, info: &Info) -> Vec<Entry<Pick>> {
    use crate::sidebar::RowKey;
    use rampant_view::workspace::Selection;
    let server = info.id().clone();
    let name = info.name();
    let ready = info.status.is_ready();
    let dim = |e: Entry<Pick>| e.dim((!ready).then(|| "Not connected".to_owned()));
    let mut entries = Vec::new();
    let there = match id {
        RowId::Item(_, key) => match &**key {
            RowKey::Card(worktree) => Some(worktree.clone()),
            RowKey::Line(Selection::Agent(session)) => (app.hosts.get(&server))
                .and_then(|s| s.model.agent(*session))
                .and_then(|a| a.worktree.clone()),
            _ => None,
        },
        _ => None,
    };
    if let Some(worktree) = there {
        let label = rampant_view::paths::basename(&worktree.path).to_owned();
        entries.push(dim(entry(
            Pick::BringBack(server.clone(), worktree),
            format!("Bring {label} back here…"),
        )));
    }
    entries.push(dim(entry(
        Pick::CopyTo(server.clone()),
        format!("Copy a project of this machine's to {name}…"),
    )));
    if let Some(worktree) = app.selected_worktree() {
        let label = (app.sidebar.model.worktree(&worktree))
            .map_or_else(|| worktree.path.clone(), |(_, w)| w.label.clone());
        entries.push(dim(entry(
            Pick::UseFiles(server, worktree),
            format!("Start an agent on {name} with {label}'s files…"),
        )));
    }
    entries
}

/// Opens a transfer's sheet in the menu's place, or says why it can't.
fn sheet(made: Result<super::transfer::Sheet, String>, out: &mut Out) {
    out.ui(Ui::Close);
    match made {
        Ok(sheet) => out.ui(Ui::Overlay(Box::new(sheet))),
        Err(why) => out.message(crate::status::Tone::Bad, why),
    }
}

/// What a server's menu offers.
fn server_entries(info: &Info, env: &crate::views::Env) -> Vec<Entry<Pick>> {
    let id = info.id().clone();
    let name = info.name();
    let mut entries = Vec::new();
    let failing = info.failed.is_some()
        || matches!(
            info.status,
            HostStatus::Unavailable | HostStatus::Connecting | HostStatus::CrashLoop { .. }
        );
    match info.status {
        HostStatus::ExplicitlyDisconnected => {
            entries.push(entry(Pick::Reconnect(id.clone()), "Connect"));
        }
        _ => {
            if failing || matches!(info.status, HostStatus::InUse) {
                entries.push(entry(Pick::Reconnect(id.clone()), "Try connecting now"));
            }
            entries.push(entry(Pick::Disconnect(id.clone()), "Disconnect"));
        }
    }
    if info.outdated || matches!(info.status, HostStatus::Incompatible(_)) {
        entries.push(entry(
            Pick::Update(id.clone()),
            format!("Update Rampant on {name}…"),
        ));
    }
    let ready = info.status.is_ready();
    entries.push(
        entry(Pick::Ports(id.clone()), format!("Ports of {name}…"))
            .dim((!ready).then(|| "Not connected".to_owned())),
    );
    entries.push(entry(Pick::Rename(id.clone()), format!("Rename {name}…")));
    entries.push(entry(Pick::Remove(id.clone()), format!("Remove {name}…")));
    let ours = (env.paths.as_ref()).map_or_else(|| "stable".to_owned(), |p| p.channel.to_string());
    let why = (info.record.channel != ours)
        .then(|| format!("It runs another channel, {}", info.record.channel));
    entries.push(
        entry(
            Pick::Uninstall(id),
            format!("Uninstall Rampant from {name}…"),
        )
        .dim(why),
    );
    entries
}

impl View for Menu {
    fn title(&self, _: &Ctx) -> String {
        self.title.clone()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        match &self.mode {
            Mode::List => self.list.render(ctx.styles, area, buf, None),
            Mode::Rename { input, .. } => input.render("Name: ", "", ctx.styles, area, buf),
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(match &self.mode {
            Mode::List => self.list.cursor(area),
            Mode::Rename { input, .. } => input.cursor_at("Name: ", area),
        })
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if let Mode::Rename { server, input } = &mut self.mode {
            if crate::keys::is(key.pressed, "enter") {
                let request = Request::Rename(server.clone(), input.text().to_owned());
                out.ui(Ui::Close);
                out.ui(Ui::Remote(request));
            } else if crate::keys::is(key.pressed, "escape") {
                self.mode = Mode::List;
            } else if input.key(key.pressed) == Edit::Ignored {
                return false;
            }
            return true;
        }
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(pick) = self.list.selected().cloned() {
                    self.pick(ctx, pick, out);
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        match &mut self.mode {
            Mode::List => self.list.paste(text),
            Mode::Rename { input, .. } => input.insert(text),
        }
        true
    }
}
