//! Diagnostics (`show-diagnostics`), as the desktop app's
//! `shell/diagnostics.rs`: `rampant doctor`'s checks of the installation,
//! rampantd, the config, the harnesses and tools, run on a thread of their
//! own while the overlay shows them as they finish. What needs looking at
//! comes first; Tab shows every check. A finding's remedy runs with Enter:
//! the checks again, or the config file in the editor at its line. `c`
//! copies the report, which leaves out paths, profile names and raw errors.
//!
//! [`support`] reaches the channel's logs, data folder and crash reports
//! and copies support info; [`debug_info`] copies what rampantd knows of a
//! session. [`open_file`] opens a file in `$VISUAL` / `$EDITOR` on the
//! terminal, the TUI suspended meanwhile ([`External`]).

pub mod debug_info;
pub mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rampant_core::channel::ChannelPaths;
use rampant_doctor::{Action as Remedy, Cancellation, Finding, Report, Severity, State};
use rampant_protocol::{AppConfig, Topic};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::Effect;
use crate::event::Waker;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// A program to run: on the terminal, the TUI suspended until it ends
/// (`wait`), or beside it, as the file manager is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct External {
    pub program: String,
    pub args: Vec<String>,
    /// Whether it has the terminal until it ends.
    pub wait: bool,
}

impl External {
    /// Runs it: waits for one that has the terminal, starts the others
    /// apart.
    pub fn run(&self) -> anyhow::Result<()> {
        use anyhow::Context as _;
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args);
        if self.wait {
            let status = command
                .status()
                .with_context(|| format!("Couldn't run {}", self.program))?;
            if !status.success() {
                anyhow::bail!("{} ended with {status}", self.program);
            }
        } else {
            use std::process::Stdio;
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("Couldn't run {}", self.program))?;
        }
        Ok(())
    }
}

/// The editor the environment names, `$VISUAL` then `$EDITOR`, split into
/// its program and arguments; `vi` where neither is set.
pub fn editor(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| var(name))
        .map(|v| v.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .find(|words| !words.is_empty())
        .unwrap_or_else(|| vec!["vi".to_owned()])
}

/// `editor` on `path`, at `line` the way the editor takes one.
pub fn edit_command(editor: &[String], path: &Path, line: Option<u32>) -> External {
    let (program, rest) = editor.split_first().expect("an editor");
    let mut args = rest.to_vec();
    let path = path.display().to_string();
    let name = Path::new(program)
        .file_name()
        .map_or_else(|| program.clone(), |n| n.to_string_lossy().into_owned());
    match line {
        Some(line) if ["code", "cursor", "codium", "windsurf"].contains(&name.as_str()) => {
            args.extend(["-g".to_owned(), format!("{path}:{line}")]);
        }
        Some(line) if ["hx", "helix", "zed", "subl", "kak"].contains(&name.as_str()) => {
            if name == "kak" {
                args.extend([format!("+{line}"), path]);
            } else {
                args.push(format!("{path}:{line}"));
            }
        }
        Some(line) => args.extend([format!("+{line}"), path]),
        None => args.push(path),
    }
    External {
        program: program.clone(),
        args,
        wait: true,
    }
}

/// Opens `path` in the user's editor on the terminal, at `line` if given.
pub fn open_file(path: &Path, line: Option<u32>, out: &mut Out) {
    let editor = editor(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    out.effect(Effect::Run(edit_command(&editor, path, line)));
}

/// The config file rampantd reads, else the one this process would.
pub fn config_path(config: Option<&AppConfig>) -> Option<PathBuf> {
    match config {
        Some(config) => Some(PathBuf::from(&config.path)),
        None => rampant_config::path_from_process(),
    }
}

/// What the overlay shows of the checks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Warnings and errors, the worst first.
    #[default]
    Review,
    All,
}

impl Filter {
    fn rows(self, report: &Report) -> Vec<&Finding> {
        let mut rows: Vec<&Finding> = (report.findings.iter())
            .filter(|f| self == Self::All || f.severity >= Severity::Warning)
            .collect();
        if self == Self::Review {
            rows.sort_by_key(|f| std::cmp::Reverse(f.severity));
        }
        rows
    }
}

/// The checks under way on their thread: the last report they sent.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Option<Report>>>);

/// Stops the checks when the overlay goes.
struct Run {
    cancel: Cancellation,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// What the overlay is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The checks, to read and act on.
    Page,
    /// Collecting support info, copied once the checks end.
    SupportInfo,
}

pub struct Diagnostics {
    mode: Mode,
    paths: Option<ChannelPaths>,
    config: Option<AppConfig>,
    filter: Filter,
    /// The finding under the cursor, by its place in the list.
    at: usize,
    /// The last complete report, shown while the checks run again.
    previous: Option<Report>,
    current: Report,
    shared: Shared,
    run: Option<Run>,
    /// Starts no thread, for tests: reports come by [`Self::reported`].
    still: bool,
}

fn starting() -> Report {
    Report {
        timestamp_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        state: State::Running,
        findings: Vec::new(),
        completed: 0,
        total: 0,
    }
}

impl Diagnostics {
    pub fn new(mode: Mode, paths: Option<ChannelPaths>, config: Option<AppConfig>) -> Self {
        Self {
            mode,
            paths,
            config,
            filter: Filter::default(),
            at: 0,
            previous: None,
            current: starting(),
            shared: Shared::default(),
            run: None,
            still: false,
        }
    }

    /// The overlay without a thread of checks, for tests.
    pub fn still(mode: Mode) -> Self {
        Self {
            still: true,
            ..Self::new(mode, None, None)
        }
    }

    pub fn report(&self) -> &Report {
        &self.current
    }

    /// Runs the checks again, the last complete results kept meanwhile.
    pub fn start(&mut self, waker: &Waker) {
        self.run = None;
        let last = std::mem::replace(&mut self.current, starting());
        if last.state == State::Complete {
            self.previous = Some(last);
        }
        if self.still {
            return;
        }
        let Some(paths) = self.paths.clone() else {
            self.current.worker_failed();
            return;
        };
        let config = self.config.clone();
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let shared = self.shared.clone();
        let waker = waker.clone();
        let spawned = std::thread::Builder::new()
            .name("rampant-tui-diagnostics".into())
            .spawn(move || {
                let send = |report: &Report| {
                    *shared.0.lock().expect("diagnostics") = Some(report.clone());
                    waker.wake();
                };
                let report = rampant_doctor::run_app(paths, config.as_ref(), &token, send);
                send(&report);
            });
        if spawned.is_err() {
            self.current.worker_failed();
            return;
        }
        self.run = Some(Run { cancel });
    }

    /// The checks reported `report`.
    pub fn reported(&mut self, report: Report, out: &mut Out) {
        if report.state == State::Complete {
            self.previous = None;
        }
        self.current = report;
        if self.mode == Mode::SupportInfo && self.current.state != State::Running {
            self.run = None;
            let text = match &self.paths {
                Some(paths) => {
                    support::support_info(paths, &support::os_name(), &self.current.text())
                }
                None => self.current.text(),
            };
            out.effect(Effect::Copy(text));
            out.message(Tone::Good, "Copied support info");
            out.ui(Ui::Close);
        }
    }

    /// The report the list shows: the current one, else while it has
    /// nothing yet, the last complete one.
    fn shown(&self) -> &Report {
        match &self.previous {
            Some(previous) if self.current.findings.is_empty() => previous,
            _ => &self.current,
        }
    }

    fn remedy(&mut self, ctx: &Ctx, out: &mut Out) {
        let rows = self.filter.rows(self.shown());
        let Some(f) = rows.get(self.at) else {
            return;
        };
        match (f.action, &f.config_path) {
            (Some(Remedy::OpenConfig), Some(path)) => {
                let path = match &f.file {
                    Some(file) => path.parent().map_or_else(|| path.clone(), |d| d.join(file)),
                    None => path.clone(),
                };
                open_file(&path, f.line, out);
            }
            (Some(_), _) => self.start(&ctx.env.waker),
            (None, _) => {}
        }
    }
}

fn glyph(severity: Severity) -> (&'static str, Tone) {
    match severity {
        Severity::Error => ("✗", Tone::Bad),
        Severity::Warning => ("!", Tone::Busy),
        Severity::Info => ("i", Tone::Plain),
        Severity::Pass => ("✓", Tone::Good),
        Severity::Skipped => ("–", Tone::Plain),
    }
}

impl View for Diagnostics {
    fn title(&self, _: &Ctx) -> String {
        match self.mode {
            Mode::Page => "Diagnostics".to_owned(),
            Mode::SupportInfo => "Support info".to_owned(),
        }
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Workspace {}]
    }

    fn opened(&mut self, ctx: &Ctx, _: &mut Out) {
        if self.paths.is_none() {
            self.paths = ctx.env.paths.clone();
        }
        if self.config.is_none() {
            self.config = ctx.sync.workspace().and_then(|w| w.config.clone());
        }
        self.start(&ctx.env.waker);
    }

    fn woken(&mut self, _: &Ctx, out: &mut Out) {
        let report = self.shared.0.lock().expect("diagnostics").take();
        if let Some(report) = report {
            self.reported(report, out);
        }
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], _: &mut Out) {
        if !topics.contains(&Topic::Workspace {}) || self.mode != Mode::Page {
            return;
        }
        let config = ctx.sync.workspace().and_then(|w| w.config.as_ref());
        let changed = match (&self.config, config) {
            (Some(old), Some(new)) => old.path != new.path || old.diagnostics != new.diagnostics,
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.config = config.cloned();
            self.start(&ctx.env.waker);
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let [head, list, hints] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        let report = self.shown();
        let running = self.current.state == State::Running;
        let status = if running {
            if self.current.total > 0 {
                format!(
                    "Checking… {} of {}",
                    self.current.completed, self.current.total
                )
            } else {
                "Checking…".to_owned()
            }
        } else {
            let issues = Filter::Review.rows(report).len();
            match (self.current.state, issues) {
                (State::Complete, 0) => "Everything checked is fine".to_owned(),
                (State::Complete, 1) => "1 thing to look at".to_owned(),
                (State::Complete, n) => format!("{n} things to look at"),
                (State::Cancelled, _) => "The checks were stopped".to_owned(),
                (State::Failed, _) => "The checks couldn't run".to_owned(),
                (State::Running, _) => unreachable!(),
            }
        };
        let tone = match report.severity() {
            _ if running => Tone::Busy,
            Some(Severity::Error) => Tone::Bad,
            Some(Severity::Warning) => Tone::Busy,
            _ => Tone::Good,
        };
        let shows = match self.filter {
            Filter::Review => "what needs looking at",
            Filter::All => "every check",
        };
        Paragraph::new(vec![
            Line::from(Span::styled(format!(" {status}"), tone.style(theme))),
            Line::from(Span::styled(format!(" Showing {shows}"), theme.faint())),
        ])
        .render(head, buf);
        if self.mode == Mode::SupportInfo {
            Paragraph::new(Line::from(Span::styled(
                " Support info is copied once the checks end: the version, the channel, the OS and the report, without paths, profile names or raw errors.",
                theme.muted(),
            )))
            .wrap(ratatui::widgets::Wrap { trim: true })
            .render(list, buf);
            return;
        }
        let rows = self.filter.rows(report);
        let mut lines = Vec::new();
        let mut cursor_line = 0;
        let mut section = None;
        if rows.is_empty() && !running {
            lines.push(Line::from(Span::styled(
                " Nothing to look at. Tab shows every check.",
                theme.faint(),
            )));
        }
        let width = usize::from(list.width).saturating_sub(6);
        for (i, f) in rows.iter().enumerate() {
            if self.filter == Filter::All && section != Some(f.section) {
                section = Some(f.section);
                lines.push(Line::from(Span::styled(
                    format!(" {}", f.section.title()),
                    theme.strong(),
                )));
            }
            let (mark, tone) = glyph(f.severity);
            let selected = i == self.at.min(rows.len() - 1);
            if selected {
                cursor_line = lines.len();
            }
            let line = Line::from(vec![
                Span::styled(if selected { " › " } else { "   " }, theme.accent()),
                Span::styled(mark, tone.style(theme)),
                Span::raw(" "),
                Span::styled(f.label.clone(), theme.text()),
                Span::styled(format!("  {}", f.value), theme.muted()),
            ]);
            lines.push(if selected {
                line.style(theme.selected(true))
            } else {
                line
            });
            if !selected {
                continue;
            }
            let more = |text: &str, style, lines: &mut Vec<Line>| {
                for l in crate::settings::wrap(text, width) {
                    lines.push(Line::from(Span::styled(format!("      {l}"), style)));
                }
            };
            if let Some(effect) = f.effect {
                more(effect, theme.text(), &mut lines);
            }
            for e in &f.evidence {
                more(e, theme.faint(), &mut lines);
            }
            if let Some(remedy) = f.remedy {
                more(remedy, theme.muted(), &mut lines);
            }
            if let Some(action) = f.action {
                let label = match action {
                    Remedy::OpenConfig if f.config_path.is_none() => {
                        "Recheck config location".to_owned()
                    }
                    Remedy::OpenConfig => {
                        let file = f.file.as_deref().unwrap_or("the config file");
                        f.line.map_or_else(
                            || format!("Open {file}"),
                            |n| format!("Open {file} at line {n}"),
                        )
                    }
                    Remedy::Retry => "Retry checks".to_owned(),
                    Remedy::Recheck => "Recheck".to_owned(),
                };
                lines.push(Line::from(vec![
                    Span::raw("      "),
                    Span::styled(" Enter ", theme.key()),
                    Span::styled(format!(" {label}"), theme.accent()),
                ]));
            }
        }
        let height = usize::from(list.height).max(1);
        let top = cursor_line
            .saturating_sub(height / 2)
            .min(lines.len().saturating_sub(height));
        Paragraph::new(lines.into_iter().skip(top).collect::<Vec<_>>()).render(list, buf);
        let mut spans = vec![Span::raw(" ")];
        for (key, what) in [
            ("↑↓", "move"),
            ("Enter", "remedy"),
            ("Tab", "all / issues"),
            ("r", "check again"),
            ("c", "copy report"),
            ("o", "config file"),
            ("Esc", "close"),
        ] {
            spans.push(Span::styled(format!(" {key} "), theme.key()));
            spans.push(Span::styled(format!(" {what}  "), theme.muted()));
        }
        Paragraph::new(Line::from(spans)).render(hints, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "escape") || is(p, "q") {
            out.ui(Ui::Close);
            return true;
        }
        if self.mode == Mode::SupportInfo {
            return true;
        }
        let n = self.filter.rows(self.shown()).len();
        if is(p, "up") || is(p, "k") {
            self.at = self.at.min(n.saturating_sub(1)).saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.at = (self.at + 1).min(n.saturating_sub(1));
        } else if is(p, "tab") || is(p, "shift-tab") {
            self.filter = match self.filter {
                Filter::Review => Filter::All,
                Filter::All => Filter::Review,
            };
            self.at = 0;
        } else if is(p, "enter") {
            self.remedy(ctx, out);
        } else if is(p, "r") {
            self.start(&ctx.env.waker);
        } else if is(p, "c") {
            let partial = self.current.state != State::Complete;
            out.effect(Effect::Copy(self.shown().text()));
            out.message(
                Tone::Good,
                if partial {
                    "Copied the partial diagnostics report"
                } else {
                    "Copied diagnostics report"
                },
            );
        } else if is(p, "o") {
            match config_path(self.config.as_ref()) {
                Some(path) => open_file(&path, None, out),
                None => out.message(Tone::Bad, "No config file is known"),
            }
        }
        true
    }

    fn command(&mut self, _: &Ctx, cmd: rampant_keymap::Cmd, out: &mut Out) -> bool {
        if cmd == rampant_keymap::Cmd::ShowDiagnostics {
            out.ui(Ui::Close);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests;
