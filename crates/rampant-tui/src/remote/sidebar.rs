//! The servers' part of the sidebar, as the desktop app's multi-host
//! sidebar lays it out: with a server registered, this machine's rows go
//! under a header of its own, and each server follows with a header
//! (its name and status), what it did while away, its launches, and its
//! projects and agents laid out as this machine's are.
//!
//! Its rows are [`RowKey::Remote`] rows among the sidebar's
//! ([`Sidebar::hosts_above`](crate::sidebar::Sidebar) and `hosts_below`),
//! so the cursor goes through them as through the rest. A server's
//! project, worktree and agent rows are this machine's
//! [`RowKind`](crate::sidebar::RowKind)s, keyed under the server
//! ([`RowId::Item`]).
//!
//! Keys on them: Enter folds a header or a project, opens an agent, and
//! opens a launch's or a while-away summary's menu; `m` opens the host's
//! menu ([`super::menu`]); ← folds, → unfolds.

use std::time::Instant;

use rampant_client::sync::state::SyncState;
use rampant_keymap::Pressed;
use rampant_protocol::LaunchRequestId;
use rampant_remote::hosts::{HostId, HostStatus, local_display_name};
use rampant_view::sidebar::focus::{FocusModel, Presentation};
use rampant_view::workspace::Selection;
use ratatui::text::Span;

use super::{Hosts, ServerId, health};
use crate::app::App;
use crate::keys::is;
use crate::sidebar::{Row, RowKey, RowKind};
use crate::status::Tone;
use crate::theme::Theme;
use crate::views::{Out, Ui};

/// What a row of the servers' stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowId {
    /// A host's header.
    Host(HostId),
    /// A server's row as this machine's would be keyed.
    Item(ServerId, Box<RowKey>),
    /// A launch on a server.
    Launch(ServerId, LaunchRequestId),
    /// What a server did while away.
    Away(ServerId),
    /// What a server's section says with nothing to list.
    Note(ServerId),
}

impl RowId {
    pub fn stops(&self) -> bool {
        match self {
            RowId::Item(_, key) => key.stops(),
            RowId::Note(_) => false,
            _ => true,
        }
    }

    /// The host whose section it is in.
    pub fn host(&self) -> HostId {
        match self {
            RowId::Host(host) => host.clone(),
            RowId::Item(id, _) | RowId::Launch(id, _) | RowId::Away(id) | RowId::Note(id) => {
                HostId::Remote(id.clone())
            }
        }
    }
}

/// What the servers' own rows show.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Host {
        name: String,
        health: &'static str,
        tone: Tone,
        /// `None` for this machine, which doesn't fold.
        folded: Option<bool>,
        /// Ports of it forwarded here.
        ports: usize,
    },
    Launch {
        label: String,
        detail: Option<String>,
        tone: Tone,
        in_flight: bool,
    },
    Away {
        headline: String,
    },
    Note(String),
}

/// The rows above this machine's and below them; none without servers.
pub fn rows(hosts: &Hosts, local: &SyncState, now_ms: i64) -> (Vec<Row>, Vec<Row>) {
    if hosts.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let ours = health(
        local_display_name(),
        &HostStatus::from_state(local),
        false,
        None,
        0,
    );
    let above = vec![row(
        RowId::Host(HostId::Local),
        0,
        RowKind::Remote(Kind::Host {
            name: local_display_name().to_owned(),
            health: ours.label,
            tone: ours.tone,
            folded: None,
            ports: 0,
        }),
    )];
    let mut below = Vec::new();
    for (server, info) in hosts.servers().iter().zip(hosts.listing()) {
        let id = server.id().clone();
        let h = info.health();
        below.push(row(
            RowId::Host(server.host()),
            0,
            RowKind::Remote(Kind::Host {
                name: server.name().to_owned(),
                health: h.label,
                tone: h.tone,
                folded: Some(server.folded),
                ports: server.ports.len(),
            }),
        ));
        if server.folded {
            continue;
        }
        if let Some(away) = &server.away {
            below.push(row(
                RowId::Away(id.clone()),
                1,
                RowKind::Remote(Kind::Away {
                    headline: away.headline.clone(),
                }),
            ));
        }
        for launch in hosts.launches.of(&id) {
            let phase = &launch.phase;
            let tone = match () {
                _ if phase.failed() => Tone::Bad,
                _ if phase.is_in_flight() => Tone::Busy,
                _ => Tone::Good,
            };
            below.push(row(
                RowId::Launch(id.clone(), launch.request),
                1,
                RowKind::Remote(Kind::Launch {
                    label: format!("{} · {}", launch.label, phase.label(server.name())),
                    detail: phase.detail().map(str::to_owned),
                    tone,
                    in_flight: phase.is_in_flight(),
                }),
            ));
        }
        let projects = !server.model.projects.is_empty() || server.model.agents().next().is_some();
        if !projects {
            let note = match (&server.status, h.detail) {
                (HostStatus::Ready, _) => "No projects open".to_owned(),
                (_, Some(detail)) => detail,
                (_, None) => h.label.to_owned(),
            };
            below.push(row(RowId::Note(id), 1, RowKind::Remote(Kind::Note(note))));
            continue;
        }
        let workspace = server.workspace();
        let presentation = Presentation {
            folds: Some(&server.folds),
            order: workspace.map_or(&[], |w| &w.sidebar_projects),
            ..Presentation::default()
        };
        let focus = FocusModel::build(&server.model, workspace, presentation);
        for inner in crate::sidebar::rows::rows(&focus, &server.model, now_ms) {
            // Shortcuts are this machine's.
            let kind = match inner.kind {
                RowKind::Agent {
                    title,
                    glyph,
                    tone,
                    note,
                    unread,
                    worker,
                    detached,
                    ..
                } => RowKind::Agent {
                    title,
                    glyph,
                    tone,
                    shortcut: None,
                    note,
                    unread,
                    worker,
                    detached,
                },
                RowKind::Window {
                    name, terminals, ..
                } => RowKind::Window {
                    name,
                    shortcut: None,
                    terminals,
                },
                RowKind::Shell { name, .. } => RowKind::Shell {
                    name,
                    shortcut: None,
                },
                other => other,
            };
            below.push(Row {
                key: RowKey::Remote(RowId::Item(id.clone(), Box::new(inner.key))),
                depth: inner.depth + 1,
                kind,
            });
        }
    }
    (above, below)
}

fn row(id: RowId, depth: u16, kind: RowKind) -> Row {
    Row {
        key: RowKey::Remote(id),
        depth,
        kind,
    }
}

/// What a servers' row says on the left, and right-aligned.
pub fn spans<'a>(
    kind: &'a Kind,
    theme: &Theme,
    left: &mut Vec<Span<'a>>,
    right: &mut Vec<Span<'a>>,
) {
    match kind {
        Kind::Host {
            name,
            health,
            tone,
            folded,
            ports,
        } => {
            let fold = match folded {
                None => "  ",
                Some(true) => "▸ ",
                Some(false) => "▾ ",
            };
            left.push(Span::styled(fold, theme.faint()));
            left.push(Span::styled(format!("⌂ {name}"), theme.strong()));
            if *ports > 0 {
                right.push(Span::styled(format!("⇄{ports} "), theme.faint()));
            }
            right.push(Span::styled(*health, tone.style(theme)));
        }
        Kind::Launch {
            label,
            detail,
            tone,
            in_flight,
        } => {
            let glyph = if *in_flight { "◌ " } else { "• " };
            left.push(Span::styled(glyph, tone.style(theme)));
            left.push(Span::styled(label.as_str(), theme.text()));
            if let Some(detail) = detail {
                left.push(Span::styled(format!("  {detail}"), theme.faint()));
            }
        }
        Kind::Away { headline } => {
            left.push(Span::styled("While away: ", theme.muted()));
            left.push(Span::styled(headline.as_str(), theme.text()));
        }
        Kind::Note(text) => left.push(Span::styled(text.as_str(), theme.muted())),
    }
}

/// A key on a servers' row; whether it took it.
pub fn key(app: &mut App, pressed: &Pressed, now: Instant, out: &mut Out) -> bool {
    let Some(RowKey::Remote(id)) = app.sidebar.cursor().cloned() else {
        return false;
    };
    let host = id.host();
    if is(pressed, "m") || is(pressed, "shift-f10") {
        let menu = super::menu::Menu::for_row(app, &id);
        out.ui(Ui::Overlay(Box::new(menu)));
        return true;
    }
    let folded = |app: &App| match &host {
        HostId::Remote(s) => app.hosts.get(s).is_some_and(|s| s.folded),
        HostId::Local => false,
    };
    if is(pressed, "enter") {
        match &id {
            RowId::Host(HostId::Local) => {
                let menu = super::menu::Menu::for_row(app, &id);
                out.ui(Ui::Overlay(Box::new(menu)));
            }
            RowId::Host(host) => super::request(app, super::Request::Fold(host.clone()), now, out),
            RowId::Item(server, inner) => open(app, server, inner, out),
            RowId::Launch(..) | RowId::Away(_) => {
                let menu = super::menu::Menu::for_row(app, &id);
                out.ui(Ui::Overlay(Box::new(menu)));
            }
            RowId::Note(_) => {}
        }
        return true;
    }
    if is(pressed, "left") || is(pressed, "h") {
        match &id {
            RowId::Host(host @ HostId::Remote(_)) if !folded(app) => {
                super::request(app, super::Request::Fold(host.clone()), now, out);
            }
            RowId::Item(server, inner) if matches!(**inner, RowKey::Project(_)) => {
                let RowKey::Project(p) = &**inner else {
                    unreachable!()
                };
                let folded = (app.hosts.get(server)).is_some_and(|s| s.folds.folded.contains(p));
                if folded {
                    app.sidebar.select_key(RowKey::Remote(RowId::Host(host)));
                } else {
                    app.hosts.toggle_project(server, p);
                    super::publish(app);
                }
            }
            RowId::Host(_) => {}
            _ => {
                app.sidebar.select_key(RowKey::Remote(RowId::Host(host)));
            }
        }
        return true;
    }
    if (is(pressed, "right") || is(pressed, "l")) && folded(app) {
        super::request(app, super::Request::Fold(host), now, out);
        return true;
    }
    // Keys that act on this machine's agents don't act on a server's.
    !(is(pressed, "up")
        || is(pressed, "down")
        || is(pressed, "j")
        || is(pressed, "k")
        || is(pressed, "right")
        || is(pressed, "l")
        || is(pressed, "q")
        || is(pressed, "tab")
        || is(pressed, "g")
        || is(pressed, "shift-g")
        || is(pressed, "home")
        || is(pressed, "end"))
}

/// Opens a server's row: folds a project, shows an agent.
fn open(app: &mut App, server: &ServerId, inner: &RowKey, out: &mut Out) {
    match inner {
        RowKey::Project(p) => {
            app.hosts.toggle_project(server, p);
            super::publish(app);
        }
        RowKey::Line(Selection::Agent(session)) => {
            let Some(s) = app.hosts.get(server) else {
                return;
            };
            let view = super::view::RemoteAgent::new(s, *session);
            out.ui(Ui::Open(Box::new(view)));
        }
        RowKey::Card(worktree) => {
            let Some(s) = app.hosts.get(server) else {
                return;
            };
            let view = super::view::RemoteWorktree::new(s, worktree);
            out.ui(Ui::Open(Box::new(view)));
        }
        RowKey::Workers(lead) => {
            if let Some(s) = app.hosts.get_mut(server) {
                s.folds.toggle_workers(*lead);
            }
            app.hosts.touch();
            super::publish(app);
        }
        RowKey::Quiet(p) => {
            if let Some(s) = app.hosts.get_mut(server) {
                s.folds.toggle_quiet(p);
            }
            app.hosts.touch();
            super::publish(app);
        }
        _ => out.message(Tone::Plain, "Not on servers in the TUI yet"),
    }
}
