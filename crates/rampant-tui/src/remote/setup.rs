//! Setting a server up, over everything: [`Setup`] drives
//! [`SetupMachine`] (the desktop app's Add server dialog) with a
//! [`ServerRunner`] on threads of its own, and [`Uninstall`] uninstalls
//! Rampant from a registered server.
//!
//! Adding asks for an SSH destination, suggesting the hosts of
//! `~/.ssh/config` that match what is typed (↑ ↓ pick one), checks the
//! server over SSH, and then connects to the Rampant there, offers to
//! install or update it (its three steps shown as they go), or says what
//! holds it back and what to run about it. A server it finds is
//! registered with the registry ([`super::Request::Add`], or
//! [`super::Request::RePair`] for one whose store changed); one already
//! registered is connected to again.
//!
//! Keys: Enter does what the step offers (connect, install, update, try
//! again, done), `d` shows the installation's details, `m` how to install
//! by hand, `c` copies the command to run, Esc cancels while it may.

use std::sync::{Arc, Mutex};

use rampant_client::ssh::HostIdentity;
use rampant_remote::ServerId;
use rampant_remote::hosts::ServerRecord;
use rampant_remote::servers::{
    InstallationDetails, ServerRunner, SetupEffect, SetupError, SetupEvent, SetupMachine,
    SetupPhase, SetupTarget, SkewKind, StepState, VerifiedServer, may_push_headless, ssh_config,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::{Info, Request};
use crate::event::Waker;
use crate::keys::is;
use crate::pickers::input::{Edit, Input};
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What sets servers up for `ctx`'s app: the registry's.
pub fn runner(ctx: &Ctx) -> Arc<dyn ServerRunner> {
    ctx.env.hosts.runner(ctx.env)
}

/// What a step's thread found, under the step it is of.
type Found = Arc<Mutex<Vec<(u64, SetupEvent)>>>;

pub struct Setup {
    machine: SetupMachine,
    runner: Arc<dyn ServerRunner>,
    input: Input,
    /// The hosts of the SSH config, once read.
    ssh_hosts: Arc<Mutex<Option<Vec<String>>>>,
    /// The suggested host the arrows are on, if they are on one.
    highlighted: Option<usize>,
    found: Found,
    /// The step running; what an older one finds is dropped.
    step: u64,
    waker: Waker,
    /// Effects of before it opened, run once it has the loop's waker.
    early: Vec<SetupEffect>,
    /// It updates a registered server rather than adding one.
    updating: bool,
    /// The command last copied, said under it.
    copied: bool,
}

impl Setup {
    fn new(runner: Arc<dyn ServerRunner>, machine: SetupMachine, early: Vec<SetupEffect>) -> Self {
        Self {
            machine,
            runner,
            input: Input::default(),
            ssh_hosts: Arc::default(),
            highlighted: None,
            found: Arc::default(),
            step: 0,
            waker: Waker::default(),
            early,
            updating: false,
            copied: false,
        }
    }

    /// Adds a server, to run `channel`.
    pub fn add(runner: Arc<dyn ServerRunner>, channel: String) -> Self {
        Self::new(runner, SetupMachine::new(channel), Vec::new())
    }

    /// Checks `record`'s server and updates the Rampant there.
    pub fn update(runner: Arc<dyn ServerRunner>, record: &ServerRecord) -> Self {
        let mut machine = SetupMachine::new(record.channel.clone());
        let early = machine.transition(SetupEvent::Connect {
            destination: record.destination.clone(),
        });
        let mut setup = Self::new(runner, machine, early);
        setup.input = Input::new(record.destination.clone());
        setup.updating = true;
        setup
    }

    pub fn phase(&self) -> &SetupPhase {
        &self.machine.phase
    }

    /// The SSH config's hosts that match what is typed and aren't added.
    fn suggested(&self, ctx: &Ctx) -> Vec<String> {
        let hosts = self
            .ssh_hosts
            .lock()
            .expect("hosts")
            .clone()
            .unwrap_or_default();
        let added: Vec<String> = (ctx.env.hosts.servers().iter())
            .map(|s| s.record.destination.clone())
            .collect();
        ssh_config::suggestions(&hosts, &added, self.input.text())
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    fn dispatch(&mut self, ctx: &Ctx, event: SetupEvent, out: &mut Out) {
        if matches!(event, SetupEvent::Connect { .. }) {
            self.copied = false;
        }
        for effect in self.machine.transition(event) {
            self.run(ctx, effect, out);
        }
    }

    /// Runs `work` on a thread of its own as the next step; what it finds
    /// is dispatched once it is done, unless another step started.
    fn spawn(&mut self, work: impl FnOnce(&dyn ServerRunner) -> SetupEvent + Send + 'static) {
        self.step += 1;
        let step = self.step;
        let runner = self.runner.clone();
        let found = self.found.clone();
        let waker = self.waker.clone();
        std::thread::Builder::new()
            .name("rampant-tui-setup".into())
            .spawn(move || {
                let event = work(runner.as_ref());
                found.lock().expect("found").push((step, event));
                waker.wake();
            })
            .expect("spawn a setup step's thread");
    }

    fn run(&mut self, ctx: &Ctx, effect: SetupEffect, out: &mut Out) {
        match effect {
            SetupEffect::RunPreflight(target) => {
                self.spawn(move |r| SetupEvent::PreflightDone(r.preflight(&target)));
            }
            SetupEffect::RunCopyBinaries { target, is_update } => {
                self.spawn(move |r| SetupEvent::Step1Done(r.copy_binaries(&target, is_update)));
            }
            SetupEffect::RunStartService(receipt) => {
                self.spawn(move |r| SetupEvent::Step2Done(r.start_service(&receipt)));
            }
            SetupEffect::RunVerifyService(receipt) => {
                self.spawn(move |r| SetupEvent::Step3Done(r.verify_service(&receipt)));
            }
            SetupEffect::Rollback(receipt) => {
                self.spawn(move |r| SetupEvent::RollbackFinished(r.rollback(&receipt)));
            }
            SetupEffect::CleanupStaging(receipt) => {
                let runner = self.runner.clone();
                std::thread::spawn(move || runner.cleanup_staging(&receipt));
            }
            SetupEffect::RegisterExisting(server) | SetupEffect::RegisterInstalled(server) => {
                self.register(ctx, server, out);
            }
            SetupEffect::RePairExisting {
                id,
                store_id,
                remote_bin,
                abandon_pending_launches,
            } => {
                out.ui(Ui::Remote(Request::RePair {
                    server: id.clone(),
                    store_id,
                    remote_bin,
                    force: abandon_pending_launches,
                }));
                self.dispatch(ctx, SetupEvent::Registered(Ok(id)), out);
            }
            SetupEffect::Close => out.ui(Ui::Close),
            SetupEffect::Complete(id) => {
                out.ui(Ui::Close);
                let name = ctx.env.hosts.get(&id).map(|s| s.name().to_owned());
                let host = name.unwrap_or_else(|| self.input.text().to_owned());
                out.message(Tone::Good, format!("Connected to {host}"));
            }
        }
    }

    /// Registers the server setup found, as the desktop app does: one
    /// registered already, by its store, is connected to again; one at a
    /// registered destination with another store asks to be re-paired.
    fn register(&mut self, ctx: &Ctx, server: VerifiedServer, out: &mut Out) {
        let servers = ctx.env.hosts.servers();
        let identity = HostIdentity {
            store_id: server.store_id.clone(),
            channel: server.channel.clone(),
        };
        if let Some(existing) = servers
            .iter()
            .find(|s| s.record.identity() == Some(identity.clone()))
        {
            let id = existing.id().clone();
            if self.updating || !existing.status.is_ready() {
                out.ui(Ui::Remote(Request::Reconnect(id.clone())));
            }
            return self.dispatch(ctx, SetupEvent::Registered(Ok(id)), out);
        }
        let moved = servers.iter().find(|s| {
            s.record.destination == server.destination
                && s.record.channel == server.channel
                && s.record.store_id != server.store_id
        });
        if let Some(existing) = moved {
            let event = SetupEvent::IdentityMismatchDetected {
                existing_id: existing.id().clone(),
                display_name: existing.name().to_owned(),
                expected_store_id: existing.record.store_id.clone(),
                actual_store_id: server.store_id,
                remote_bin: server.remote_bin,
                pending_launches: existing.record.pending_launches.len(),
            };
            return self.dispatch(ctx, event, out);
        }
        let record = new_record(servers, server);
        let id = record.id.clone();
        out.ui(Ui::Remote(Request::Add(Box::new(record))));
        self.dispatch(ctx, SetupEvent::Registered(Ok(id)), out);
    }

    /// What Enter does in the step it is at.
    fn primary(&self) -> Option<SetupEvent> {
        Some(match &self.machine.phase {
            SetupPhase::Destination { .. } | SetupPhase::Checking { .. } => return None,
            SetupPhase::PreflightBlocked { .. } => SetupEvent::Retry,
            SetupPhase::ProtocolSkew { kind, status, .. } => match kind {
                SkewKind::ServerOlder if may_push_headless(status) => SetupEvent::StartUpdate,
                _ => SetupEvent::Cancel,
            },
            SetupPhase::IdentityMismatch { .. } => SetupEvent::ConfirmRePair,
            SetupPhase::ConfirmInstall { .. } => SetupEvent::StartInstall,
            SetupPhase::Installing {
                registered_id: Some(_),
                ..
            } => SetupEvent::Done,
            SetupPhase::Installing {
                error: Some(_),
                rolling_back: false,
                ..
            } => SetupEvent::Retry,
            SetupPhase::Installing { .. } => return None,
        })
    }

    /// The command to run in a terminal, if the step offers one.
    fn to_run(&self) -> Option<String> {
        match &self.machine.phase {
            SetupPhase::PreflightBlocked { error, .. } => error.command.clone(),
            SetupPhase::ConfirmInstall { target, .. } => {
                Some(InstallationDetails::manual_command(&target.channel))
            }
            _ => None,
        }
    }

    fn lines(&self, ctx: &Ctx) -> Vec<Line<'static>> {
        let theme = ctx.theme;
        let text = |s: String| Line::from(Span::styled(s, theme.text()));
        let muted = |s: String| Line::from(Span::styled(s, theme.muted()));
        let bad = |s: String| Line::from(Span::styled(s, Tone::Bad.style(theme)));
        let mut lines = vec![
            Line::from(Span::styled(self.machine.phase.heading(), theme.strong())),
            Line::default(),
        ];
        match &self.machine.phase {
            SetupPhase::Destination { error, .. } => {
                lines.push(muted(
                    "The server's SSH destination, as `ssh` takes it.".into(),
                ));
                lines.push(Line::default());
                // The field goes here.
                lines.push(Line::default());
                if let Some(error) = error {
                    lines.push(bad(error.clone()));
                }
                let suggested = self.suggested(ctx);
                if !suggested.is_empty() {
                    lines.push(Line::default());
                    lines.push(muted("From your SSH config:".into()));
                    for (i, host) in suggested.iter().enumerate() {
                        let style = match self.highlighted == Some(i) {
                            true => theme.selected(true),
                            false => theme.text(),
                        };
                        lines.push(Line::from(Span::styled(format!("  {host}"), style)));
                    }
                }
            }
            SetupPhase::Checking { target } => {
                lines.push(muted(format!("Checking {} over SSH…", target.destination)));
            }
            SetupPhase::PreflightBlocked {
                error, manual_open, ..
            } => {
                lines.push(text(error.message.clone()));
                if let Some(command) = &error.command {
                    lines.push(Line::default());
                    lines.push(muted("Run this in a terminal, then try again:".into()));
                    lines.push(text(format!("  {command}")));
                }
                if let Some(output) = &error.output {
                    lines.push(Line::default());
                    lines.extend(output.lines().map(|l| muted(format!("  {l}"))));
                }
                if *manual_open {
                    lines.push(Line::default());
                    lines.push(muted("Install by hand on the server:".into()));
                    lines.push(text(format!(
                        "  {}",
                        InstallationDetails::manual_command(&self.machine.channel)
                    )));
                }
            }
            SetupPhase::ProtocolSkew {
                target,
                kind,
                status,
                ..
            } => {
                let host = target.host_label();
                lines.push(text(match kind {
                    SkewKind::ServerOlder if may_push_headless(status) => format!(
                        "The Rampant on {host} is older than this one. Update it to this version? Its agents keep running."
                    ),
                    SkewKind::ServerOlder => format!(
                        "The Rampant on {host} is older than this one and is that machine's own installation. Update it there."
                    ),
                    SkewKind::DesktopOlder => format!(
                        "{host} runs a newer Rampant than this one. Update Rampant here to use it."
                    ),
                    SkewKind::Incompatible => format!(
                        "{host} runs a Rampant that this one can't talk to."
                    ),
                }));
            }
            SetupPhase::IdentityMismatch {
                display_name,
                expected_store_id,
                actual_store_id,
                pending_launches,
                ..
            } => {
                lines.push(text(format!(
                    "{display_name} answers with another store than the one this machine paired with ({expected_store_id}, now {actual_store_id}). Pair with it anew if it was reinstalled."
                )));
                if *pending_launches > 0 {
                    lines.push(bad(format!(
                        "{} it hasn't decided on would be given up: press a to pair anyway.",
                        rampant_view::fmt::plural(*pending_launches, "launch", "launches")
                    )));
                }
            }
            SetupPhase::ConfirmInstall {
                target,
                details,
                details_open,
                manual_open,
            } => {
                lines.push(text(format!(
                    "Rampant isn't installed on {} for {}. Install this version there? It runs as a user service that outlives logging out.",
                    target.host_label(),
                    details.account
                )));
                if *details_open {
                    lines.push(Line::default());
                    lines.push(muted(format!("  Installs in   {}", details.install_dir)));
                    lines.push(muted(format!("  Links         {}", details.bin_link)));
                    lines.push(muted(format!("  Service       {}", details.unit_path)));
                }
                if *manual_open {
                    lines.push(Line::default());
                    lines.push(muted("Or install it by hand on the server:".into()));
                    lines.push(text(format!(
                        "  {}",
                        InstallationDetails::manual_command(&target.channel)
                    )));
                }
            }
            SetupPhase::Installing {
                steps,
                error,
                rolling_back,
                rolled_back,
                rollback_error,
                ..
            } => {
                for step in steps.iter() {
                    let (glyph, tone, more) = match &step.state {
                        StepState::Pending => ("○", Tone::Plain, None),
                        StepState::Running => ("◌", Tone::Busy, None),
                        StepState::Passed { detail } => ("✓", Tone::Good, detail.clone()),
                        StepState::Failed { message } => ("✗", Tone::Bad, Some(message.clone())),
                    };
                    let mut spans = vec![
                        Span::styled(format!("{glyph} "), tone.style(theme)),
                        Span::styled(step.title, theme.text()),
                    ];
                    if let Some(more) = more {
                        spans.push(Span::styled(format!("  {more}"), theme.faint()));
                    }
                    lines.push(Line::from(spans));
                }
                if let Some(error) = error {
                    lines.push(Line::default());
                    lines.push(bad(error.clone()));
                }
                if *rolling_back {
                    lines.push(muted("Undoing what was installed…".into()));
                } else if *rolled_back {
                    lines.push(muted("What was installed was undone.".into()));
                }
                if let Some(e) = rollback_error {
                    lines.push(bad(format!("Couldn't undo it: {e}")));
                }
            }
        }
        if self.copied {
            lines.push(Line::default());
            lines.push(muted("Copied.".into()));
        }
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(self.hint(), theme.faint())));
        lines
    }

    fn hint(&self) -> String {
        let mut keys = Vec::new();
        match &self.machine.phase {
            SetupPhase::Destination { .. } => keys.push("Enter connects · ↑ ↓ suggested hosts"),
            SetupPhase::ConfirmInstall { .. } => {
                keys.push("Enter installs · d details · m by hand · c copies the command")
            }
            SetupPhase::PreflightBlocked { error, .. } if error.command.is_some() => {
                keys.push("Enter tries again · c copies the command")
            }
            _ => match self.primary() {
                Some(SetupEvent::Done) => keys.push("Enter: done"),
                Some(SetupEvent::Retry) => keys.push("Enter tries again"),
                Some(SetupEvent::StartUpdate) => keys.push("Enter updates"),
                Some(SetupEvent::ConfirmRePair) => keys.push("Enter pairs anew"),
                Some(SetupEvent::Cancel) => keys.push("Enter closes"),
                _ => {}
            },
        }
        if self.machine.phase.can_dismiss_with_escape() {
            keys.push("Esc cancels");
        }
        keys.join(" · ")
    }

    /// The row of the destination field in `area`.
    fn field(&self, area: Rect) -> Rect {
        Rect {
            y: area.y + 4,
            height: 1,
            ..area
        }
    }
}

/// A new record for `server`, named after its host unless another
/// account there has that name.
fn new_record(servers: &[Info], server: VerifiedServer) -> ServerRecord {
    let taken = servers.iter().any(|s| s.name() == server.display_name);
    let name = match taken {
        true => (server.destination.strip_prefix("ssh://"))
            .unwrap_or(&server.destination)
            .to_owned(),
        false => server.display_name,
    };
    let mut record = ServerRecord::new(
        ServerId::generate(),
        name,
        server.destination,
        server.store_id,
        server.channel,
    );
    record.remote_bin = server.remote_bin;
    record
}

impl View for Setup {
    fn title(&self, _: &Ctx) -> String {
        match self.updating {
            true => "Update server".to_owned(),
            false => "Add server".to_owned(),
        }
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        self.waker = ctx.env.waker.clone();
        if !self.updating {
            let hosts = self.ssh_hosts.clone();
            let waker = self.waker.clone();
            std::thread::spawn(move || {
                // Tests don't see the hosts of whoever runs them.
                let found = (rampant_core::os::home_dir().filter(|_| !cfg!(test)))
                    .map(|home| ssh_config::hosts(&home))
                    .unwrap_or_default();
                *hosts.lock().expect("hosts") = Some(found);
                waker.wake();
            });
        }
        for effect in std::mem::take(&mut self.early) {
            self.run(ctx, effect, out);
        }
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        let found = std::mem::take(&mut *self.found.lock().expect("found"));
        for (step, event) in found {
            if step == self.step {
                self.dispatch(ctx, event, out);
            }
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let inner = Rect {
            x: area.x + 1,
            width: area.width.saturating_sub(2),
            ..area
        };
        Paragraph::new(self.lines(ctx))
            .wrap(Wrap { trim: false })
            .render(inner, buf);
        if matches!(self.machine.phase, SetupPhase::Destination { .. }) {
            let placeholder = "build or dev@example.com";
            (self.input).render("ssh ", placeholder, ctx.theme, self.field(inner), buf);
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let inner = Rect {
            x: area.x + 1,
            width: area.width.saturating_sub(2),
            ..area
        };
        matches!(self.machine.phase, SetupPhase::Destination { .. })
            .then(|| self.input.cursor_at("ssh ", self.field(inner)))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "escape") {
            if self.machine.phase.can_dismiss_with_escape() {
                self.dispatch(ctx, SetupEvent::Cancel, out);
            }
            return true;
        }
        if let SetupPhase::Destination { .. } = self.machine.phase {
            let suggested = self.suggested(ctx);
            if is(p, "down") || is(p, "ctrl-n") {
                let next = self.highlighted.map_or(0, |i| i + 1);
                self.highlighted = (next < suggested.len()).then_some(next);
            } else if is(p, "up") || is(p, "ctrl-p") {
                self.highlighted = match self.highlighted {
                    Some(0) => None,
                    Some(i) => Some(i - 1),
                    None => suggested.len().checked_sub(1),
                };
            } else if is(p, "enter") {
                let destination = (self.highlighted.and_then(|i| suggested.get(i).cloned()))
                    .unwrap_or_else(|| self.input.text().trim().to_owned());
                self.input.set(destination.clone());
                self.highlighted = None;
                self.dispatch(ctx, SetupEvent::Connect { destination }, out);
            } else if self.input.key(p) == Edit::Changed {
                if let SetupPhase::Destination { destination, error } = &mut self.machine.phase {
                    *destination = self.input.text().to_owned();
                    *error = None;
                }
                self.highlighted = None;
            }
            return true;
        }
        if is(p, "enter") {
            if let Some(event) = self.primary() {
                self.dispatch(ctx, event, out);
            }
        } else if is(p, "d") {
            self.dispatch(ctx, SetupEvent::ToggleDetails, out);
        } else if is(p, "m") {
            self.dispatch(ctx, SetupEvent::ToggleManual, out);
        } else if is(p, "a")
            && matches!(&self.machine.phase, SetupPhase::IdentityMismatch { pending_launches, .. } if *pending_launches > 0)
        {
            self.dispatch(ctx, SetupEvent::ConfirmAbandonAndRePair, out);
        } else if is(p, "c")
            && let Some(command) = self.to_run()
        {
            out.effect(crate::app::Effect::Copy(command));
            self.copied = true;
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        if let SetupPhase::Destination { destination, error } = &mut self.machine.phase {
            self.input.insert(text.trim());
            *destination = self.input.text().to_owned();
            *error = None;
        }
        true
    }
}

/// Uninstalling Rampant from a server: it is forgotten here once Rampant
/// is gone from it.
pub struct Uninstall {
    server: ServerId,
    name: String,
    result: Arc<Mutex<Option<Result<(), SetupError>>>>,
    failed: Option<String>,
}

impl Uninstall {
    pub fn start(runner: Arc<dyn ServerRunner>, record: &ServerRecord, ctx: &Ctx) -> Self {
        let mut target = SetupTarget::new(record.destination.clone(), record.channel.clone());
        target.remote_bin = record.remote_bin.clone();
        let store_id = record.store_id.clone();
        let result: Arc<Mutex<Option<Result<(), SetupError>>>> = Arc::default();
        let (into, waker) = (result.clone(), ctx.env.waker.clone());
        std::thread::Builder::new()
            .name("rampant-tui-uninstall".into())
            .spawn(move || {
                let done = runner.uninstall(&target, &store_id);
                *into.lock().expect("result") = Some(done);
                waker.wake();
            })
            .expect("spawn the uninstall's thread");
        Self {
            server: record.id.clone(),
            name: record.display_name.clone(),
            result,
            failed: None,
        }
    }
}

impl View for Uninstall {
    fn title(&self, _: &Ctx) -> String {
        format!("Uninstall Rampant from {}", self.name)
    }

    fn woken(&mut self, _: &Ctx, out: &mut Out) {
        match self.result.lock().expect("result").take() {
            Some(Ok(())) => {
                out.ui(Ui::Close);
                out.ui(Ui::Remote(Request::Remove {
                    server: self.server.clone(),
                    force: true,
                }));
                out.message(
                    Tone::Good,
                    format!("Uninstalled Rampant from {}", self.name),
                );
            }
            Some(Err(e)) => {
                self.failed = Some(format!("Couldn't uninstall Rampant. {}", e.detail()))
            }
            None => {}
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let (text, style): (String, Style) = match &self.failed {
            Some(why) => (why.clone(), Tone::Bad.style(theme)),
            None => (
                format!("Uninstalling Rampant from {}…", self.name),
                theme.muted(),
            ),
        };
        let lines = vec![
            Line::from(Span::styled(format!(" {text}"), style)),
            Line::default(),
            Line::from(Span::styled(" Esc closes", theme.faint())),
        ];
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if is(key.pressed, "escape") {
            out.ui(Ui::Close);
        }
        true
    }
}
