//! A server's ports forwarded here: the list of them ([`Ports`], from a
//! host's menu) with the ports its jobs listen on, to forward one and
//! copy its address here, or stop forwarding it; and what the TUI says
//! once a port is forwarded or couldn't be ([`forwarded`]).
//!
//! Forwarding goes through the server's
//! [`Forwards`](rampant_remote::ports::Forwards) in the runtime
//! ([`super::Clients`]), on a thread, as it blocks while it connects.

use rampant_client::tunnel::{ForwardError, Forwarded};
use rampant_remote::ports::{arrow, failure, here, page};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Info, Request, ServerId};
use crate::app::App;
use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What to do once a port is forwarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    /// Say where it is.
    Say,
    /// Copy the address of its page here.
    CopyUrl,
    /// Open this page of the server's at the port forwarded here.
    Open(String),
}

/// A port was forwarded, or couldn't be.
pub fn forwarded(
    app: &mut App,
    server: &ServerId,
    port: u16,
    then: Then,
    result: Result<Forwarded, ForwardError>,
    out: &mut Out,
) {
    let name = (app.hosts.get(server)).map_or_else(|| server.to_string(), |s| s.name().to_owned());
    match result {
        Ok(f) => {
            let arrow = arrow(&name, f);
            match then {
                Then::Say => out.message(Tone::Good, arrow),
                Then::Open(url) => {
                    let url = here(&url, f.local).unwrap_or_else(|| page(f.local));
                    out.message(Tone::Good, format!("Opened {url} in the browser ({arrow})"));
                    out.effect(crate::app::Effect::OpenUrl(url));
                }
                Then::CopyUrl => {
                    let url = here(&page(port), f.local).unwrap_or_else(|| page(f.local));
                    let url = url.trim_end_matches('/').to_owned();
                    out.message(Tone::Good, format!("Copied {url} ({arrow})"));
                    out.effect(crate::app::Effect::Copy(url));
                }
            }
        }
        Err(e) => {
            if let Some(text) = failure(&name, port, &e) {
                out.message(Tone::Bad, text);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pick {
    Forward(u16),
    Stop(u16),
}

pub struct Ports {
    server: ServerId,
    list: FuzzyList<Pick>,
    /// The server as last listed.
    seen: Option<Info>,
}

impl Ports {
    pub fn new(server: ServerId) -> Self {
        let mut list = FuzzyList::new("› ", "A port number to forward…");
        list.empty = "No ports: type one to forward it".into();
        Self {
            server,
            list,
            seen: None,
        }
    }

    fn entries(&self) -> Vec<Entry<Pick>> {
        let Some(info) = &self.seen else {
            return Vec::new();
        };
        let name = info.name();
        let mut entries = Vec::new();
        for f in &info.ports {
            entries.push(
                Entry::new(
                    Pick::Forward(f.remote),
                    format!("{} → localhost:{}", f.remote, f.local),
                )
                .detail("copies its address")
                .group("Forwarded here"),
            );
            entries.push(
                Entry::new(
                    Pick::Stop(f.remote),
                    format!("Stop forwarding {}", f.remote),
                )
                .group("Forwarded here"),
            );
        }
        let forwarded = |p: u16| info.ports.iter().any(|f| f.remote == p);
        for port in info.listening.iter().filter(|p| !forwarded(**p)) {
            entries.push(
                Entry::new(Pick::Forward(*port), port.to_string())
                    .detail("forwards it and copies its address")
                    .group(format!("Listening on {name}")),
            );
        }
        if let Ok(port) = self.list.query().trim().parse::<u16>()
            && port > 0
            && !forwarded(port)
            && !info.listening.contains(&port)
        {
            entries.push(Entry::new(
                Pick::Forward(port),
                format!("Forward port {port}"),
            ));
        }
        entries
    }
}

impl View for Ports {
    fn title(&self, _: &Ctx) -> String {
        let name = self.seen.as_ref().map_or("the server", |s| s.name());
        format!("Ports of {name}")
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.poll(ctx, out);
    }

    fn poll(&mut self, ctx: &Ctx, _: &mut Out) -> bool {
        let now = ctx.env.hosts.get(&self.server).cloned();
        if now == self.seen {
            return false;
        }
        self.seen = now;
        self.list.update_entries(self.entries());
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.styles, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Typed => self.list.update_entries(self.entries()),
            Outcome::Chose => match self.list.selected().cloned() {
                Some(Pick::Forward(port)) => {
                    out.ui(Ui::Close);
                    out.ui(Ui::Remote(Request::Forward {
                        server: self.server.clone(),
                        port,
                        then: Then::CopyUrl,
                    }));
                }
                Some(Pick::Stop(port)) => out.ui(Ui::Remote(Request::StopForward {
                    server: self.server.clone(),
                    port,
                })),
                None => {}
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        self.list.update_entries(self.entries());
        true
    }
}
