//! Configured popups and personal scripts, as the desktop runs them.
//!
//! A popup (`popups:` in the config, run by its key or from the palette)
//! is a command run once over the window. rampantd runs it as a terminal in
//! no layout (`RunPopup`), with `RAMPANT_POPUP_OUTPUT` (a file for its
//! result), `RAMPANT_POPUP_TARGET`, `RAMPANT_POPUP_FG`,
//! `RAMPANT_POPUP_HARNESS` and `RAMPANT_PANE_DIR`. [`CommandPopup`] shows
//! that terminal over everything, at its configured `size` (a preset of
//! `popup_sizes` or the built-in ones, or cells and percents). If the command exits 0 and wrote
//! something, the text goes, unchanged, to where the popup was opened
//! from, fixed as it opened: a composer's caret, a terminal's paste or
//! typed input, or the clipboard when there is none. Cancelled (status 130
//! or SIGINT), the popup closes; failed, it stays, saying how, until a
//! key. Its terminal is closed with it, or once rampantd names it if the
//! popup closed before then.
//!
//! A script (`scripts:`) runs in rampantd against the pane that has the
//! keyboard (`RunScript`); only a failure says anything. On a server's
//! pane the server's rampantd runs it ([`crate::remote::OnServer`]).

use std::collections::BTreeMap;
use std::path::Path;

use rampant_client::terminal::Status;
use rampant_keymap::Cmd;
use rampant_model::config::{Dims, Dir, Paste, SizeSpec};
use rampant_model::{ActionId, SessionId, TerminalId};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, TerminalLifecycle, Topic,
    WorktreeRef,
};
use rampant_view::workspace::Selection;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::TerminalView;
use super::handoff::{For, ForChat};
use crate::app::{App, Effect, Focus};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Where a popup's result goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Nowhere in particular: the clipboard.
    None,
    Terminal(TerminalId),
    Composer(SessionId),
}

impl Target {
    fn name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Terminal(_) => "terminal",
            Self::Composer(_) => "composer",
        }
    }
}

/// How a popup's command ended.
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    Succeeded,
    /// The user backed out: status 130, as fzf and shells exit on Esc or
    /// Ctrl-C, or killed by SIGINT.
    Cancelled,
    Failed,
}

fn ending(status: Option<i32>, signal: Option<i32>) -> Ending {
    const SIGINT: i32 = 2;
    match (status, signal) {
        (_, Some(SIGINT)) | (Some(130), None) => Ending::Cancelled,
        (Some(0), None) => Ending::Succeeded,
        _ => Ending::Failed,
    }
}

/// How a command that didn't succeed ended, as the popup shows it.
fn failure(name: &str, status: Option<i32>, signal: Option<i32>) -> String {
    match (status, signal) {
        (_, Some(signal)) => format!("{name} was killed by signal {signal}"),
        (Some(status), None) => format!("{name} exited with status {status}"),
        (None, None) => format!("{name} exited"),
    }
}

/// Where a popup with `dir` runs, given its worktree's path, its project's
/// root if known, and the directory of the pane it opened from.
fn resolve_dir(
    dir: &Dir,
    worktree: &str,
    project_root: Option<&str>,
    pane_dir: &str,
    home: Option<&Path>,
) -> String {
    match dir {
        Dir::Pane => pane_dir.to_owned(),
        Dir::Worktree => worktree.to_owned(),
        Dir::Project => project_root.unwrap_or(worktree).to_owned(),
        Dir::Path(path) => {
            // `~` without a home has no meaning, so the pane's directory stands.
            let Some(path) = rampant_view::paths::expand_tilde(path, home) else {
                return pane_dir.to_owned();
            };
            if path.is_absolute() || path.starts_with("~") {
                path
            } else {
                Path::new(pane_dir).join(path)
            }
            .display()
            .to_string()
        }
    }
}

/// What has the keyboard, as a place for a result: the target, its
/// directory, a terminal's foreground process, a composer's harness.
fn target(app: &App, worktree: &WorktreeRef) -> (Target, String, Option<String>, Option<String>) {
    let model = &app.sidebar.model;
    let none = || (Target::None, worktree.path.clone(), None, None);
    if app.focus != Focus::Main || app.overlay.is_some() {
        return none();
    }
    match app.shown_selection() {
        Some(Selection::Terminal(id)) => {
            let row = model.any_shell(id);
            let dir = (row.and_then(|r| r.cwd.clone())).unwrap_or_else(|| worktree.path.clone());
            let fg = row.and_then(|r| r.foreground.clone());
            (Target::Terminal(id), dir, fg, None)
        }
        Some(Selection::Agent(session)) => {
            let agent = model.agent(session);
            let dir = agent.map_or_else(|| worktree.path.clone(), |a| a.cwd.clone());
            let harness = agent.map(|a| a.harness.as_str().to_owned());
            (Target::Composer(session), dir, None, harness)
        }
        None => none(),
    }
}

/// Opens popup `name` of the config, with `args` after its command, over
/// what the main area shows, its result going to what has the keyboard.
pub fn run_popup(app: &mut App, name: &str, args: &str, out: &mut Out) {
    let Some(def) = app.popups().get(name).cloned() else {
        return out.message(Tone::Plain, "No popup of that name is configured.");
    };
    if !app.sync.state().can_act() {
        return out.message(Tone::Plain, "rampantd isn't there: the popup can't run");
    }
    let model = &app.sidebar.model;
    let Some(worktree) = super::worktree_of(app.here().as_ref(), model) else {
        return out.message(Tone::Plain, "Choose a worktree or an agent in one first");
    };
    let command = if args.is_empty() {
        def.command.clone()
    } else {
        format!("{} {args}", def.command)
    };
    let (target, pane_dir, fg, harness) = target(app, &worktree);
    let root = (model.projects.iter())
        .find(|p| p.id == worktree.project)
        .map(|p| p.root.as_str());
    let home = rampant_core::os::home_dir();
    let cwd = resolve_dir(&def.dir, &worktree.path, root, &pane_dir, home.as_deref());
    let mut env = vec![
        ("RAMPANT_POPUP_TARGET".to_owned(), target.name().to_owned()),
        ("RAMPANT_PANE_DIR".to_owned(), pane_dir),
    ];
    if let Some(fg) = fg {
        env.push(("RAMPANT_POPUP_FG".to_owned(), fg));
    }
    if let Some(harness) = harness {
        env.push(("RAMPANT_POPUP_HARNESS".to_owned(), harness));
    }
    let title = def.title.clone().unwrap_or_else(|| name.to_owned());
    let presets = app.popup_sizes();
    let (w, h) = crossterm::terminal::size().unwrap_or((100, 30));
    let cells = inner_size(&def.size, &presets, (w, h.saturating_sub(1)));
    let popup = CommandPopup {
        run: Some(Action::RunPopup {
            worktree,
            command,
            cwd,
            env,
            size: Some(cells),
        }),
        size: def.size.clone(),
        presets,
        ..CommandPopup::new(&title, target, def.paste)
    };
    out.ui(Ui::Overlay(Box::new(popup)));
}

/// The cells a popup's terminal has in a window of `window` cells: its
/// configured `size`, `presets` being the config's `popup_sizes`, as much
/// of it as fits inside its border.
fn inner_size(size: &SizeSpec, presets: &BTreeMap<String, Dims>, window: (u16, u16)) -> (u16, u16) {
    let (w, h) = size.resolve(presets, window);
    (
        w.min(window.0.saturating_sub(2)).max(1),
        h.min(window.1.saturating_sub(2)).max(1),
    )
}

/// A configured popup's command, shown over everything while it runs.
pub struct CommandPopup {
    name: String,
    target: Target,
    paste: Paste,
    /// The `RunPopup` to send as it opens, then the ID it went under.
    run: Option<Action>,
    asked: Option<ActionId>,
    terminal: Option<TerminalId>,
    view: Option<TerminalView>,
    /// The `PopupOutput` asked once the command succeeded.
    reading: Option<FetchReq>,
    read_id: Option<FetchId>,
    /// How the command ended, if it failed: the popup stays until a key.
    failed: Option<String>,
    /// Its configured `size`, and the config's `popup_sizes` it may name.
    size: SizeSpec,
    presets: BTreeMap<String, Dims>,
}

impl CommandPopup {
    fn new(name: &str, target: Target, paste: Paste) -> Self {
        Self {
            name: name.to_owned(),
            target,
            paste,
            run: None,
            asked: None,
            terminal: None,
            view: None,
            reading: None,
            read_id: None,
            failed: None,
            size: SizeSpec::default(),
            presets: BTreeMap::new(),
        }
    }

    /// Looks whether the command ended, from the view's word or the
    /// terminal's row.
    fn reconcile(&mut self, ctx: &Ctx, out: &mut Out) {
        let Some(id) = self.terminal else {
            return;
        };
        if self.reading.is_some() || self.failed.is_some() {
            return;
        }
        let from_view = match self.view.as_ref().map(|v| &v.status) {
            Some(Status::Exited { status, signal }) => Some((*status, *signal)),
            _ => None,
        };
        let row = ctx.sidebar.any_shell(id).map(|r| r.lifecycle.clone());
        let ended = from_view.or(match &row {
            Some(TerminalLifecycle::Exited { status, signal }) => Some((*status, *signal)),
            _ => None,
        });
        if let Some(
            TerminalLifecycle::Failed { message } | TerminalLifecycle::Blocked { message },
        ) = &row
        {
            self.failed = Some(format!("The popup's command couldn't run: {message}"));
            return;
        }
        let Some((status, signal)) = ended else {
            return;
        };
        match ending(status, signal) {
            Ending::Succeeded => {
                let read = FetchReq::PopupOutput { terminal: id };
                self.reading = Some(read.clone());
                out.fetch(read);
            }
            Ending::Cancelled => out.ui(Ui::Close),
            Ending::Failed => self.failed = Some(failure(&self.name, status, signal)),
        }
    }

    /// Puts `text` where the popup was opened from, or on the clipboard.
    fn deliver(&self, ctx: &Ctx, text: String, out: &mut Out) {
        let handoffs = &ctx.env.handoffs;
        match &self.target {
            Target::Composer(session) if ctx.sidebar.agent(*session).is_some() => {
                handoffs.for_chat(For::Session(*session), ForChat::Text(text));
            }
            Target::Terminal(id) if ctx.sidebar.any_shell(*id).is_some() => {
                handoffs.for_terminal(*id, text, self.paste);
            }
            _ => {
                out.effect(Effect::Copy(text));
                return out.message(Tone::Plain, "Copied the popup's result");
            }
        }
        // The view it is for takes it as it hears the loop.
        ctx.env.waker.wake();
    }
}

impl View for CommandPopup {
    fn title(&self, _: &Ctx) -> String {
        self.name.clone()
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn overlay_size(&self, window: (u16, u16)) -> Option<(u16, u16)> {
        Some(inner_size(&self.size, &self.presets, window))
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        if let Some(run) = self.run.take() {
            self.asked = Some(out.act(run));
        }
    }

    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Some(view) = &mut self.view {
            view.closed(ctx, out);
        }
        // Its result file goes with its terminal; one rampantd hasn't
        // named yet is closed as it does.
        if let Some(terminal) = self.terminal.take() {
            out.act(Action::CloseTerminal { terminal });
        } else if let Some(asked) = self.asked.take() {
            ctx.env.handoffs.popup_left(asked);
        }
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if let Some(view) = &mut self.view {
            view.acked(ctx, id, result, out);
        }
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match result {
            ActResult::Done {
                created: Some(Created::Terminal { terminal }),
                ..
            } => {
                self.terminal = Some(*terminal);
                let mut view = TerminalView::popup(*terminal);
                // The popup's own line says how the command ended.
                view.opened(ctx, out);
                self.view = Some(view);
                self.reconcile(ctx, out);
            }
            ActResult::Done { .. } => {
                out.message(Tone::Bad, "rampantd started no command for the popup");
                out.ui(Ui::Close);
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, format!("Couldn't open the popup: {why}"));
                out.ui(Ui::Close);
            }
        }
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], out: &mut Out) {
        if let Some(view) = &mut self.view {
            view.changed(ctx, topics, out);
        }
        self.reconcile(ctx, out);
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Some(view) = &mut self.view {
            view.woken(ctx, out);
        }
        self.reconcile(ctx, out);
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.reading.as_ref() == Some(req) {
            self.read_id = Some(id);
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.read_id != Some(id) {
            return;
        }
        self.read_id = None;
        out.ui(Ui::Close);
        match body {
            Ok(FetchBody::PopupOutput { text }) if !text.is_empty() => {
                self.deliver(ctx, text.clone(), out);
            }
            Ok(_) => {}
            Err(e) => out.message(
                Tone::Bad,
                format!(
                    "Couldn't read the popup's result: {}",
                    crate::worktree::fetch_error(e)
                ),
            ),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let Some(view) = &self.view else {
            Paragraph::new(vec![
                Line::default(),
                Line::from(Span::styled(
                    format!("  Starting {}…", self.name),
                    ctx.styles.muted(),
                )),
            ])
            .render(area, buf);
            return;
        };
        view.render(ctx, area, buf);
        if let Some(failed) = &self.failed
            && area.height > 0
        {
            let row = Rect {
                y: area.bottom() - 1,
                height: 1,
                ..area
            };
            buf.set_style(row, ctx.styles.bar());
            Paragraph::new(Line::from(vec![
                Span::styled(format!(" {failed}. "), ctx.styles.text()),
                Span::styled("Any key closes", ctx.styles.muted()),
            ]))
            .render(row, buf);
        }
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let view = self.view.as_ref().filter(|_| self.failed.is_none())?;
        view.cursor(ctx, area)
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if self.failed.is_some() || self.reading.is_some() {
            if self.failed.is_some() {
                out.ui(Ui::Close);
            }
            return true;
        }
        match &mut self.view {
            Some(view) => view.key(ctx, key, out),
            // Esc closes one not started yet.
            None => false,
        }
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, out: &mut Out) -> bool {
        match &mut self.view {
            Some(view) if self.failed.is_none() => view.paste(ctx, text, out),
            _ => true,
        }
    }

    fn mouse(&mut self, ctx: &Ctx, event: &crossterm::event::MouseEvent, out: &mut Out) -> bool {
        (self.view.as_mut()).is_some_and(|view| view.mouse(ctx, event, out))
    }

    fn terminal(&self) -> Option<TerminalId> {
        self.terminal
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            // Opening a popup again, or the popup shell's key, closes it.
            Cmd::Popup(_) | Cmd::TogglePopup | Cmd::ClosePane | Cmd::CloseTerminal => {
                out.ui(Ui::Close);
                true
            }
            _ => (self.view.as_mut()).is_some_and(|view| view.command(ctx, cmd, out)),
        }
    }
}

/// Runs script `index` of the config against the pane that has the
/// keyboard: in rampantd, which says only if it failed.
fn run_script(app: &mut App, index: usize, out: &mut Out) {
    let Some((name, expected)) = app.keymap.scripts.get(index).cloned() else {
        return out.message(Tone::Plain, "Script is no longer configured.");
    };
    if !app.sync.state().can_act() {
        return out.message(Tone::Plain, format!("Script {name}: rampantd isn't there"));
    }
    let place =
        (app.active_window())
            .filter(|_| !app.shell.loose)
            .and_then(|(worktree, window)| {
                let binding = window.root.binding(window.selected)?.clone();
                Some((worktree, window.id, window.selected, binding))
            });
    let Some((worktree, window, pane, binding)) = place else {
        return out.message(
            Tone::Plain,
            format!("Script {name}: select a chat or terminal pane"),
        );
    };
    let profile = (app.sync.workspace())
        .and_then(|w| w.profile.clone())
        .unwrap_or_else(|| rampant_config::IMPLICIT_PROFILE.into());
    let call = rampant_protocol::pane::Launch {
        name: name.clone(),
        expected,
        worktree,
        window,
        pane,
        binding,
        profile,
    };
    let req = FetchReq::RunScript {
        call: Box::new(call),
    };
    app.env.handoffs.script_asked(req.clone(), name);
    out.fetch(req);
}

/// A script's answer, if `id` is one's. Returns whether it was.
pub fn fetched(
    app: &App,
    id: FetchId,
    body: &Result<FetchBody, FetchError>,
    out: &mut Out,
) -> bool {
    let Some(name) = app.env.handoffs.script_answered(id) else {
        return false;
    };
    if let Err(e) = body {
        let why = crate::worktree::fetch_error(e);
        out.message(Tone::Bad, format!("Script {name}: {why}"));
    }
    true
}

/// Closes the terminal rampantd made for a popup closed before it named
/// it. Returns whether `id` was such a popup's.
pub fn acked(app: &App, id: ActionId, result: &ActResult, out: &mut Out) -> bool {
    if !app.env.handoffs.popup_named(id) {
        return false;
    }
    if let ActResult::Done {
        created: Some(Created::Terminal { terminal }),
        ..
    } = result
    {
        out.act(Action::CloseTerminal {
            terminal: *terminal,
        });
    }
    true
}

/// Runs a popup's or a script's command. Returns whether `cmd` was one.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    match cmd {
        Cmd::Popup(_) => match app.keymap.call(cmd).cloned() {
            Some(call) => run_popup(app, &call.name, &call.args, out),
            None => out.message(Tone::Plain, "No popup of that name is configured."),
        },
        Cmd::Script(i) => run_script(app, i, out),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rampant_model::config::{Popup, Script, SizeSpec};
    use rampant_protocol::layout::Binding;

    use super::*;
    use crate::sidebar::Item;
    use crate::testing::{sid, tid};

    fn ctx(app: &App) -> Ctx<'_> {
        app.ctx(true, Instant::now())
    }

    /// An app whose config has the popup `pick`, with shell 9 in `/a`.
    fn app_with_popup() -> App {
        use rampant_client::TopicHandle;
        let mut config = crate::testing::app_config();
        config.interaction.popups.insert(
            "pick".into(),
            Popup {
                command: "fzf".into(),
                dir: Dir::Pane,
                size: SizeSpec::Preset("medium".into()),
                paste: Paste::Typed,
                title: Some("Pick a file".into()),
            },
        );
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::shell(9, "p1", "/a", "zsh"));
        let (mut app, _) = App::new(crate::app::Setup::default());
        app.subscribed(Topic::Index {}, TopicHandle(1));
        app.subscribed(Topic::Workspace {}, TopicHandle(2));
        let now = Instant::now();
        let events =
            crate::testing::connect(TopicHandle(1), TopicHandle(2), rows, &["p1"], Some(config));
        for event in events {
            app.update(crate::event::Event::Sync(event), now);
        }
        app.flush(now);
        app
    }

    #[test]
    fn a_popup_runs_its_command_for_the_terminal_with_the_keyboard() {
        let mut app = app_with_popup();
        let now = Instant::now();
        app.select_and_open(Item::Shell(tid(9)), &mut Out::default());
        app.focus = Focus::Main;
        let mut out = Out::default();
        let pick = crate::shell::Pick::Popup("pick".into(), "-m".into());
        app.pick(pick, now, &mut out);
        let effects = app.apply(out);
        let (id, action) = effects
            .iter()
            .find_map(|e| match e {
                Effect::Act { id, action } if matches!(action, Action::RunPopup { .. }) => {
                    Some((*id, action.clone()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{effects:?}"));
        let Action::RunPopup {
            command, env, cwd, ..
        } = action
        else {
            unreachable!()
        };
        assert_eq!(command, "fzf -m");
        assert_eq!(cwd, "/a");
        for want in [
            ("RAMPANT_POPUP_TARGET", "terminal"),
            ("RAMPANT_POPUP_FG", "zsh"),
            ("RAMPANT_PANE_DIR", "/a"),
        ] {
            assert!(
                env.iter().any(|(k, v)| (k.as_str(), v.as_str()) == want),
                "{env:?}"
            );
        }
        let title = app.overlay.as_ref().map(|o| o.title(&ctx(&app)));
        assert_eq!(title.as_deref(), Some("Pick a file"));
        // rampantd names its terminal.
        let mut popup = app.overlay.take().unwrap();
        let done = ActResult::Done {
            created: Some(Created::Terminal { terminal: tid(7) }),
            draft_rev: None,
        };
        popup.acked(&ctx(&app), id, &done, &mut Out::default());
        assert_eq!(popup.terminal(), Some(tid(7)));
        // A popup of no such name says so.
        let mut out = Out::default();
        run_popup(&mut app, "nope", "", &mut out);
        assert!(matches!(&out.ui[..], [Ui::Message(_, m)] if m.contains("No popup")));
    }

    #[test]
    fn a_popup_is_as_big_as_its_size_says_and_the_window_allows() {
        use rampant_model::config::Dim;
        let mut popup = CommandPopup::new("fzf", Target::None, Paste::Paste);
        popup.size = SizeSpec::Dims(Dims {
            width: Dim::Cells(50),
            height: Dim::Percent(50),
        });
        assert_eq!(popup.overlay_size((200, 60)), Some((50, 30)));
        // Its border still fits in a small window.
        assert_eq!(popup.overlay_size((40, 10)), Some((38, 5)));
        // A preset of the config's `popup_sizes` is a share of the window.
        popup.size = SizeSpec::Preset("tall".into());
        popup.presets = BTreeMap::from([(
            "tall".to_owned(),
            Dims {
                width: Dim::Percent(50),
                height: Dim::Percent(90),
            },
        )]);
        assert_eq!(popup.overlay_size((200, 60)), Some((100, 54)));
    }

    #[test]
    fn a_popup_closed_before_its_terminal_is_named_closes_it_once_it_is() {
        let mut app = app_with_popup();
        let now = Instant::now();
        app.select_and_open(Item::Shell(tid(9)), &mut Out::default());
        app.focus = Focus::Main;
        let mut out = Out::default();
        app.pick(
            crate::shell::Pick::Popup("pick".into(), String::new()),
            now,
            &mut out,
        );
        let effects = app.apply(out);
        let id = effects
            .iter()
            .find_map(|e| match e {
                Effect::Act {
                    id,
                    action: Action::RunPopup { .. },
                } => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{effects:?}"));
        let mut popup = app.overlay.take().unwrap();
        popup.closed(&ctx(&app), &mut Out::default());
        let done = ActResult::Done {
            created: Some(Created::Terminal { terminal: tid(7) }),
            draft_rev: None,
        };
        let mut out = Out::default();
        assert!(acked(&app, id, &done, &mut out));
        let closes = |out: &Out| {
            (out.effects.iter()).any(|e| {
                matches!(e, Effect::Act { action: Action::CloseTerminal { terminal }, .. } if *terminal == tid(7))
            })
        };
        assert!(closes(&out), "{:?}", out.effects);
        // Only that once.
        let mut out = Out::default();
        assert!(!acked(&app, id, &done, &mut out));
        assert!(!closes(&out));
    }

    #[test]
    fn a_popup_s_result_is_typed_into_the_terminal_it_came_from() {
        let app = app_with_popup();
        let mut inner = TerminalView::popup(tid(7));
        inner.status = Status::Exited {
            status: Some(0),
            signal: None,
        };
        let mut popup = CommandPopup {
            view: Some(inner),
            terminal: Some(tid(7)),
            ..CommandPopup::new("fzf", Target::Terminal(tid(9)), Paste::Typed)
        };
        let mut out = Out::default();
        popup.reconcile(&ctx(&app), &mut out);
        let read = FetchReq::PopupOutput { terminal: tid(7) };
        assert_eq!(out.effects, [Effect::Fetch(read.clone())]);
        popup.fetch_sent(FetchId(4), &read);
        let mut out = Out::default();
        let body = Ok(FetchBody::PopupOutput { text: "a\n".into() });
        popup.fetched(&ctx(&app), FetchId(4), &body, &mut out);
        assert!(matches!(out.ui[..], [Ui::Close]));
        let mut out = Out::default();
        popup.closed(&ctx(&app), &mut out);
        assert!(out.effects.iter().any(|e| matches!(
            e,
            Effect::Act { action: Action::CloseTerminal { terminal }, .. } if *terminal == tid(7)
        )));
        // The terminal it came from types it as it hears the loop.
        let mut shell = TerminalView::new(tid(9));
        shell.screen = Some(super::super::render::tests::screen(
            10,
            vec![super::super::render::tests::row("$")],
        ));
        shell.woken(&ctx(&app), &mut Out::default());
        let keys: Vec<_> = (shell.sent.iter())
            .map(|e| match e {
                rampant_shim_protocol::InputEvent::Key { key, .. } => key.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        use rampant_shim_protocol::Key as K;
        assert_eq!(keys, [K::Char("a".into()), K::Enter]);
    }

    #[test]
    fn a_cancelled_popup_closes_and_a_failed_one_stays_until_a_key() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        for (status, closes) in [(130, true), (1, false)] {
            let mut inner = TerminalView::popup(tid(7));
            inner.status = Status::Exited {
                status: Some(status),
                signal: None,
            };
            let mut popup = CommandPopup {
                view: Some(inner),
                terminal: Some(tid(7)),
                ..CommandPopup::new("fzf", Target::None, Paste::Paste)
            };
            let mut out = Out::default();
            popup.reconcile(&ctx(&app), &mut out);
            assert_eq!(matches!(out.ui[..], [Ui::Close]), closes);
            assert_eq!(popup.failed.is_some(), !closes);
        }
    }

    #[test]
    fn a_result_with_nowhere_to_go_is_copied() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let popup = CommandPopup::new("fzf", Target::None, Paste::Paste);
        let mut out = Out::default();
        popup.deliver(&ctx(&app), "x".into(), &mut out);
        assert_eq!(out.effects, [Effect::Copy("x".into())]);
        // To a chat, it waits for its composer.
        let popup = CommandPopup::new("fzf", Target::Composer(sid(1)), Paste::Paste);
        popup.deliver(&ctx(&app), "y".into(), &mut Out::default());
        assert_eq!(
            app.env.handoffs.take_for_chat(&ctx(&app), sid(1)),
            [ForChat::Text("y".into())]
        );
    }

    #[test]
    fn a_script_runs_against_the_selected_pane() {
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::session(
            3,
            Some(("p1", "/a")),
            "review",
            rampant_protocol::SessionStatus::Idle {},
        ));
        let mut app = crate::app::tests::connected_with(
            rows,
            crate::testing::layout_rows("p1", "/a", 1, Some(3)),
        );
        let script = Script {
            title: "Format".into(),
            command: "cargo fmt".into(),
        };
        app.keymap.scripts = vec![("fmt".into(), script.clone())];
        let mut out = Out::default();
        assert!(command(&mut app, Cmd::Script(0), &mut out));
        let [Effect::Fetch(req)] = &out.effects[..] else {
            panic!("{:?} {:?}", out.effects, out.ui.len());
        };
        let FetchReq::RunScript { call } = req else {
            panic!("{req:?}");
        };
        assert_eq!(call.name, "fmt");
        assert_eq!(call.expected, script);
        assert!(matches!(call.binding, Binding::Agent { .. }));
        // Only a failure says anything.
        app.env.handoffs.fetch_sent(FetchId(9), req);
        let mut out = Out::default();
        let failed = Err(FetchError::Internal {
            message: "no such pane".into(),
        });
        assert!(fetched(&app, FetchId(9), &failed, &mut out));
        assert!(matches!(&out.ui[..], [Ui::Message(Tone::Bad, m)] if m.contains("Script fmt")));
        assert!(!fetched(&app, FetchId(9), &failed, &mut Out::default()));
    }

    #[test]
    fn dirs_resolve_against_the_pane_worktree_project_and_home() {
        let home = Some(Path::new("/home/me"));
        let go = |dir: Dir, root| {
            resolve_dir(&dir, "/w/tree", root, "/w/tree/sub", home).replace('\\', "/")
        };
        assert_eq!(go(Dir::Pane, None), "/w/tree/sub");
        assert_eq!(go(Dir::Worktree, Some("/w")), "/w/tree");
        assert_eq!(go(Dir::Project, Some("/w")), "/w");
        assert_eq!(go(Dir::Project, None), "/w/tree");
        assert_eq!(go(Dir::Path("/etc".into()), None), "/etc");
        assert_eq!(go(Dir::Path("~/notes".into()), None), "/home/me/notes");
        assert_eq!(go(Dir::Path("../up".into()), None), "/w/tree/sub/../up");
    }

    #[test]
    fn status_130_and_sigint_cancel_and_other_failures_stay() {
        assert_eq!(ending(Some(0), None), Ending::Succeeded);
        assert_eq!(ending(Some(130), None), Ending::Cancelled);
        assert_eq!(ending(None, Some(2)), Ending::Cancelled);
        assert_eq!(ending(Some(1), None), Ending::Failed);
        assert_eq!(ending(Some(0), Some(15)), Ending::Failed);
        assert_eq!(failure("fzf", Some(1), None), "fzf exited with status 1");
        assert_eq!(failure("fzf", None, Some(9)), "fzf was killed by signal 9");
    }
}
