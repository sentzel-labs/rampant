//! What the main pane shows, and what opens over everything: each is a
//! [`View`], in a file of its own here.
//!
//! The app holds one view in the main pane ([`App::main`](crate::app::App))
//! and at most one overlay over it ([`App::overlay`](crate::app::App)),
//! such as a palette or a dialog. A view:
//!
//! - names the topics it reads ([`View::topics`]), which the app holds
//!   while it is open, and hears when they change ([`View::changed`]);
//! - draws itself from what [`Ctx`] lends it ([`View::render`]);
//! - takes the keys no binding takes while it has the keyboard
//!   ([`View::key`]), pasted text, and the commands it handles before
//!   the app's own ([`View::command`]);
//! - says what it wants done through [`Out`]: I/O as [`Effect`]s for the
//!   runtime, and changes to the UI ([`Ui`]) for the app.
//!
//! [`open`] picks the main-pane view for a sidebar item; a new kind of
//! view adds a file here and an arm there.

mod home;
mod placeholder;

use std::time::Instant;

use crossterm::event::KeyEvent;
use rampant_keymap::{Cmd, Keymap, Pressed};
use rampant_model::ActionId;
use rampant_protocol::{ActResult, FetchBody, FetchError, FetchId, FetchReq, Topic};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use rampant_core::channel::ChannelPaths;

use crate::app::Effect;
use crate::event::Waker;
use crate::sidebar::{Item, SidebarModel};
use crate::status::Tone;
use crate::style::Styles;
use crate::sync::Sync;

pub use home::Home;
pub use placeholder::Placeholder;

/// What views may use of the world outside the app: the channel's files
/// and a [`Waker`] for their own threads. The defaults are of no channel
/// and no loop, as in unit tests.
#[derive(Clone, Debug, Default)]
pub struct Env {
    /// The channel rampantd and its shells run on; `None` without one.
    pub paths: Option<ChannelPaths>,
    pub waker: Waker,
    /// The registered servers as last heard of ([`crate::remote`]).
    pub hosts: crate::remote::Listing,
    /// Rampant updating itself: what the update sheet and the footer show.
    pub updates: crate::updates::Updates,
    /// Whether the terminal's background is light, which terminal panes
    /// tell their programs.
    pub light: bool,
    /// How many colours the terminal draws, for terminal panes' own.
    pub depth: crate::terminal::colors::Depth,
    /// How the terminal draws pictures ([`crate::external::picture`]).
    pub pictures: crate::external::picture::Pictures,
    /// What views hand each other: terminal texts for chats, popup results
    /// ([`crate::terminal::handoff`]).
    pub handoffs: crate::terminal::handoff::Handoffs,
    /// The files of the server whose agent, worktree or shell the view
    /// shows ([`crate::remote::OnServer`]); `None` for this machine's.
    pub server: Option<crate::remote::files::ServerFiles>,
}

/// What a view may read of the app while it draws or handles input.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub env: &'a Env,
    pub sync: &'a Sync,
    pub sidebar: &'a SidebarModel,
    pub styles: &'a Styles,
    pub keymap: &'a Keymap,
    /// The registered servers, whose views read a server's [`Sync`] in
    /// place of [`Self::sync`] ([`crate::remote::OnServer`]).
    pub hosts: &'a crate::remote::Hosts,
    /// Whether the view has the keyboard.
    pub focused: bool,
    pub now: Instant,
}

/// A key as the view gets it: crossterm's event, for a pane that passes
/// keys on as they are (a terminal), and the keymap's [`Pressed`], for one
/// that matches bindings or types text.
pub struct Key<'a> {
    pub event: &'a KeyEvent,
    pub pressed: &'a Pressed,
}

/// A change to the UI a view asks of the app.
pub enum Ui {
    /// Shows `view` in the main pane in place of the one there.
    Open(Box<dyn View>),
    /// Opens `view` over everything, taking the keyboard.
    Overlay(Box<dyn View>),
    /// Closes the overlay, if this view is it.
    Close,
    /// Gives the keyboard to the sidebar.
    FocusSidebar,
    /// Gives the keyboard to the main pane.
    FocusMain,
    /// Selects the item in the sidebar and opens it.
    Select(Item),
    /// Asks the shell to do what a menu, prompt or confirmation picked.
    Shell(crate::shell::Pick),
    /// A brief message in the footer.
    Message(Tone, String),
    /// A toast offering to undo what was just done
    /// ([`crate::shell::toast`]).
    Toast(String, crate::shell::toast::Offer),
    /// Runs the command as its key would, as the palette does.
    Command(Cmd),
    /// Has the main pane go to the message a search of past sessions
    /// found ([`View::seek`]), as after selecting the session it runs.
    Seek(rampant_view::intent::FoundMessage),
    /// Pastes the text into the main pane's view and gives it the
    /// keyboard, as files picked to attach go to its composer.
    Paste(String),
    /// Turns notification banners on or off ([`crate::notify`]).
    Banners(bool),
    /// Asks the registry of servers for a change ([`crate::remote`]).
    Remote(crate::remote::Request),
    /// Ends the TUI.
    Quit,
    /// Ends the TUI to start it again from disk, as a newer build.
    Relaunch,
}

/// What a view wants done, gathered while it handles something.
#[derive(Default)]
pub struct Out {
    pub effects: Vec<Effect>,
    pub ui: Vec<Ui>,
}

impl Out {
    pub fn effect(&mut self, effect: Effect) {
        self.effects.push(effect);
    }

    pub fn ui(&mut self, ui: Ui) {
        self.ui.push(ui);
    }

    /// Sends `action` under a fresh ID, which its result comes back with
    /// ([`View::acked`]).
    pub fn act(&mut self, action: rampant_protocol::Action) -> ActionId {
        let id = rampant_client::new_action_id();
        self.effects.push(Effect::Act { id, action });
        id
    }

    /// Asks `req`; its ID comes to [`View::fetch_sent`] and its result to
    /// [`View::fetched`].
    pub fn fetch(&mut self, req: FetchReq) {
        self.effects.push(Effect::Fetch(req));
    }

    pub fn message(&mut self, tone: Tone, text: impl Into<String>) {
        self.ui.push(Ui::Message(tone, text.into()));
    }
}

pub trait View {
    /// The pane's title, over it.
    fn title(&self, ctx: &Ctx) -> String;

    /// The topics it reads, held while it is open. Asked once, when it
    /// opens; a view whose topics change opens a new view in its place.
    fn topics(&self) -> Vec<Topic> {
        Vec::new()
    }

    /// It opened, in the main pane or over everything; its topics are
    /// held.
    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        let _ = (ctx, out);
    }

    /// It is about to close: another view takes its place, or it was an
    /// overlay that closed. Its topics are still held.
    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        let _ = (ctx, out);
    }

    /// A [`Waker`] from [`Ctx::env`] was woken: every open view hears it
    /// and looks whether its own work has something.
    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        let _ = (ctx, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer);

    /// Where the terminal's cursor goes, if the view shows one, as when
    /// text is typed into it.
    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let _ = (ctx, area);
        None
    }

    /// Shown over everything, its size inside its border, `(columns,
    /// rows)`, in a window of `window` cells, if it has one of its own, as
    /// a configured popup does; the overlay's usual size otherwise.
    fn overlay_size(&self, window: (u16, u16)) -> Option<(u16, u16)> {
        let _ = window;
        None
    }

    /// Whether `cmd` can run on what it shows, or why not, where it has a
    /// say of its own: a server's view says so of the server's worktree,
    /// which this machine's model doesn't list. `None` leaves it to the app.
    fn can_run(&self, ctx: &Ctx, cmd: Cmd) -> Option<Result<(), String>> {
        let _ = (ctx, cmd);
        None
    }

    /// What rampantd should sample often while it is open, as a list of
    /// processes wants ([`Effect::WatchJobs`]).
    fn jobs_watch(&self) -> Option<rampant_client::JobsWatch> {
        None
    }

    /// Whether it takes the keyboard when it opens, as a composer does.
    fn takes_focus(&self) -> bool {
        false
    }

    /// A key no binding took, while it has the keyboard. Returns whether
    /// it took the key; one it leaves goes to the TUI's own keys.
    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let _ = (ctx, key, out);
        false
    }

    /// A mouse event anywhere in the window; one over the view, or that
    /// goes on a gesture it began, is its to take. Returns whether it took
    /// it; a wheel no view takes is ↑ and ↓, as the terminal's alternate
    /// scroll sent before the TUI asked for the mouse.
    fn mouse(&mut self, ctx: &Ctx, event: &crossterm::event::MouseEvent, out: &mut Out) -> bool {
        let _ = (ctx, event, out);
        false
    }

    /// The terminal it shows, if it is a terminal pane.
    /// What the last TUI's place keeps of this view when it is the loose
    /// main view, if it can open again.
    fn shown(&self) -> Option<crate::shell::last_place::Shown> {
        None
    }

    fn terminal(&self) -> Option<rampant_model::TerminalId> {
        None
    }

    /// Text pasted while it has the keyboard. Returns whether it took it.
    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        let _ = (ctx, text, out);
        false
    }

    /// A command, before the app's own handlers, whether or not it has the
    /// keyboard. Returns whether it handled it.
    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        let _ = (ctx, cmd, out);
        false
    }

    /// Whether an approval waits on the user here, which the approve and
    /// deny commands answer from anywhere ([`crate::chat::reply_keys`]).
    fn approval_waits(&self, ctx: &Ctx) -> bool {
        let _ = ctx;
        false
    }

    /// `topics`, among those it holds or the app's, changed.
    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], out: &mut Out) {
        let _ = (ctx, topics, out);
    }

    /// An action's result. Every result comes to the open views; each
    /// looks for the IDs it sent.
    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let _ = (ctx, id, result, out);
    }

    /// Takes in what work of its own (a thread listing or searching
    /// files) found since; called after every event, the loop's ticks
    /// included. Returns whether it has more to draw.
    fn poll(&mut self, ctx: &Ctx, out: &mut Out) -> bool {
        let _ = (ctx, out);
        false
    }

    /// Goes to the message a search found, in the past session it runs,
    /// as a chat does. Returns whether it can.
    fn seek(
        &mut self,
        ctx: &Ctx,
        found: rampant_view::intent::FoundMessage,
        out: &mut Out,
    ) -> bool {
        let _ = (ctx, found, out);
        false
    }

    /// A fetch it asked for was sent as `id`.
    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        let _ = (id, req);
    }

    /// A fetch's result; as with [`Self::acked`], every one comes.
    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let _ = (ctx, id, body, out);
    }

    /// Something of a server's came: its topics changed, or a fetch a
    /// view sent it was sent or answered. Only a view of that server's
    /// ([`crate::remote::OnServer`]) looks.
    fn server_news(&mut self, ctx: &Ctx, news: &crate::remote::News, out: &mut Out) {
        let _ = (ctx, news, out);
    }
}

/// The main-pane view for `item`, selected in the sidebar.
pub fn open(item: &Item) -> Box<dyn View> {
    match item {
        Item::Session(id) => Box::new(crate::chat::ChatView::new(*id)),
        Item::Shell(id) => Box::new(crate::terminal::TerminalView::new(*id)),
        Item::Worktree(at) => Box::new(crate::changes::ChangesView::new(
            at.clone(),
            None,
            Some(item.clone()),
        )),
        Item::Project(id) => Box::new(Placeholder::Project(id.clone())),
        Item::Other => Box::new(Home),
    }
}
