//! [`OnServer`]: one of this machine's views (a chat, a changes panel, a
//! terminal) shown for a server's agent, worktree or shell, as the
//! desktop app picks the client by [`HostId`](super::HostId).
//!
//! The view inside reads the server's [`Sync`](crate::sync::Sync) and
//! sidebar in place of this machine's, and what it asks goes to the
//! server: its topics are held on the server, its actions, fetches and
//! pages of older rows go to the server's client, and its results come
//! back through [`View::server_news`] and the acks [`super::flush`]
//! hands every view. What it opens opens on the server too; a web page
//! of the server's opens at the port forwarded here.
//!
//! Files on the server aren't here: the view inside has no channel
//! folder of this machine's ([`Env::paths`](crate::views::Env)), but the
//! server's files ([`Env::server`](crate::views::Env)), which take a
//! prompt's attachments there and bring the server's files here to show
//! ([`super::files`]).

use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, Topic, WorktreeRef};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::hosts::{Server, Why};
use super::ports::Then;
use super::{Effect, Request, ServerId};
use crate::app::Effect as AppEffect;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Env, Key, Out, Ui, View};
use rampant_view::workspace::{self, Selection};

/// Something of a server's for the views shown of it.
#[derive(Debug)]
pub struct News {
    pub server: ServerId,
    pub what: What,
}

#[derive(Debug)]
pub enum What {
    /// The server's held topics changed.
    Changed(Vec<Topic>),
    /// A fetch a view asked of the server was sent as this ID.
    Sent(FetchId, FetchReq),
    /// A fetch a view asked of the server was answered.
    Fetched(FetchId, Result<FetchBody, FetchError>),
}

/// A view of this machine's, reading a server's and acting on it.
pub struct OnServer {
    server: ServerId,
    inner: Box<dyn View>,
    /// The topics held on the server for it.
    held: Vec<Topic>,
    /// What of the server's it shows, which the server is told while it
    /// is open.
    item: Option<Item>,
    /// The scripts run on its pane: their names, by the request on its
    /// way, then by the ID it went as.
    scripts: Vec<(FetchReq, String)>,
    scripts_sent: Vec<(FetchId, String)>,
}

impl OnServer {
    pub fn new(server: ServerId, inner: Box<dyn View>) -> Self {
        Self {
            server,
            inner,
            held: Vec::new(),
            item: None,
            scripts: Vec::new(),
            scripts_sent: Vec::new(),
        }
    }

    /// The view for `item` on `server`, as [`crate::views::open`] picks
    /// this machine's.
    pub fn open(server: ServerId, item: &Item) -> Self {
        let inner: Box<dyn View> = match item {
            Item::Shell(id) => Box::new(crate::terminal::TerminalView::on_server(
                *id,
                server.clone(),
            )),
            other => crate::views::open(other),
        };
        Self {
            item: Some(item.clone()),
            ..Self::new(server, inner)
        }
    }

    /// Tells the server what it shows and where the user is, as the
    /// desktop app tells the host of the window; nothing once it closes.
    fn tell(&self, ctx: &Ctx, open: bool, out: &mut Out) {
        let Some(item) = self.item.as_ref().filter(|_| open) else {
            if self.item.is_some() {
                out.effect(AppEffect::Remote(Effect::Showing(
                    self.server.clone(),
                    Default::default(),
                )));
                out.effect(AppEffect::Remote(Effect::StatusFocus(
                    self.server.clone(),
                    Default::default(),
                )));
            }
            return;
        };
        let Some(server) = ctx.hosts.get(&self.server) else {
            return;
        };
        let model = &server.model;
        let mut showing = rampant_client::Showing::default();
        let worktree = match item {
            Item::Session(id) => {
                showing.sessions.push(*id);
                model.agent(*id).and_then(|a| a.worktree.clone())
            }
            Item::Shell(id) => {
                showing.terminals.push(*id);
                model.any_shell(*id).map(|s| s.worktree.clone())
            }
            Item::Worktree(at) => Some(at.clone()),
            _ => None,
        };
        let focus = (worktree.as_ref())
            .and_then(|at| model.worktree(at))
            .map(|(project, w)| rampant_model::status_bar::Focus {
                project: Some(project.name.clone()),
                path: Some(project.root.clone()),
                worktree: (!w.folder).then(|| w.path.clone()),
                branch: (!w.detached).then(|| w.label.clone()),
            })
            .unwrap_or_default();
        showing.worktrees.extend(worktree);
        let server = self.server.clone();
        out.effect(AppEffect::Remote(Effect::Showing(server.clone(), showing)));
        out.effect(AppEffect::Remote(Effect::StatusFocus(server, focus)));
    }

    pub fn server(&self) -> &ServerId {
        &self.server
    }

    /// The server's worktree of what it shows, if it is in one.
    fn worktree(&self, server: &Server) -> Option<WorktreeRef> {
        let model = &server.model;
        match self.item.as_ref() {
            Some(Item::Session(id)) => model.agent(*id).and_then(|a| a.worktree.clone()),
            Some(Item::Shell(id)) => model.any_shell(*id).map(|s| s.worktree.clone()),
            Some(Item::Worktree(at)) => Some(at.clone()),
            _ => None,
        }
    }

    /// The file picker over the files of the server's worktree it shows,
    /// listed there ([`crate::pickers::files::FilePicker::on_server`]).
    /// Whether it shows one.
    fn open_file(&self, ctx: &Ctx, out: &mut Out) -> bool {
        let Some(server) = ctx.hosts.get(&self.server) else {
            return false;
        };
        let model = &server.model;
        let Some(at) = self.worktree(server) else {
            return false;
        };
        let label = (model.worktree(&at)).map_or_else(|| at.path.clone(), |(_, w)| w.label.clone());
        let picker = crate::pickers::files::FilePicker::on_server(at.path.clone().into(), label);
        out.ui(Ui::Overlay(Box::new(Self::new(
            self.server.clone(),
            Box::new(picker),
        ))));
        true
    }

    /// Runs script `index` of this machine's config against the server's
    /// pane it shows, as the desktop app does: the server's rampantd runs
    /// it, and only a failure says anything.
    fn run_script(&mut self, ctx: &Ctx, index: usize, out: &mut Out) {
        let Some((name, expected)) = ctx.keymap.scripts.get(index).cloned() else {
            return out.message(Tone::Plain, "Script is no longer configured.");
        };
        let Some(server) = ctx.hosts.get(&self.server) else {
            return out.message(Tone::Bad, "That server isn't registered");
        };
        let shows = match &self.item {
            Some(Item::Session(id)) => Some(Selection::Agent(*id)),
            Some(Item::Shell(id)) => Some(Selection::Terminal(*id)),
            _ => None,
        };
        let workspace = server.sync.workspace();
        let place = (workspace.zip(shows)).and_then(|(view, shows)| workspace::find(view, shows));
        let Some(place) = place else {
            return out.message(
                Tone::Plain,
                format!("Script {name}: select a chat or terminal pane"),
            );
        };
        let profile = (workspace.and_then(|w| w.profile.clone()))
            .unwrap_or_else(|| rampant_config::IMPLICIT_PROFILE.into());
        let call = rampant_protocol::pane::Launch {
            name: name.clone(),
            expected,
            worktree: place.worktree,
            window: place.window,
            pane: place.pane,
            binding: place.shows.binding(),
            profile,
        };
        let req = FetchReq::RunScript {
            call: Box::new(call),
        };
        self.scripts.push((req.clone(), name));
        out.effect(AppEffect::Remote(Effect::Fetch {
            server: self.server.clone(),
            req,
            why: Why::View,
        }));
    }

    /// Notes the ID a script's request went as; whether it was one's.
    fn script_sent(&mut self, id: FetchId, req: &FetchReq) -> bool {
        let Some(at) = self.scripts.iter().position(|(r, _)| r == req) else {
            return false;
        };
        let (_, name) = self.scripts.remove(at);
        self.scripts_sent.push((id, name));
        true
    }

    /// Says why a script failed, if `id` is one's answer; whether it was.
    fn script_answered(
        &mut self,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) -> bool {
        let Some(at) = self.scripts_sent.iter().position(|(sent, _)| *sent == id) else {
            return false;
        };
        let (_, name) = self.scripts_sent.remove(at);
        if let Err(e) = body {
            let why = crate::worktree::fetch_error(e);
            out.message(Tone::Bad, format!("Script {name}: {why}"));
        }
        true
    }

    /// Runs `f` on the view inside with the server's context, and passes
    /// on what it asked; `None` without the server.
    fn with<R>(
        &mut self,
        ctx: &Ctx,
        out: &mut Out,
        f: impl FnOnce(&mut dyn View, &Ctx, &mut Out) -> R,
    ) -> Option<R> {
        let server = ctx.hosts.get(&self.server)?;
        let env = env(ctx.env, server);
        let inner_ctx = on(ctx, server, &env);
        let mut inner = Out::default();
        let r = f(self.inner.as_mut(), &inner_ctx, &mut inner);
        let name = server.name().to_owned();
        self.pass(&name, inner, out);
        Some(r)
    }

    /// Passes on what the view inside asked, sent to the server.
    fn pass(&self, name: &str, inner: Out, out: &mut Out) {
        let server = &self.server;
        for effect in inner.effects {
            match effect {
                AppEffect::Act { id, action } => out.effect(AppEffect::Remote(Effect::Act {
                    server: server.clone(),
                    id,
                    action,
                })),
                AppEffect::Fetch(req) => out.effect(AppEffect::Remote(Effect::Fetch {
                    server: server.clone(),
                    req,
                    why: Why::View,
                })),
                AppEffect::LoadOlder(topic) => {
                    out.effect(AppEffect::Remote(Effect::LoadOlder(server.clone(), topic)));
                }
                AppEffect::OpenUrl(url) => open_url(server, name, url, out),
                effect @ (AppEffect::Copy(_)
                | AppEffect::Bell
                | AppEffect::Notify(_)
                | AppEffect::Run(_)) => out.effect(effect),
                // What only this machine's views and the app ask.
                _ => {}
            }
        }
        for ui in inner.ui {
            match ui {
                Ui::Open(view) => out.ui(Ui::Open(Box::new(Self::new(server.clone(), view)))),
                Ui::Overlay(view) => {
                    out.ui(Ui::Overlay(Box::new(Self::new(server.clone(), view))));
                }
                Ui::Select(item) => out.ui(Ui::Remote(Request::Open(server.clone(), item))),
                Ui::Shell(_) => out.message(Tone::Plain, "Not on servers in the TUI yet"),
                other => out.ui(other),
            }
        }
    }
}

/// `ctx` reading `server`'s in place of this machine's.
fn on<'a>(ctx: &Ctx<'a>, server: &'a Server, env: &'a Env) -> Ctx<'a> {
    Ctx {
        env,
        sync: &server.sync,
        sidebar: &server.model,
        ..*ctx
    }
}

/// `env` without this machine's channel folder, which a server's files
/// aren't in, and with the server's files.
fn env(env: &Env, server: &Server) -> Env {
    Env {
        paths: None,
        server: Some(server.files(env.paths.clone())),
        ..env.clone()
    }
}

/// Opens a page of the server's: one on the server itself at the port
/// forwarded here, once it is; one elsewhere as it is. A file of the
/// server's isn't here to open.
pub fn open_url(server: &ServerId, name: &str, url: String, out: &mut Out) {
    if let Some(port) = rampant_remote::ports::own_port(&url) {
        out.effect(AppEffect::Remote(Effect::Forward {
            server: server.clone(),
            port,
            then: Then::Open(url),
        }));
        return;
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        crate::external::browser::show(url, out);
    } else {
        out.message(Tone::Plain, format!("{url} is on {name}, not here"));
    }
}

impl View for OnServer {
    fn shown(&self) -> Option<crate::shell::last_place::Shown> {
        let item = crate::shell::last_place::ServerItem::of(self.item.as_ref()?)?;
        Some(crate::shell::last_place::Shown::Server {
            server: self.server.as_str().to_owned(),
            item,
        })
    }

    fn title(&self, ctx: &Ctx) -> String {
        let Some(server) = ctx.hosts.get(&self.server) else {
            return "A server no longer registered".to_owned();
        };
        let env = env(ctx.env, server);
        let title = self.inner.title(&on(ctx, server, &env));
        format!("{title} · {}", server.name())
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.held = self.inner.topics();
        for topic in &self.held {
            out.ui(Ui::Remote(Request::Hold(
                self.server.clone(),
                topic.clone(),
            )));
        }
        self.with(ctx, out, |v, ctx, out| v.opened(ctx, out));
        self.tell(ctx, true, out);
    }

    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        self.with(ctx, out, |v, ctx, out| v.closed(ctx, out));
        self.tell(ctx, false, out);
        for topic in std::mem::take(&mut self.held) {
            out.ui(Ui::Remote(Request::Release(self.server.clone(), topic)));
        }
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        self.with(ctx, out, |v, ctx, out| v.woken(ctx, out));
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let Some(server) = ctx.hosts.get(&self.server) else {
            Paragraph::new(Line::styled(" The server was removed.", ctx.theme.muted()))
                .wrap(Wrap { trim: false })
                .render(area, buf);
            return;
        };
        let env = env(ctx.env, server);
        self.inner.render(&on(ctx, server, &env), area, buf);
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let server = ctx.hosts.get(&self.server)?;
        let env = env(ctx.env, server);
        self.inner.cursor(&on(ctx, server, &env), area)
    }

    fn takes_focus(&self) -> bool {
        self.inner.takes_focus()
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        (self.with(ctx, out, |v, ctx, out| v.key(ctx, key, out))).unwrap_or(false)
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        (self.with(ctx, out, |v, ctx, out| v.paste(ctx, text, out))).unwrap_or(false)
    }

    fn can_run(&self, ctx: &Ctx, cmd: rampant_keymap::Cmd) -> Option<Result<(), String>> {
        if cmd != rampant_keymap::Cmd::OpenFile || self.item.is_none() {
            return None;
        }
        let server = ctx.hosts.get(&self.server);
        Some(match server.and_then(|s| self.worktree(s)) {
            Some(_) => Ok(()),
            None => Err("No worktree is selected to open a file from.".into()),
        })
    }

    fn command(&mut self, ctx: &Ctx, cmd: rampant_keymap::Cmd, out: &mut Out) -> bool {
        if (self.with(ctx, out, |v, ctx, out| v.command(ctx, cmd, out))).unwrap_or(false) {
            return true;
        }
        if cmd == rampant_keymap::Cmd::OpenFile {
            return self.open_file(ctx, out);
        }
        if let rampant_keymap::Cmd::Script(index) = cmd {
            self.run_script(ctx, index, out);
            return true;
        }
        false
    }

    fn acked(
        &mut self,
        ctx: &Ctx,
        id: rampant_model::ActionId,
        result: &rampant_protocol::ActResult,
        out: &mut Out,
    ) {
        // Action IDs are unique across hosts: the view inside looks for
        // its own.
        self.with(ctx, out, |v, ctx, out| v.acked(ctx, id, result, out));
    }

    fn poll(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        (self.with(ctx, out, |v, ctx, out| v.poll(ctx, out))).unwrap_or(false)
    }

    fn server_news(&mut self, ctx: &Ctx, news: &News, out: &mut Out) {
        if news.server != self.server {
            return;
        }
        match &news.what {
            What::Sent(id, req) if self.script_sent(*id, req) => return,
            What::Fetched(id, body) if self.script_answered(*id, body, out) => return,
            _ => {}
        }
        self.with(ctx, out, |v, ctx, out| match &news.what {
            What::Changed(topics) => v.changed(ctx, topics, out),
            What::Sent(id, req) => v.fetch_sent(*id, req),
            What::Fetched(id, body) => v.fetched(ctx, *id, body, out),
        });
    }
}

/// Shows `item` of `server`'s in the main pane: an agent's chat, a
/// worktree's changes, a shell; a project folds or unfolds.
pub fn show(app: &mut crate::app::App, server: ServerId, item: &Item, out: &mut Out) {
    match item {
        Item::Session(_) | Item::Shell(_) | Item::Worktree(_) => {
            if app.hosts.get(&server).is_none() {
                return out.message(Tone::Bad, "That server isn't registered");
            }
            out.ui(Ui::Open(Box::new(OnServer::open(server, item))));
        }
        Item::Project(p) => {
            app.hosts.toggle_project(&server, p);
        }
        Item::Other => {}
    }
}

/// The server's agents asked to show these pages: each is answered at
/// once, as this machine's are ([`crate::external::browser`]), and opens
/// at the port forwarded here; one without a page opens the agent's last.
pub fn requested(
    app: &mut crate::app::App,
    server: &ServerId,
    opens: &[rampant_protocol::OpenBrowser],
    out: &mut Out,
) {
    for open in opens {
        if let Some(call) = open.call {
            out.effect(AppEffect::Remote(Effect::BrowserReply {
                server: server.clone(),
                call,
                result: Ok(Default::default()),
            }));
        }
        let Some(s) = app.hosts.get_mut(server) else {
            continue;
        };
        let name = s.name().to_owned();
        let url = match &open.url {
            Some(url) => {
                let url = url.as_str().to_owned();
                s.pages.insert(open.session, url.clone());
                url
            }
            None => match s.pages.get(&open.session) {
                Some(url) => url.clone(),
                None => {
                    out.message(Tone::Plain, format!("No page yet of the agent on {name}"));
                    continue;
                }
            },
        };
        open_url(server, &name, url, out);
    }
}

/// Tells the views shown of `server` `what`, outside the app's loop;
/// returns the effects they ask.
pub fn tell(app: &mut crate::app::App, server: ServerId, what: What) -> Vec<AppEffect> {
    let news = News { server, what };
    let mut out = Out::default();
    let now = std::time::Instant::now();
    app.each_view(now, &mut out, |view, ctx, out| {
        view.server_news(ctx, &news, out)
    });
    app.apply(out)
}
