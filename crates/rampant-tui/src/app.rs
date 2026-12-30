//! The app's state and how events change it, without I/O.
//!
//! [`App::update`] takes one [`Event`] and returns the [`Effect`]s for the
//! runtime to carry out against rampantd; [`App::flush`], after a batch of
//! rampantd's events, takes in what they changed. Drawing reads the state
//! ([`crate::ui::render`]). The runtime hands back what only it learns:
//! the handle a topic was subscribed under ([`App::subscribed`]) and the
//! ID a fetch went under ([`App::fetch_sent`]).
//!
//! What the main area shows follows the `Workspace` topic ([`crate::shell`]):
//! the selected worktree's active tab, a view per pane ([`App::panes`]),
//! else [`App::main`] by itself.

use std::time::{Duration, Instant};

use rampant_client::sync::state::refusal_text;
use rampant_client::{ConnState, Incompatible, Showing, TopicHandle};
use rampant_keymap::{Cmd, Keymap};
use rampant_model::ActionId;
use rampant_protocol::{Action, AppConfig, FetchId, FetchReq, Refusal, SubId, Topic};
use rampant_view::workspace::Selection;

use crate::event::Event;
use crate::keys::{self, Local, Prefix, Resolved};
use crate::shell::{Panes, Shell};
use crate::sidebar::{Item, Sidebar};
use crate::status::{Messages, Tone};
use crate::sync::{APP_TOPICS, Sync};
use crate::theme::{self, Depth, Theme};
use crate::views::{Ctx, Env, Home, Key, Out, Ui, View};

/// How often a spinner in view turns.
const SPIN: Duration = Duration::from_millis(100);

/// What the runtime does for the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Subscribes the topic and hands its handle to [`App::subscribed`].
    Subscribe(Topic),
    Unsubscribe(TopicHandle),
    /// Subscribes the handle's topic again: its view lost the thread.
    Resync {
        handle: TopicHandle,
        sub: SubId,
    },
    /// Sends the action under `id`; its result comes back as an `Ack`.
    Act {
        id: ActionId,
        action: Action,
    },
    /// Sends the fetch and hands its ID to [`App::fetch_sent`].
    Fetch(FetchReq),
    /// Connects again now, after a refusal or while waiting to.
    Retry,
    /// Puts the text on the clipboard of the terminal the TUI runs in
    /// (OSC 52).
    Copy(String),
    /// Rings the bell of the terminal the TUI runs in.
    Bell,
    /// Tells rampantd what the TUI shows, which it doesn't remove on merge.
    Showing(Showing),
    /// Tells rampantd where the user is, for the status items that ask.
    StatusFocus(rampant_model::status_bar::Focus),
    /// Tells rampantd the terminal gained focus: a hint to refresh what it
    /// reads from elsewhere.
    Focused,
    /// Asks the terminal the TUI runs in to post a desktop notification
    /// (OSC 9 or 777).
    Notify(crate::notify::Note),
    /// Has rampantd sample what it names often, until told otherwise.
    WatchJobs(rampant_client::JobsWatch),
    /// Something for a registered server's client ([`crate::remote`]).
    Remote(crate::remote::Effect),
    /// Lets go of rampantd until [`Effect::Resume`], so it sees the UI gone,
    /// as handing it over to a new build needs.
    Pause,
    /// Connects to rampantd again after [`Effect::Pause`].
    Resume,
    /// Runs a program on the terminal, the TUI suspended until it ends: the
    /// editor on the config file, a pager on a log.
    Run(crate::diagnostics::External),
    /// Asks for the page before the held timeline topic's first rows.
    LoadOlder(Topic),
    /// Opens a web page in the system's browser, on a real terminal.
    OpenUrl(String),
    /// Answers an agent's request to show a page ([`crate::external::browser`]).
    BrowserReply {
        call: u64,
        result: Result<rampant_protocol::BrowserReply, String>,
    },
}

/// Why the app ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// rampantd refused the connection for good: another window holds
    /// the channel's UI.
    Refused(String),
    /// To start again from disk: a newer build is installed.
    Relaunch,
}

/// Where the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Main,
}

/// How the app starts: what only the environment tells.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    pub depth: Depth,
    /// The terminal's background is light, for `ui.theme: system`.
    pub light: bool,
}

pub struct App {
    /// The channel's files and the loop's waker, for views.
    pub env: Env,
    pub sync: Sync,
    /// The registered servers and what each one's rampantd sent.
    pub hosts: crate::remote::Hosts,
    pub sidebar: Sidebar,
    pub theme: Theme,
    pub keymap: Keymap,
    pub prefix: Prefix,
    pub messages: Messages,
    /// The window's shell: the layout, what it shows, what it tells
    /// rampantd.
    pub shell: Shell,
    /// The views of the shown tab's panes.
    pub panes: Panes,
    /// What the main area shows by itself, out of every tab: the home
    /// page, or what [`Shell::loose`] shows.
    pub main: Box<dyn View>,
    pub(crate) main_topics: Vec<Topic>,
    /// The sidebar item the loose main view shows, if it shows one.
    pub opened: Option<Item>,
    /// The changes panel beside the main area ([`crate::changes::side`]).
    pub changes: Option<crate::changes::side::Side>,
    /// What is open over everything, taking the keyboard.
    pub overlay: Option<Box<dyn View>>,
    overlay_topics: Vec<Topic>,
    pub focus: Focus,
    pub sidebar_shown: bool,
    /// The commands last run from the palette.
    pub palette: crate::palette::Recent,
    /// Banners and sounds.
    pub notifier: crate::notify::Notifier,
    /// What the status bar keeps between draws.
    pub status: crate::status::Status,
    /// A theme shown over the configured one: the picker's, or one being
    /// written.
    pub themes: crate::themes::Held,
    /// What is handed to other programs: pages, links ([`crate::external`]).
    pub external: crate::external::State,
    setup: Setup,
    /// The config the keymap and theme were made from.
    config: Option<AppConfig>,
    exit: Option<Exit>,
    dirty: bool,
}

impl App {
    /// The app before it heard from rampantd, and the subscriptions it
    /// starts with.
    pub fn new(setup: Setup) -> (Self, Vec<Effect>) {
        let mut app = Self {
            env: Env::default(),
            sync: Sync::default(),
            hosts: Default::default(),
            sidebar: Sidebar::default(),
            theme: Theme::new(theme::configured(None, setup.light), setup.depth),
            keymap: Keymap::default(),
            prefix: Prefix::default(),
            messages: Messages::default(),
            shell: Shell::default(),
            panes: Panes::default(),
            main: Box::new(Home),
            main_topics: Vec::new(),
            opened: None,
            changes: None,
            overlay: None,
            overlay_topics: Vec::new(),
            focus: Focus::Sidebar,
            sidebar_shown: true,
            palette: Default::default(),
            notifier: Default::default(),
            status: Default::default(),
            themes: Default::default(),
            external: Default::default(),
            setup,
            config: None,
            exit: None,
            dirty: true,
        };
        app.env.light = setup.light;
        let effects = (APP_TOPICS.iter().chain(&crate::status::TOPICS))
            .filter_map(|t| app.sync.hold(t.clone()))
            .collect();
        (app, effects)
    }

    /// Why the app ended, once it has.
    pub fn exit(&self) -> Option<&Exit> {
        self.exit.as_ref()
    }

    /// Draws everything again next turn, as after another program had the
    /// terminal.
    pub fn redraw(&mut self) {
        self.dirty = true;
    }

    /// Carries out what `out` asks of the UI, from outside any event, and
    /// returns its effects.
    pub fn apply(&mut self, out: Out) -> Vec<Effect> {
        self.finish(out, Instant::now())
    }

    /// Whether something changed since the last draw; clears it.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// When the loop should wake by itself next: a message or the undo
    /// toast going, a spinner turning.
    pub fn deadline(&self) -> Option<Instant> {
        let now_ms = rampant_view::sidebar::now_ms();
        let spinning = (self.sidebar.rows().iter()).any(|r| match &r.kind {
            crate::sidebar::RowKind::Agent { glyph, .. } => {
                *glyph == rampant_view::sidebar::StatusGlyph::Running
            }
            // A merge's spinner and clock turn; a landed count goes.
            crate::sidebar::RowKind::Card { merge, landed, .. } => {
                merge.as_ref().is_some_and(|m| m.row.active())
                    || landed
                        .as_ref()
                        .is_some_and(|l| l.until_ms.is_some() && l.shows(now_ms))
            }
            _ => false,
        });
        let undo = (self.shell.focus_actions.undo_offer()).map(|o| o.expires);
        let toast = crate::shell::toast::deadline(self);
        // A line's clock reads differently.
        let clock = (self.sidebar.next_change(now_ms))
            .map(|at| Instant::now() + Duration::from_millis((at - now_ms).max(0) as u64));
        [
            self.messages.deadline(),
            self.notifier.next_due(),
            undo,
            toast,
            clock,
            spinning.then(|| Instant::now() + SPIN),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// What views may read, `focused` for the one that has the keyboard.
    pub(crate) fn ctx(&self, focused: bool, now: Instant) -> Ctx<'_> {
        Ctx {
            env: &self.env,
            sync: &self.sync,
            sidebar: &self.sidebar.model,
            theme: &self.theme,
            keymap: &self.keymap,
            hosts: &self.hosts,
            focused,
            now,
        }
    }

    /// The runtime subscribed `topic` under `handle`.
    pub fn subscribed(&mut self, topic: Topic, handle: TopicHandle) -> Option<Effect> {
        self.sync.subscribed(topic, handle)
    }

    /// The runtime sent `req` as `id`.
    pub fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(overlay) = &mut self.overlay {
            overlay.fetch_sent(id, req);
        }
        self.main.fetch_sent(id, req);
        self.env.handoffs.fetch_sent(id, req);
        crate::notify::fetch_sent(self, id, req);
        self.shell.work.fetch_sent(id, req);
        crate::shell::recent::fetch_sent(self, id, req);
        crate::shell::worktree_log::fetch_sent(self, id, req);
        crate::changes::side::fetch_sent(self, id, req);
        for view in self.panes.views_mut() {
            view.fetch_sent(id, req);
        }
    }

    pub fn update(&mut self, event: Event, now: Instant) -> Vec<Effect> {
        let mut out = Out::default();
        match event {
            Event::Key(key) => self.on_key(&key, now, &mut out),
            Event::Paste(text) => self.on_paste(&text, now, &mut out),
            Event::Mouse(mouse) => {
                if crate::terminal::mouse::route(self, &mouse, now, &mut out) {
                    self.dirty = true;
                } else if let Some(key) = crate::terminal::mouse::wheel_key(&mouse) {
                    self.on_key(&key, now, &mut out);
                }
            }
            Event::Resize(..) => self.dirty = true,
            Event::Focus(gained) => {
                self.dirty = true;
                self.notifier.active = gained;
                if gained {
                    out.effect(Effect::Focused);
                }
            }
            Event::Sync(event) => {
                if let Some(desync) = self.sync.apply(event) {
                    out.effect(Effect::Resync {
                        handle: desync.handle,
                        sub: desync.sub,
                    });
                }
            }
            Event::SyncClosed => {}
            Event::Remote(event) => crate::remote::on_event(self, event, now, &mut out),
            Event::Links(links) => crate::external::links::handed(self, links),
            Event::Tick => {
                crate::updates::poll(self, now, &mut out);
                self.dirty |= self.messages.expire(now);
                let offered = self.shell.focus_actions.undo_offer().is_some();
                self.shell.focus_actions.expire(now);
                self.dirty |= offered != self.shell.focus_actions.undo_offer().is_some();
                self.dirty |= self.shell.toasts.expire(now);
                // A spinner turns.
                self.dirty |= self.deadline().is_some_and(|d| d <= now + SPIN);
                crate::notify::tick(self, now, &mut out);
            }
            // The views hear it when the batch is flushed.
            Event::Wake => {}
        }
        if let Some(mut overlay) = self.overlay.take() {
            self.dirty |= overlay.poll(&self.ctx(true, now), &mut out);
            self.overlay = Some(overlay);
        }
        self.finish(out, now)
    }

    /// Takes in what the last batch of rampantd's events changed.
    pub fn flush(&mut self, now: Instant) -> Vec<Effect> {
        let mut out = Out::default();
        if self.env.waker.take() {
            self.dirty = true;
            self.each_view(now, &mut out, |view, ctx, out| view.woken(ctx, out));
            crate::updates::poll(self, now, &mut out);
        }
        let (changes, topics) = self.sync.take_changes();
        if changes.status || !topics.is_empty() {
            self.dirty = true;
        }
        let app_wide = |t: &Topic| APP_TOPICS.contains(t);
        if topics.iter().any(app_wide) {
            self.apply_config();
            if let Some(index) = self.sync.index() {
                let workspace = self.sync.workspace();
                self.sidebar.rebuild(index, workspace);
            }
            // A window of another profile chosen opens once that profile
            // is the active one.
            let active = self.sync.workspace().and_then(|w| w.profile.clone());
            if let Some((profile, item)) = self.sidebar.jump.take() {
                match active.as_deref() == Some(profile.as_str()) {
                    true => {
                        out.ui(crate::views::Ui::Select(item));
                        out.ui(crate::views::Ui::FocusMain);
                    }
                    false => self.sidebar.jump = Some((profile, item)),
                }
            }
        }
        if !topics.is_empty() {
            self.each_view(now, &mut out, |view, ctx, out| {
                view.changed(ctx, &topics, out)
            });
        }
        for waiting in &changes.merges_waiting {
            crate::worktree::merge_waiting(self, waiting, &mut out);
        }
        for (id, result) in &changes.acks {
            if self.shell_acked(*id, result, now, &mut out)
                || crate::terminal::command::acked(self, *id, result, &mut out)
            {
                continue;
            }
            if self.themes.acked(*id, result) {
                self.apply_theme();
            }
            self.each_view(now, &mut out, |view, ctx, out| {
                view.acked(ctx, *id, result, out)
            });
        }
        self.status.sampled(crate::status::bar::jobs(&self.sync));
        if topics.contains(&Topic::Jobs {}) {
            let now_ms = rampant_view::sidebar::now_ms();
            self.dirty |= (self.sidebar).jobs(crate::status::bar::jobs(&self.sync), now_ms);
        }
        crate::notify::flush(self, &changes.edges, now, &mut out);
        for (id, body) in &changes.fetches {
            crate::notify::fetched(self, *id, body, &mut out);
            if crate::worktree::fetched(self, *id, body, &mut out)
                || crate::terminal::command::fetched(self, *id, body, &mut out)
            {
                continue;
            }
            if crate::shell::recent::fetched(self, *id, body)
                || crate::shell::worktree_log::fetched(self, *id, body)
            {
                self.dirty = true;
                continue;
            }
            self.each_view(now, &mut out, |view, ctx, out| {
                view.fetched(ctx, *id, body, out)
            });
        }
        crate::sidebar::stop::flush(self, &mut out);
        self.dirty |= crate::remote::flush(self, now, &mut out);
        crate::external::browser::requested(self, &changes.browsers, &mut out);
        crate::external::links::flush(self, &mut out);
        if let ConnState::Incompatible(reason @ Incompatible::Refused(Refusal::UiLocked {})) =
            self.sync.state().conn()
        {
            self.exit = Some(Exit::Refused(refusal_text(reason)));
        }
        self.finish(out, now)
    }

    /// The pane that has the keyboard while the main area does: the shown
    /// tab's selected pane, if it has a view; `None` for the main view.
    pub(crate) fn focused_pane(&self) -> Option<Selection> {
        let shows = self
            .shown_window()
            .and_then(|(_, w)| w.root.binding(w.selected).map(Selection::from))?;
        self.panes.get(shows).is_some().then_some(shows)
    }

    /// Runs `f` on the view that has the keyboard while the main area
    /// does, with its context.
    fn with_focused<R>(&mut self, now: Instant, f: impl FnOnce(&mut dyn View, &Ctx) -> R) -> R {
        if crate::changes::side::has_keys(self) {
            let mut side = self.changes.take().expect("checked");
            let r = f(&mut side.view, &self.ctx(true, now));
            if self.changes.is_none() {
                self.changes = Some(side);
            }
            return r;
        }
        // Asked before the panes are taken out, as it looks among them.
        let shown = self.focused_pane();
        let mut panes = std::mem::take(&mut self.panes);
        let r = match shown {
            Some(shows) => {
                let view = panes.get_mut(shows).expect("a pane");
                f(view.as_mut(), &self.ctx(true, now))
            }
            None => {
                let mut main = std::mem::replace(&mut self.main, Box::new(Home));
                let r = f(main.as_mut(), &self.ctx(true, now));
                self.main = main;
                r
            }
        };
        self.panes = panes;
        r
    }

    /// Runs `f` on the overlay, the main view and each pane's in turn,
    /// each with its context.
    pub(crate) fn each_view(
        &mut self,
        now: Instant,
        out: &mut Out,
        mut f: impl FnMut(&mut dyn View, &Ctx, &mut Out),
    ) {
        let focus = self.focus;
        let focused_pane = self.focused_pane();
        let side_keys = crate::changes::side::has_keys(self);
        let mut main = std::mem::replace(&mut self.main, Box::new(Home));
        let mut side = self.changes.take();
        let mut overlay = self.overlay.take();
        let mut panes = std::mem::take(&mut self.panes);
        if let Some(overlay) = &mut overlay {
            f(overlay.as_mut(), &self.ctx(true, now), out);
        }
        let main_focused = overlay.is_none() && focus == Focus::Main;
        if let Some(side) = &mut side {
            f(
                &mut side.view,
                &self.ctx(main_focused && side_keys, now),
                out,
            );
        }
        let main_focused = main_focused && !side_keys;
        f(
            main.as_mut(),
            &self.ctx(main_focused && focused_pane.is_none(), now),
            out,
        );
        // Each pane's view by what it shows, the order not to matter.
        for (shows, view) in panes.iter_mut() {
            let focused = main_focused && focused_pane == Some(shows);
            f(view.as_mut(), &self.ctx(focused, now), out);
        }
        self.main = main;
        self.overlay = overlay;
        self.panes = panes;
        if self.changes.is_none() {
            self.changes = side;
        }
    }

    /// Makes the keymap and the theme of the config rampantd sent, when it
    /// changed.
    fn apply_config(&mut self) {
        let config = self.sync.workspace().and_then(|w| w.config.as_ref());
        if config == self.config.as_ref() {
            return;
        }
        self.keymap = config.map_or_else(Keymap::default, |c| Keymap::new(&c.interaction));
        self.themes
            .configured(theme::configured(config, self.setup.light));
        self.config = config.cloned();
        self.apply_theme();
        self.prefix.disarm();
        self.dirty = true;
    }

    /// Draws with the theme shown over the configured one, else the
    /// configured one.
    fn apply_theme(&mut self) {
        let configured = theme::configured(self.config.as_ref(), self.setup.light);
        let id = self.themes.shown().unwrap_or(configured);
        if id != self.theme.id() {
            self.theme = Theme::new(id, self.setup.depth);
            self.dirty = true;
        }
    }

    /// Whether the terminal's background is light, for `ui.theme: system`.
    pub fn light(&self) -> bool {
        self.setup.light
    }

    /// The popups the config defines, for the card.
    pub fn popups(&self) -> std::collections::BTreeMap<String, rampant_model::config::Popup> {
        (self.config.as_ref())
            .map(|c| c.interaction.popups.clone())
            .unwrap_or_default()
    }

    /// The config's `popup_sizes`, which popups' sizes may name.
    pub fn popup_sizes(&self) -> std::collections::BTreeMap<String, rampant_model::config::Dims> {
        (self.config.as_ref())
            .map(|c| c.interaction.popup_sizes.clone())
            .unwrap_or_default()
    }

    fn on_key(&mut self, event: &crossterm::event::KeyEvent, now: Instant, out: &mut Out) {
        let Some(pressed) = keys::pressed(event) else {
            return;
        };
        self.dirty = true;
        let key = Key {
            event,
            pressed: &pressed,
        };
        let armed = self.prefix.is_armed();
        let is_prefix = (self.keymap.prefix_key.as_deref()).is_some_and(|k| keys::is(&pressed, k));
        // An overlay is modal: it takes every key but the prefix's.
        if !armed && !is_prefix && self.overlay.is_some() {
            let mut overlay = self.overlay.take().expect("checked");
            let took = overlay.key(&self.ctx(true, now), &key, out);
            self.overlay = Some(overlay);
            if !took && keys::is(&pressed, "escape") {
                out.ui(Ui::Close);
            }
            return;
        }
        match self.prefix.resolve(&self.keymap, &pressed) {
            Resolved::Run(cmd) => self.command(cmd, now, out),
            Resolved::Armed => {}
            Resolved::Disarmed { unbound } => {
                if let Some(key) = unbound {
                    let prefix = self.keymap.prefix_label();
                    out.message(Tone::Plain, format!("{prefix} {key} does nothing"));
                }
            }
            Resolved::Unbound => {
                // A chat or terminal on its way takes what is typed.
                if self.typed_ahead(crate::shell::type_ahead::Typed::Key(*event)) {
                    return;
                }
                if self.focus == Focus::Main {
                    let took = self.with_focused(now, |view, ctx| view.key(ctx, &key, out));
                    if took {
                        return;
                    }
                }
                let sidebar = self.focus == Focus::Sidebar && self.sidebar_shown;
                if sidebar && crate::remote::sidebar_key(self, &pressed, now, out) {
                    return;
                }
                if sidebar && crate::attention::sidebar_key(self, &pressed, out) {
                    return;
                }
                if sidebar && crate::shell::commands::sidebar_key(self, &pressed, now, out) {
                    return;
                }
                if sidebar && crate::external::sidebar_key(&pressed, out) {
                    return;
                }
                // The undo key past every view that keeps it.
                let undo = keys::is(&pressed, "u") || keys::is(&pressed, "ctrl-z");
                if undo && crate::shell::toast::undo_latest(self, now, out) {
                    return;
                }
                if let Some(local) = keys::local(&pressed) {
                    self.local(local, out);
                }
            }
        }
    }

    /// A key, as if pressed now.
    pub(crate) fn key_event(
        &mut self,
        event: &crossterm::event::KeyEvent,
        now: Instant,
        out: &mut Out,
    ) {
        self.on_key(event, now, out);
    }

    /// A paste, as if made now.
    pub(crate) fn paste_event(&mut self, text: &str, now: Instant, out: &mut Out) {
        self.on_paste(text, now, out);
    }

    fn on_paste(&mut self, text: &str, now: Instant, out: &mut Out) {
        if self.typed_ahead(crate::shell::type_ahead::Typed::Paste(text.to_owned())) {
            return;
        }
        let took = if let Some(mut overlay) = self.overlay.take() {
            overlay.paste(&self.ctx(true, now), text, out);
            self.overlay = Some(overlay);
            // An overlay is modal: a paste it leaves goes nowhere else.
            true
        } else if self.focus == Focus::Main {
            self.with_focused(now, |view, ctx| view.paste(ctx, text, out))
        } else {
            false
        };
        // A Rampant link pasted where nothing takes text goes where it
        // points.
        if !took {
            crate::external::links::pasted(self, text, out);
        }
        self.dirty = true;
    }

    /// The TUI's own keys.
    fn local(&mut self, local: Local, out: &mut Out) {
        let sidebar = self.focus == Focus::Sidebar && self.sidebar_shown;
        match local {
            Local::Quit => out.ui(Ui::Quit),
            Local::Up if sidebar => self.sidebar.step(-1),
            Local::Down if sidebar => self.sidebar.step(1),
            Local::Top if sidebar => self.sidebar.first(),
            Local::Bottom if sidebar => self.sidebar.last(),
            Local::Open if sidebar => crate::shell::commands::enter(self, out),
            Local::SwapFocus => {
                self.focus = match self.focus {
                    Focus::Sidebar => Focus::Main,
                    Focus::Main if self.sidebar_shown => Focus::Sidebar,
                    Focus::Main => Focus::Main,
                };
            }
            Local::Back if self.sidebar_shown => self.focus = Focus::Sidebar,
            _ => {}
        }
    }

    /// Opens `item` as the sidebar does: an agent or shell in its tab, a
    /// worktree's tabs; a project folds or unfolds instead.
    pub(crate) fn open_item(&mut self, item: Item, out: &mut Out) {
        match item {
            Item::Session(_) | Item::Shell(_) => {
                let selection = item.selection().expect("a line");
                self.show(selection, out);
            }
            Item::Worktree(worktree) => self.select_worktree(worktree, out),
            // Going to a project shows its work; Enter on its row folds it
            // (`shell::commands::enter`).
            Item::Project(id) => self.sidebar.unfold(&id),
            Item::Other => {}
        }
    }

    /// Shows `view` by itself in the main area, holding its topics and
    /// letting go of the last one's.
    pub(crate) fn set_main(&mut self, view: Box<dyn View>, out: &mut Out) {
        let topics = view.topics();
        for topic in &topics {
            out.effects.extend(self.sync.hold(topic.clone()));
        }
        for topic in std::mem::take(&mut self.main_topics) {
            out.effects.extend(self.sync.release(&topic));
        }
        if view.takes_focus() {
            self.focus = Focus::Main;
        }
        let focused = self.overlay.is_none() && self.focus == Focus::Main;
        let mut old = std::mem::replace(&mut self.main, Box::new(Home));
        old.closed(&self.ctx(focused, Instant::now()), out);
        let mut view = view;
        view.opened(&self.ctx(focused, Instant::now()), out);
        self.main = view;
        self.main_topics = topics;
    }

    fn set_overlay(&mut self, view: Option<Box<dyn View>>, out: &mut Out) {
        // A theme the overlay showed goes with it.
        self.themes.apply(crate::themes::Preview::Restore);
        self.apply_theme();
        let topics = view.as_ref().map(|v| v.topics()).unwrap_or_default();
        for topic in &topics {
            out.effects.extend(self.sync.hold(topic.clone()));
        }
        for topic in std::mem::take(&mut self.overlay_topics) {
            out.effects.extend(self.sync.release(&topic));
        }
        if let Some(mut old) = self.overlay.take() {
            old.closed(&self.ctx(true, Instant::now()), out);
        }
        let mut view = view;
        if let Some(view) = &mut view {
            view.opened(&self.ctx(true, Instant::now()), out);
        }
        self.overlay = view;
        self.overlay_topics = topics;
    }

    /// Runs `cmd`: the overlay's or the focused view's if one handles it,
    /// else the app's own; one the TUI doesn't have yet says so.
    pub(crate) fn command(&mut self, cmd: Cmd, now: Instant, out: &mut Out) {
        let mut handled = false;
        if let Some(mut overlay) = self.overlay.take() {
            handled = overlay.command(&self.ctx(true, now), cmd, out);
            self.overlay = Some(overlay);
        }
        if !handled {
            let focused = self.overlay.is_none() && self.focus == Focus::Main;
            handled = self.with_focused(now, |view, ctx| {
                let ctx = Ctx { focused, ..*ctx };
                view.command(&ctx, cmd, out)
            });
        }
        if !handled
            && !crate::changes::side::command(self, cmd, out)
            && !crate::commands::run(self, cmd, out)
        {
            let name = self.keymap.name_of(cmd);
            out.message(Tone::Plain, format!("{name} is not in the TUI yet"));
        }
    }

    /// Puts the sidebar's cursor on `item` and opens it.
    pub(crate) fn select_and_open(&mut self, item: Item, out: &mut Out) {
        self.sidebar.select(item.clone());
        self.open_item(item, out);
    }

    /// Applies what views asked of the UI and returns the effects.
    fn finish(&mut self, mut out: Out, now: Instant) -> Vec<Effect> {
        self.apply_ui(&mut out, now);
        self.settle(&mut out);
        crate::changes::side::follow(self, &mut out);
        self.apply_ui(&mut out, now);
        if self.deliver_typed(now, &mut out) {
            self.apply_ui(&mut out, now);
            self.settle(&mut out);
            self.apply_ui(&mut out, now);
        }
        self.keep_place(&mut out);
        self.apply_ui(&mut out, now);
        crate::terminal::marks::update(self);
        self.watch_jobs(&mut out);
        out.effects
    }

    /// Tells rampantd what the open views want sampled often, when that
    /// changed.
    fn watch_jobs(&mut self, out: &mut Out) {
        let watch = (self.overlay.as_ref())
            .and_then(|v| v.jobs_watch())
            .or_else(|| self.main.jobs_watch())
            .unwrap_or_default();
        if self.status.watching.clone().unwrap_or_default() != watch {
            self.status.watching = Some(watch.clone());
            out.effect(Effect::WatchJobs(watch));
        }
    }

    fn apply_ui(&mut self, out: &mut Out, now: Instant) {
        // Applying a change may ask for more.
        while !out.ui.is_empty() {
            for ui in std::mem::take(&mut out.ui) {
                self.dirty = true;
                match ui {
                    Ui::Open(view) => {
                        self.opened = None;
                        self.shell.awaiting = None;
                        self.set_main(view, out);
                        self.shell.loose = true;
                    }
                    Ui::Overlay(view) => self.set_overlay(Some(view), out),
                    Ui::Close => self.set_overlay(None, out),
                    Ui::FocusSidebar if self.sidebar_shown => self.focus = Focus::Sidebar,
                    Ui::FocusSidebar => {}
                    Ui::FocusMain => self.focus = Focus::Main,
                    Ui::Select(item) => self.select_and_open(item, out),
                    Ui::Shell(pick) => self.pick(pick, now, out),
                    Ui::Message(tone, text) => self.messages.show(tone, text, now),
                    Ui::Toast(text, offer) => {
                        (self.shell.toasts).offer(crate::shell::toast::Toast::new(text, offer, now))
                    }
                    Ui::Command(cmd) => self.command(cmd, now, out),
                    Ui::Seek(found) => {
                        let focused = self.overlay.is_none() && self.focus == Focus::Main;
                        let mut main = std::mem::replace(&mut self.main, Box::new(Home));
                        main.seek(&self.ctx(focused, now), found, out);
                        self.main = main;
                    }
                    Ui::Paste(text) => {
                        self.focus = Focus::Main;
                        let mut main = std::mem::replace(&mut self.main, Box::new(Home));
                        main.paste(&self.ctx(true, now), &text, out);
                        self.main = main;
                    }
                    Ui::Banners(on) => crate::attention::set_banners(self, on, now, out),
                    Ui::Remote(request) => crate::remote::request(self, request, now, out),
                    Ui::Theme(preview) => {
                        self.themes.apply(preview);
                        self.apply_theme();
                    }
                    Ui::Quit => self.exit = Some(Exit::Quit),
                    Ui::Relaunch => self.exit = Some(Exit::Relaunch),
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::{connect, connect_with, project, session, sid, worktree};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rampant_protocol::layout::LayoutAction;
    use rampant_protocol::{ProjectId, SessionStatus};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    /// An app connected to a rampantd that lists `rows`.
    pub(crate) fn connected(rows: Vec<rampant_protocol::Row>) -> App {
        connected_with(rows, Vec::new())
    }

    /// [`connected`], the `Workspace` with `workspace`'s rows.
    pub(crate) fn connected_with(
        rows: Vec<rampant_protocol::Row>,
        workspace: Vec<rampant_protocol::Row>,
    ) -> App {
        let (mut app, effects) = App::new(Setup::default());
        assert_eq!(
            effects,
            [
                Effect::Subscribe(Topic::Index {}),
                Effect::Subscribe(Topic::Workspace {}),
                Effect::Subscribe(Topic::Jobs {}),
                Effect::Subscribe(Topic::StatusBar {}),
            ]
        );
        app.subscribed(Topic::Index {}, TopicHandle(1));
        app.subscribed(Topic::Workspace {}, TopicHandle(2));
        let now = Instant::now();
        for event in connect_with(
            TopicHandle(1),
            TopicHandle(2),
            rows,
            &["p1"],
            None,
            workspace,
        ) {
            // Before the views are in, nothing but what is shown is told,
            // and the topics of the chats shown held.
            let effects = app.update(Event::Sync(event), now);
            assert!(
                (effects.iter()).all(|e| matches!(e, Effect::Showing(_) | Effect::Subscribe(_))),
                "{effects:?}"
            );
        }
        app.flush(now);
        app
    }

    pub(crate) fn rows() -> Vec<rampant_protocol::Row> {
        vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
            session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
            session(
                2,
                Some(("p1", "/a")),
                "write docs",
                SessionStatus::Working {},
            ),
        ]
    }

    #[test]
    fn a_project_with_live_work_is_kept_in_the_sidebar_once() {
        let (mut app, _) = App::new(Setup::default());
        app.subscribed(Topic::Index {}, TopicHandle(1));
        app.subscribed(Topic::Workspace {}, TopicHandle(2));
        let now = Instant::now();
        let mut effects = Vec::new();
        for event in connect_with(TopicHandle(1), TopicHandle(2), rows(), &[], None, vec![]) {
            effects.extend(app.update(Event::Sync(event), now));
        }
        effects.extend(app.flush(now));
        // Asked again on the next change, it isn't sent twice.
        effects.extend(app.update(Event::Tick, now));
        effects.extend(app.flush(now));
        let kept: Vec<_> = (effects.iter())
            .filter_map(|e| match e {
                Effect::Act {
                    action: Action::KeepSidebarProjects { projects },
                    ..
                } => Some(projects.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(kept, [vec![ProjectId("p1".into())]], "{effects:?}");
    }

    #[test]
    fn the_sidebar_is_built_once_rampantd_sends_the_index() {
        let app = connected(rows());
        assert!(app.sync.state().connected());
        let mut titles: Vec<_> = app.sidebar.model.agents().map(|s| &s.title).collect();
        titles.sort();
        assert_eq!(titles, ["fix the bug", "write docs"]);
    }

    #[test]
    fn arrows_move_the_selection_and_enter_opens_it() {
        let mut app = connected(rows());
        let now = Instant::now();
        // The project, its main worktree's card, then its agents.
        app.update(key(KeyCode::Down), now);
        assert!(matches!(app.sidebar.selected(), Some(Item::Worktree(_))));
        app.update(key(KeyCode::Down), now);
        assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(1))));
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(2))));
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.sidebar.selected(), Some(Item::Session(sid(1))));
        assert_eq!(app.opened, None);
        let effects = app.update(key(KeyCode::Enter), now);
        // It shows by itself until rampantd puts it in a tab, which it is
        // asked to.
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
        assert!(app.shell.loose);
        let opens = effects.iter().any(|e| {
            matches!(e, Effect::Act { action: Action::Layout(LayoutAction::OpenAgent { session, .. }), .. } if *session == sid(1))
        });
        assert!(opens, "{effects:?}");
    }

    #[test]
    fn q_quits() {
        let mut app = connected(rows());
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            Instant::now(),
        );
        assert_eq!(app.exit(), Some(&Exit::Quit));
    }

    #[test]
    fn prefix_commands_navigate_the_sidebar() {
        let mut app = connected(rows());
        let now = Instant::now();
        // ⌃F ) is next-line, which opens what it reaches.
        app.update(ctrl('f'), now);
        assert!(app.prefix.is_armed());
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char(')'), KeyModifiers::SHIFT)),
            now,
        );
        assert!(!app.prefix.is_armed());
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
        // ⌃F l gives the pane the keyboard, ⌃F h the sidebar.
        app.update(ctrl('f'), now);
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.focus, Focus::Main);
        app.update(ctrl('f'), now);
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.focus, Focus::Sidebar);
    }

    #[test]
    fn a_terminal_command_with_no_terminal_says_what_to_do() {
        let mut app = connected(rows());
        let now = Instant::now();
        let mut out = Out::default();
        app.command(Cmd::TerminalAddToChat, now, &mut out);
        app.finish(out, now);
        let message = app.messages.current().map(|m| m.text.clone());
        assert_eq!(message.as_deref(), Some("Show a terminal first"));
        app.update(Event::Tick, now + crate::status::MESSAGE_FOR);
        assert!(app.messages.current().is_none());
    }

    #[test]
    fn the_card_opens_with_question_mark() {
        let mut app = connected(rows());
        let now = Instant::now();
        app.update(ctrl('f'), now);
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
            now,
        );
        assert!(app.prefix.card_open());
        app.update(key(KeyCode::Esc), now);
        assert!(!app.prefix.is_armed());
    }

    #[test]
    fn another_window_holding_the_channel_ends_the_app() {
        let (mut app, _) = App::new(Setup::default());
        let now = Instant::now();
        app.update(
            Event::Sync(rampant_client::Event::State(ConnState::Incompatible(
                Incompatible::Refused(Refusal::UiLocked {}),
            ))),
            now,
        );
        assert_eq!(app.exit(), None);
        app.flush(now);
        let Some(Exit::Refused(why)) = app.exit() else {
            panic!("{:?}", app.exit());
        };
        assert!(why.contains("Another Rampant window"), "{why}");
    }

    #[test]
    fn the_config_s_keys_replace_the_defaults() {
        let (mut app, _) = App::new(Setup::default());
        app.subscribed(Topic::Index {}, TopicHandle(1));
        app.subscribed(Topic::Workspace {}, TopicHandle(2));
        let mut config = crate::testing::app_config();
        config.interaction.keys.prefix_key = Some("ctrl-b".into());
        config.theme =
            rampant_model::config::ThemeSetting::Fixed(rampant_model::config::ThemeId::Nord);
        let now = Instant::now();
        for event in connect(
            TopicHandle(1),
            TopicHandle(2),
            rows(),
            &["p1"],
            Some(config),
        ) {
            app.update(Event::Sync(event), now);
        }
        app.flush(now);
        assert_eq!(app.keymap.prefix_key.as_deref(), Some("ctrl-b"));
        assert_eq!(app.theme.id(), rampant_model::config::ThemeId::Nord);
        app.update(ctrl('b'), now);
        assert!(app.prefix.is_armed());
    }

    #[test]
    fn opening_a_view_holds_its_topics_and_lets_go_of_the_last_one_s() {
        struct Holds(Topic);
        impl View for Holds {
            fn title(&self, _: &Ctx) -> String {
                String::new()
            }
            fn topics(&self) -> Vec<Topic> {
                vec![self.0.clone()]
            }
            fn render(&self, _: &Ctx, _: ratatui::layout::Rect, _: &mut ratatui::buffer::Buffer) {}
        }
        let mut app = connected(rows());
        let live = Topic::Live { session: sid(1) };
        let mut out = Out::default();
        app.set_main(Box::new(Holds(live.clone())), &mut out);
        assert_eq!(out.effects, [Effect::Subscribe(live.clone())]);
        assert_eq!(app.subscribed(live.clone(), TopicHandle(9)), None);
        let mut out = Out::default();
        app.set_main(Box::new(Home), &mut out);
        assert_eq!(out.effects, [Effect::Unsubscribe(TopicHandle(9))]);
    }
}
