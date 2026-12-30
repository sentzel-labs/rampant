//! Local pages in the system browser, where the desktop app showed them
//! in a pane beside the chat: an agent's `rampant browser open` (rampantd's
//! [`OpenBrowser`]), and the page of the selected chat (`toggle-browser`).
//!
//! A request with a page opens it and is remembered as the agent's; one
//! without, as the pane revealed its page or its server picker, opens the
//! agent's page again, else the one server listening for the agent, else
//! lists them ([`Servers`]). An agent's request is answered at once, as
//! the desktop app answers it before anything loads.

use std::collections::{HashMap, HashSet};

use rampant_model::SessionId;
use rampant_protocol::{JobOwner, OpenBrowser};
use rampant_view::resources::Ports;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::{App, Effect};
use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The page each agent last asked to show.
#[derive(Debug, Default)]
pub struct Pages(HashMap<SessionId, String>);

impl Pages {
    pub fn get(&self, session: SessionId) -> Option<&str> {
        self.0.get(&session).map(String::as_str)
    }
}

/// A server listening for an agent: its page's address, and the command
/// that runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub url: String,
    pub command: String,
}

/// rampantd asked for these pages, for agents.
pub fn requested(app: &mut App, opens: &[OpenBrowser], out: &mut Out) {
    for open in opens {
        if let Some(call) = open.call {
            out.effect(Effect::BrowserReply {
                call,
                result: Ok(Default::default()),
            });
        }
        match &open.url {
            Some(url) => {
                let url = url.as_str().to_owned();
                app.external.pages.0.insert(open.session, url.clone());
                show(url, out);
            }
            None => show_page(app, open.session, out),
        }
    }
}

/// The page of the agent the commands act on: `toggle-browser`.
pub fn show_selected(app: &mut App, out: &mut Out) {
    match app.session_targets().as_slice() {
        [session] => show_page(app, *session, out),
        _ => out.message(Tone::Plain, "Choose one agent first"),
    }
}

/// The agent's page, else its one server's, else the list of them.
fn show_page(app: &App, session: SessionId, out: &mut Out) {
    if let Some(url) = app.external.pages.get(session) {
        return show(url.to_owned(), out);
    }
    let servers = servers(app, session);
    match servers.as_slice() {
        [] => out.message(
            Tone::Plain,
            "No page yet: nothing listens in the agent's worktree",
        ),
        [one] => show(one.url.clone(), out),
        _ => out.ui(Ui::Overlay(Box::new(Servers::new(servers)))),
    }
}

/// Opens `url` in the system browser, and says so.
pub fn show(url: String, out: &mut Out) {
    out.message(Tone::Plain, format!("Opened {url} in the browser"));
    out.effect(Effect::OpenUrl(url));
}

/// The servers listening in the agent's worktree or started by it, each
/// once, as the desktop app's server picker lists them: web pages first.
pub fn servers(app: &App, session: SessionId) -> Vec<Server> {
    let Some(jobs) = crate::status::bar::jobs(&app.sync) else {
        return Vec::new();
    };
    let worktree = (app.sidebar.model.agent(session)).and_then(|a| a.worktree.clone());
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (port, job) in Ports::every(jobs) {
        let own = (worktree.is_some() && job.worktree == worktree)
            || matches!(job.owner, JobOwner::Agent { session: s } if s == session);
        if !own || !port.can_open() || !seen.insert(port.scope_key()) {
            continue;
        }
        found.push(Server {
            url: port.external_url(),
            command: job.command.clone(),
        });
    }
    found
}

/// The servers to choose a page of.
pub struct Servers {
    list: FuzzyList<String>,
}

impl Servers {
    pub fn new(servers: Vec<Server>) -> Self {
        let mut list = FuzzyList::new("› ", "Open the page of…");
        list.set_entries(
            (servers.into_iter())
                .map(|s| Entry::new(s.url.clone(), s.url).detail(s.command))
                .collect(),
        );
        Self { list }
    }
}

impl View for Servers {
    fn title(&self, _: &Ctx) -> String {
        "Open a page in the browser".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(url) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    show(url, out);
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }
}
