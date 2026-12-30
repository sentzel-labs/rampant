//! The app's state and how events change it, without I/O.
//!
//! [`App::update`] takes one [`Event`] and returns the [`Effect`]s for the
//! runtime to carry out against rampantd; [`App::flush`], after a batch of
//! rampantd's events, takes in what they changed. Drawing reads the state
//! ([`crate::ui::render`]). The runtime hands back what only it learns:
//! the handle a topic was subscribed under ([`App::subscribed`]) and the
//! ID a fetch went under ([`App::fetch_sent`]).

use std::time::Instant;

use rampant_client::sync::state::refusal_text;
use rampant_client::{ConnState, Incompatible, TopicHandle};
use rampant_keymap::{Cmd, Keymap};
use rampant_model::ActionId;
use rampant_protocol::{Action, AppConfig, FetchId, FetchReq, Refusal, SubId, Topic};

use crate::event::Event;
use crate::keys::{self, Local, Prefix, Resolved};
use crate::sidebar::{Item, Sidebar};
use crate::status::{Messages, Tone};
use crate::sync::{APP_TOPICS, Sync};
use crate::theme::{self, Depth, Theme};
use crate::views::{self, Ctx, Env, Home, Key, Out, Ui, View};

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
}

/// Why the app ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    /// rampantd refused the connection for good: another window holds
    /// the channel's UI.
    Refused(String),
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
    pub sidebar: Sidebar,
    pub theme: Theme,
    pub keymap: Keymap,
    pub prefix: Prefix,
    pub messages: Messages,
    /// What the main pane shows.
    pub main: Box<dyn View>,
    main_topics: Vec<Topic>,
    /// The sidebar item the main pane shows, if it shows one.
    pub opened: Option<Item>,
    /// What is open over everything, taking the keyboard.
    pub overlay: Option<Box<dyn View>>,
    overlay_topics: Vec<Topic>,
    pub focus: Focus,
    pub sidebar_shown: bool,
    /// The commands last run from the palette.
    pub palette: crate::palette::Recent,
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
            sidebar: Sidebar::default(),
            theme: Theme::new(theme::configured(None, setup.light), setup.depth),
            keymap: Keymap::default(),
            prefix: Prefix::default(),
            messages: Messages::default(),
            main: Box::new(Home),
            main_topics: Vec::new(),
            opened: None,
            overlay: None,
            overlay_topics: Vec::new(),
            focus: Focus::Sidebar,
            sidebar_shown: true,
            palette: Default::default(),
            setup,
            config: None,
            exit: None,
            dirty: true,
        };
        let effects = (APP_TOPICS.iter())
            .filter_map(|t| app.sync.hold(t.clone()))
            .collect();
        (app, effects)
    }

    /// Why the app ended, once it has.
    pub fn exit(&self) -> Option<&Exit> {
        self.exit.as_ref()
    }

    /// Whether something changed since the last draw; clears it.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// When the loop should wake by itself next.
    pub fn deadline(&self) -> Option<Instant> {
        self.messages.deadline()
    }

    /// What views may read, `focused` for the one that has the keyboard.
    fn ctx(&self, focused: bool, now: Instant) -> Ctx<'_> {
        Ctx {
            env: &self.env,
            sync: &self.sync,
            sidebar: &self.sidebar.model,
            theme: &self.theme,
            keymap: &self.keymap,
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
    }

    pub fn update(&mut self, event: Event, now: Instant) -> Vec<Effect> {
        let mut out = Out::default();
        match event {
            Event::Key(key) => self.on_key(&key, now, &mut out),
            Event::Paste(text) => self.on_paste(&text, now, &mut out),
            Event::Resize(..) | Event::Focus(_) => self.dirty = true,
            Event::Sync(event) => {
                if let Some(desync) = self.sync.apply(event) {
                    out.effect(Effect::Resync {
                        handle: desync.handle,
                        sub: desync.sub,
                    });
                }
            }
            Event::SyncClosed => {}
            Event::Tick => self.dirty |= self.messages.expire(now),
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
        }
        if !topics.is_empty() {
            self.each_view(now, &mut out, |view, ctx, out| {
                view.changed(ctx, &topics, out)
            });
        }
        for (id, result) in &changes.acks {
            self.each_view(now, &mut out, |view, ctx, out| {
                view.acked(ctx, *id, result, out)
            });
        }
        for (id, body) in &changes.fetches {
            self.each_view(now, &mut out, |view, ctx, out| {
                view.fetched(ctx, *id, body, out)
            });
        }
        if let ConnState::Incompatible(reason @ Incompatible::Refused(Refusal::UiLocked {})) =
            self.sync.state().conn()
        {
            self.exit = Some(Exit::Refused(refusal_text(reason)));
        }
        self.finish(out, now)
    }

    /// Runs `f` on the overlay and the main view in turn, each with its
    /// context.
    fn each_view(
        &mut self,
        now: Instant,
        out: &mut Out,
        mut f: impl FnMut(&mut dyn View, &Ctx, &mut Out),
    ) {
        let focus = self.focus;
        let mut main = std::mem::replace(&mut self.main, Box::new(Home));
        let mut overlay = self.overlay.take();
        if let Some(overlay) = &mut overlay {
            f(overlay.as_mut(), &self.ctx(true, now), out);
        }
        let focused = overlay.is_none() && focus == Focus::Main;
        f(main.as_mut(), &self.ctx(focused, now), out);
        self.main = main;
        self.overlay = overlay;
    }

    /// Makes the keymap and the theme of the config rampantd sent, when it
    /// changed.
    fn apply_config(&mut self) {
        let config = self.sync.workspace().and_then(|w| w.config.as_ref());
        if config == self.config.as_ref() {
            return;
        }
        self.keymap = config.map_or_else(Keymap::default, |c| Keymap::new(&c.interaction));
        self.theme = Theme::new(
            theme::configured(config, self.setup.light),
            self.setup.depth,
        );
        self.config = config.cloned();
        self.prefix.disarm();
        self.dirty = true;
    }

    /// The popups the config defines, for the card.
    pub fn popups(&self) -> std::collections::BTreeMap<String, rampant_model::config::Popup> {
        (self.config.as_ref())
            .map(|c| c.interaction.popups.clone())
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
                if self.focus == Focus::Main {
                    let mut main = std::mem::replace(&mut self.main, Box::new(Home));
                    let took = main.key(&self.ctx(true, now), &key, out);
                    self.main = main;
                    if took {
                        return;
                    }
                }
                if let Some(local) = keys::local(&pressed) {
                    self.local(local, out);
                }
            }
        }
    }

    fn on_paste(&mut self, text: &str, now: Instant, out: &mut Out) {
        if let Some(mut overlay) = self.overlay.take() {
            overlay.paste(&self.ctx(true, now), text, out);
            self.overlay = Some(overlay);
        } else if self.focus == Focus::Main {
            let mut main = std::mem::replace(&mut self.main, Box::new(Home));
            main.paste(&self.ctx(true, now), text, out);
            self.main = main;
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
            Local::Open if sidebar => self.open_selected(out),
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

    /// Opens the sidebar's selection in the main pane; a project folds or
    /// unfolds instead.
    fn open_selected(&mut self, out: &mut Out) {
        let Some(item) = self.sidebar.selected().cloned() else {
            return;
        };
        if let Item::Project(id) = &item {
            self.sidebar.toggle_fold(id);
            return;
        }
        self.open_item(item, out);
    }

    fn open_item(&mut self, item: Item, out: &mut Out) {
        let view = views::open(&item);
        self.opened = Some(item);
        self.set_main(view, out);
    }

    /// Shows `view` in the main pane, holding its topics and letting go of
    /// the last one's.
    fn set_main(&mut self, view: Box<dyn View>, out: &mut Out) {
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
        let mut view = view;
        let focused = self.overlay.is_none() && self.focus == Focus::Main;
        view.opened(&self.ctx(focused, Instant::now()), out);
        self.main = view;
        self.main_topics = topics;
    }

    fn set_overlay(&mut self, view: Option<Box<dyn View>>, out: &mut Out) {
        let topics = view.as_ref().map(|v| v.topics()).unwrap_or_default();
        for topic in &topics {
            out.effects.extend(self.sync.hold(topic.clone()));
        }
        for topic in std::mem::take(&mut self.overlay_topics) {
            out.effects.extend(self.sync.release(&topic));
        }
        let mut view = view;
        if let Some(view) = &mut view {
            view.opened(&self.ctx(true, Instant::now()), out);
        }
        self.overlay = view;
        self.overlay_topics = topics;
    }

    /// Runs `cmd`: the overlay's or the main view's if one handles it, else
    /// the app's own; one the TUI doesn't have yet says so.
    pub(crate) fn command(&mut self, cmd: Cmd, now: Instant, out: &mut Out) {
        let mut handled = false;
        if let Some(mut overlay) = self.overlay.take() {
            handled = overlay.command(&self.ctx(true, now), cmd, out);
            self.overlay = Some(overlay);
        }
        if !handled {
            let focused = self.overlay.is_none() && self.focus == Focus::Main;
            let mut main = std::mem::replace(&mut self.main, Box::new(Home));
            handled = main.command(&self.ctx(focused, now), cmd, out);
            self.main = main;
        }
        if !handled && !crate::commands::run(self, cmd, out) {
            let name = self.keymap.name_of(cmd);
            out.message(Tone::Plain, format!("{name} is not in the TUI yet"));
        }
    }

    /// Selects `item` in the sidebar and opens it, if a line shows it.
    pub(crate) fn select_and_open(&mut self, item: Item, out: &mut Out) {
        if self.sidebar.select(item.clone()) {
            self.open_item(item, out);
        }
    }

    /// Opens what the sidebar now selects, unless it is a heading.
    pub(crate) fn open_selection(&mut self, out: &mut Out) {
        if let Some(item @ (Item::Session(_) | Item::Shell(_) | Item::Worktree(_))) =
            self.sidebar.selected().cloned()
        {
            self.open_item(item, out);
        }
    }

    /// Applies what views asked of the UI and returns the effects.
    fn finish(&mut self, mut out: Out, now: Instant) -> Vec<Effect> {
        // Applying a change may ask for more.
        while !out.ui.is_empty() {
            for ui in std::mem::take(&mut out.ui) {
                self.dirty = true;
                match ui {
                    Ui::Open(view) => {
                        self.opened = None;
                        self.set_main(view, &mut out);
                    }
                    Ui::Overlay(view) => self.set_overlay(Some(view), &mut out),
                    Ui::Close => self.set_overlay(None, &mut out),
                    Ui::FocusSidebar if self.sidebar_shown => self.focus = Focus::Sidebar,
                    Ui::FocusSidebar => {}
                    Ui::FocusMain => self.focus = Focus::Main,
                    Ui::Select(item) => self.select_and_open(item, &mut out),
                    Ui::Message(tone, text) => self.messages.show(tone, text, now),
                    Ui::Command(cmd) => self.command(cmd, now, &mut out),
                    Ui::Quit => self.exit = Some(Exit::Quit),
                }
            }
        }
        out.effects
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::{connect, project, session, sid, worktree};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rampant_protocol::SessionStatus;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    /// An app connected to a rampantd that lists `rows`.
    pub(crate) fn connected(rows: Vec<rampant_protocol::Row>) -> App {
        let (mut app, effects) = App::new(Setup::default());
        assert_eq!(
            effects,
            [
                Effect::Subscribe(Topic::Index {}),
                Effect::Subscribe(Topic::Workspace {})
            ]
        );
        app.subscribed(Topic::Index {}, TopicHandle(1));
        app.subscribed(Topic::Workspace {}, TopicHandle(2));
        let now = Instant::now();
        for event in connect(TopicHandle(1), TopicHandle(2), rows, &["p1"], None) {
            assert_eq!(app.update(Event::Sync(event), now), []);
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
    fn the_sidebar_is_built_once_rampantd_sends_the_index() {
        let app = connected(rows());
        assert!(app.sync.state().connected());
        let titles: Vec<_> = app.sidebar.model.sessions().map(|s| &s.title).collect();
        assert_eq!(titles, ["fix the bug", "write docs"]);
    }

    #[test]
    fn arrows_move_the_selection_and_enter_opens_it() {
        let mut app = connected(rows());
        let now = Instant::now();
        app.update(key(KeyCode::Down), now);
        assert_eq!(app.sidebar.selected(), Some(&Item::Session(sid(1))));
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.sidebar.selected(), Some(&Item::Session(sid(2))));
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
            now,
        );
        assert_eq!(app.sidebar.selected(), Some(&Item::Session(sid(1))));
        assert_eq!(app.opened, None);
        app.update(key(KeyCode::Enter), now);
        assert_eq!(app.opened, Some(Item::Session(sid(1))));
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
    fn a_command_the_tui_lacks_says_so() {
        let mut app = connected(rows());
        let now = Instant::now();
        app.update(ctrl('f'), now);
        app.update(
            Event::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE)),
            now,
        );
        let message = app.messages.current().map(|m| m.text.clone());
        assert_eq!(
            message.as_deref(),
            Some("split-right is not in the TUI yet")
        );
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
