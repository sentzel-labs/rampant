//! A worktree's iOS simulator, where the desktop app showed it in a pane
//! beside the chats: here a card of what rampantd says of it (its kind,
//! phase and who asked for it) from which it starts, stops, or shows in
//! Simulator.app (macOS), with Rampant's device set and the device chosen.
//! Touches and keys go to Simulator.app; the look-back and the inspector
//! are the desktop app's alone.
//!
//! `toggle-device` opens the card, `choose-device` the list of the kinds
//! there are to start one of, `close-device` stops the device.

use rampant_client::View as TopicView;
use rampant_keymap::Cmd;
use rampant_protocol::{
    Action, DeviceCall, DeviceCommand, DevicePhase, DeviceRow, DeviceStep, DevicesSnapshot, Topic,
    WorktreeRef,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use rampant_view::device_wait::{self, Wait};

use crate::app::{App, Effect};
use crate::diagnostics::External;
use crate::keys::is;
use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Runs a device command for the worktree the commands act on.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) {
    let Some(worktree) = app.worktree_target() else {
        return out.message(Tone::Plain, "Choose a worktree or an agent in one first");
    };
    match cmd {
        Cmd::CloseDevice => {
            act(&worktree, DeviceCommand::Close { delete: false }, out);
            out.message(Tone::Plain, "Closing the device");
        }
        Cmd::ChooseDevice => out.ui(Ui::Overlay(Box::new(Kinds::new(worktree)))),
        _ => out.ui(Ui::Overlay(Box::new(Card::new(worktree)))),
    }
}

fn act(worktree: &WorktreeRef, command: DeviceCommand, out: &mut Out) {
    out.act(Action::Device(DeviceCall {
        worktree: Some(worktree.clone()),
        from: None,
        command,
    }));
}

/// rampantd's devices, once it sent them, if they are on.
pub fn devices<'a>(ctx: &Ctx<'a>) -> Option<&'a DevicesSnapshot> {
    match ctx.sync.view(&Topic::Devices {})? {
        (TopicView::Devices(all), _) if all.enabled => Some(all),
        _ => None,
    }
}

/// The worktree's device, as the desktop app's `lease::row_of` finds it.
pub fn row_of<'a>(all: &'a DevicesSnapshot, worktree: &WorktreeRef) -> Option<&'a DeviceRow> {
    all.devices
        .iter()
        .find(|d| d.worktree.path == worktree.path)
}

/// Simulator.app showing the simulator `udid` of Rampant's device set
/// `set`, if there is one; `None` off macOS.
pub fn simulator(udid: Option<&str>, set: Option<&str>) -> Option<External> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut args = vec!["-a".to_owned(), "Simulator".to_owned()];
    let mut more = Vec::new();
    if let Some(set) = set {
        more.extend(["-DeviceSetPath".to_owned(), set.to_owned()]);
    }
    if let Some(udid) = udid {
        more.extend(["-CurrentDeviceUDID".to_owned(), udid.to_owned()]);
    }
    if !more.is_empty() {
        args.push("--args".to_owned());
        args.extend(more);
    }
    Some(External {
        program: "open".to_owned(),
        args,
        wait: false,
    })
}

/// What the device's phase says, as a line.
pub fn phase_text(row: &DeviceRow) -> String {
    match &row.phase {
        DevicePhase::Off {} if row.unused => "Off: nobody used it for a while".to_owned(),
        DevicePhase::Off {} => "Off".to_owned(),
        DevicePhase::Queued { position, .. } => format!("Waiting for a place ({position} in line)"),
        DevicePhase::Starting { step, detail, .. } => {
            let step = match step {
                DeviceStep::Base {} => "Preparing its base, which takes minutes the first time",
                DeviceStep::Clone {} => "Cloning",
                DeviceStep::Boot {} => "Booting",
                DeviceStep::Check {} => "Checking",
                DeviceStep::Connect {} => "Connecting",
            };
            match detail {
                Some(detail) => format!("{step}: {detail}"),
                None => format!("{step}…"),
            }
        }
        DevicePhase::Ready {} => "Ready".to_owned(),
        DevicePhase::Stopping {} if row.lost => "Stopped by itself; finding out why".to_owned(),
        DevicePhase::Stopping {} => "Stopping".to_owned(),
    }
}

/// The card of a worktree's device.
pub struct Card {
    worktree: WorktreeRef,
}

impl Card {
    pub fn new(worktree: WorktreeRef) -> Self {
        Self { worktree }
    }

    /// Why the device waits, if it is queued.
    fn wait(&self, ctx: &Ctx, all: &DevicesSnapshot, row: &DeviceRow) -> Option<Wait> {
        let DevicePhase::Queued { position, wait } = &row.phase else {
            return None;
        };
        let name = |w: &WorktreeRef| {
            (ctx.sidebar.worktree(w)).map_or_else(|| w.path.clone(), |(_, w)| w.label.clone())
        };
        Some(device_wait::queued(all, row, *position, wait, &name))
    }

    fn label(&self, ctx: &Ctx) -> String {
        (ctx.sidebar.worktree(&self.worktree))
            .map_or_else(|| self.worktree.path.clone(), |(_, w)| w.label.clone())
    }
}

impl View for Card {
    fn title(&self, ctx: &Ctx) -> String {
        format!("Device of {}", self.label(ctx))
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Devices {}]
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let mut lines = vec![Line::default()];
        let key = |k: &'static str, what: &'static str| {
            vec![
                Span::raw(" "),
                Span::styled(format!(" {k} "), theme.key()),
                Span::styled(format!(" {what}"), theme.text()),
            ]
        };
        let Some(all) = devices(ctx) else {
            let text = match ctx.sync.view(&Topic::Devices {}) {
                Some(_) => " Devices are off: turn on devices.enabled in the config to use one.",
                None => " Asking rampantd for its devices…",
            };
            lines.push(Line::from(Span::styled(text, theme.muted())));
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .render(area, buf);
            return;
        };
        let mut keys = Vec::new();
        let mut closers = Vec::new();
        match row_of(all, &self.worktree) {
            Some(row) => {
                lines.push(Line::from(Span::styled(
                    format!(" {} · {}", row.model, row.system),
                    theme.strong(),
                )));
                match self.wait(ctx, all, row) {
                    Some(wait) => {
                        let mut title = wait.title.clone();
                        if let Some(at) = wait.until_ms {
                            let now = rampant_view::sidebar::now_ms();
                            title +=
                                &format!(" · trying again {}", rampant_view::fmt::clock(at, now));
                        }
                        lines.push(Line::from(Span::styled(
                            format!(" {title}"),
                            theme.fg(theme.scheme.wait),
                        )));
                        if let Some(hint) = &wait.hint {
                            lines.push(Line::from(Span::styled(format!(" {hint}"), theme.muted())));
                        }
                        closers = wait.closers;
                    }
                    None => lines.push(Line::from(Span::styled(
                        format!(" {}", phase_text(row)),
                        theme.text(),
                    ))),
                }
                if let Some(lease) = &row.lease {
                    let who = match lease.session.and_then(|s| ctx.sidebar.agent(s)) {
                        Some(agent) => format!(" In use by {}", agent.title),
                        None if lease.session.is_some() => " In use by an agent".to_owned(),
                        None => " In use by you".to_owned(),
                    };
                    lines.push(Line::from(Span::styled(who, theme.muted())));
                }
                if let Some(problem) = &row.problem {
                    lines.push(Line::from(Span::styled(
                        format!(" {} {}", problem.message, problem.hint),
                        theme.fg(theme.scheme.fail),
                    )));
                }
                if row.phase == (DevicePhase::Off {}) {
                    keys.push(key("s", "Start it"));
                } else {
                    if cfg!(target_os = "macos") {
                        keys.push(key("Enter", "Show in Simulator"));
                    }
                    keys.push(key("x", "Close it"));
                }
            }
            None => {
                lines.push(Line::from(Span::styled(
                    " This worktree has no device yet.",
                    theme.text(),
                )));
                keys.push(key("s", "Start one"));
            }
        }
        // Another worktree's device whose closing makes room.
        let numbered: Vec<Vec<Span>> = (closers.iter().zip(1..=9))
            .map(|(closer, n)| {
                vec![
                    Span::raw(" "),
                    Span::styled(format!(" {n} "), theme.key()),
                    Span::styled(format!(" {}", closer.label()), theme.text()),
                ]
            })
            .collect();
        keys.extend(numbered);
        keys.push(key("c", "Choose a kind"));
        lines.push(Line::default());
        lines.extend(keys.into_iter().map(Line::from));
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let pressed = key.pressed;
        let all = devices(ctx);
        let row = all.and_then(|all| row_of(all, &self.worktree));
        if is(pressed, "escape") {
            out.ui(Ui::Close);
        } else if is(pressed, "c") {
            out.ui(Ui::Overlay(Box::new(Kinds::new(self.worktree.clone()))));
        } else if all.is_none() {
            return true;
        } else if is(pressed, "s") {
            if all.is_some_and(|all| row.is_none() && all.bases.is_empty()) {
                out.ui(Ui::Overlay(Box::new(Kinds::new(self.worktree.clone()))));
            } else {
                act(&self.worktree, DeviceCommand::Open { base: None }, out);
            }
        } else if let Some(closer) =
            (1..=9)
                .position(|n| is(pressed, &n.to_string()))
                .and_then(|at| {
                    let row = row?;
                    self.wait(ctx, all?, row)?.closers.into_iter().nth(at)
                })
        {
            act(
                &closer.worktree,
                DeviceCommand::Close { delete: false },
                out,
            );
            out.message(Tone::Plain, "Closing that device to make room");
        } else if is(pressed, "x") && row.is_some() {
            act(&self.worktree, DeviceCommand::Close { delete: false }, out);
        } else if is(pressed, "enter") || is(pressed, "o") {
            let udid = row.and_then(|r| r.udid.as_deref());
            let set = all.and_then(|a| a.device_set.as_deref());
            match simulator(udid, set) {
                Some(program) => {
                    out.effect(Effect::Run(program));
                    out.message(Tone::Plain, "Opened Simulator");
                }
                None => out.message(Tone::Plain, "Simulator.app is on macOS only"),
            }
        }
        true
    }
}

/// The kinds of devices there are, to start one of for a worktree, as the
/// desktop app's palette lists them: the bases prepared, then the systems
/// installed to prepare one with.
pub struct Kinds {
    worktree: WorktreeRef,
    list: FuzzyList<DeviceCommand>,
    filled: bool,
}

impl Kinds {
    pub fn new(worktree: WorktreeRef) -> Self {
        let mut list = FuzzyList::new("› ", "Start a device of…");
        list.empty = "Asking rampantd for its devices…".into();
        Self {
            worktree,
            list,
            filled: false,
        }
    }

    fn fill(&mut self, all: &DevicesSnapshot) {
        let mut entries = Vec::new();
        for base in &all.bases {
            entries.push(
                Entry::new(
                    DeviceCommand::Open {
                        base: Some(base.id.clone()),
                    },
                    format!("{} · {}", base.model, base.system),
                )
                .group("Prepared"),
            );
        }
        for system in &all.installed {
            for model in &system.models {
                entries.push(
                    Entry::new(
                        DeviceCommand::AddBase {
                            model: Some(model.clone()),
                            system: Some(system.system.clone()),
                            apps: Vec::new(),
                        },
                        format!("{model} · {}", system.system),
                    )
                    .detail("prepares it first, which takes minutes")
                    .group("To prepare"),
                );
            }
        }
        self.list.empty = match all.looked {
            true => "No simulator systems are installed: add one in Xcode".into(),
            false => "rampantd is looking for simulator systems…".into(),
        };
        self.list.update_entries(entries);
        self.filled = true;
    }
}

impl View for Kinds {
    fn title(&self, _: &Ctx) -> String {
        "Choose a device".to_owned()
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Devices {}]
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, ctx: &Ctx, _: &mut Out) {
        if let Some(all) = devices(ctx) {
            self.fill(all);
        }
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], _: &mut Out) {
        if topics.contains(&Topic::Devices {})
            && let Some(all) = devices(ctx)
        {
            self.fill(all);
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(command) = self.list.selected().cloned() {
                    out.ui(Ui::Close);
                    let said = match command {
                        DeviceCommand::AddBase { .. } => {
                            "Preparing the device's kind; start it from its card once ready"
                        }
                        _ => "Starting the device",
                    };
                    act(&self.worktree, command, out);
                    out.message(Tone::Plain, said);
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
