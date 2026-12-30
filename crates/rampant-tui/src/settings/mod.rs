//! The settings page (`show-settings`) in the main pane, as the desktop
//! app's `settings.rs`: the config file's settings a section at a time.
//!
//! The file stays the only place a setting lives. The page draws what
//! rampantd publishes of it (`AppConfig::settings`): each row's value in
//! force and where it comes from. A change asks rampantd to write that one
//! key (`Action::SetConfig`) and shows as pending until rampantd has read
//! the file back, so the desktop app and the TUI always show the same
//! file. A row is read-only while rampantd can't write it: the channel's
//! entry sets it, the file spells it in a form rampantd doesn't edit, the
//! file doesn't read, or rampantd is away.
//!
//! The rows are `rampant_view::settings`', but for those only a window
//! draws ([`gui_only`]): text size, pane opacity, the spinner, terminal
//! fonts and padding. Sections of lists and mappings (profiles, keys,
//! scripts, every setting) are listed as they are in force, to be edited in
//! the file (`e` opens it at the line).
//!
//! [`commands`] runs the commands of this package: settings, themes,
//! diagnostics, support and updates.

pub mod commands;
mod draw;
pub use draw::wrap;
mod edit;

use std::cell::Cell;
use std::collections::HashMap;

use rampant_keymap::Cmd;
use rampant_model::ActionId;
use rampant_model::config::{Lock, Setting, Severity, Source};
use rampant_protocol::{
    ActResult, Action, AppConfig, FetchBody, FetchError, FetchId, FetchReq, RepoRoot, Topic,
};
pub use rampant_view::settings::Section;
use rampant_view::settings::{Control, Row};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::keys::is;
use crate::pickers::input::Input;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Whether `key` only means something in a window: the TUI draws text at
/// the terminal's size, in its font, without fading or animating.
pub fn gui_only(key: &str) -> bool {
    matches!(
        key,
        "ui.text_size"
            | "ui.inactive_pane_opacity"
            | "ui.spinner"
            | "ui.spinner_color"
            | "terminal.font_family"
            | "terminal.font_size"
            | "terminal.line_height"
            | "terminal.padding_color"
            // The terminal the TUI runs in decides what Option types.
            | "terminal.option_as_meta"
    )
}

/// The sections the TUI offers, in order: the desktop app's, but for
/// Devices off macOS.
pub fn sections() -> Vec<Section> {
    (Section::ORDINARY.into_iter())
        .chain(Section::ADVANCED)
        .filter(|s| *s != Section::Devices || cfg!(target_os = "macos"))
        .collect()
}

/// The rows of `section` the TUI shows.
pub fn rows(section: Section) -> impl Iterator<Item = &'static Row> {
    section.rows().filter(|row| !gui_only(row.key))
}

/// A line of the page that the cursor stops on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Row(&'static str),
    /// A setting listed as it is in force, by key.
    Listed(String),
    /// One of the project roots, by path.
    Root(String),
    AddRoot,
    /// A registered server, whose menu Enter opens ([`crate::remote`]).
    Server(crate::remote::ServerId),
    AddServer,
}

/// Why every control is read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    /// rampantd isn't there to write the file.
    Daemon,
    /// The file doesn't read, so nothing of it applies.
    File,
}

/// A write rampantd hasn't published yet.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    value: Option<String>,
    action: ActionId,
    acked: bool,
}

/// A write rampantd refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub key: String,
    pub why: String,
    /// The value in force when it was refused.
    was: Option<String>,
}

/// The project roots, while the Projects section shows.
#[derive(Debug, Default)]
struct Roots {
    asked: Option<FetchId>,
    listed: Option<Vec<RepoRoot>>,
    failed: Option<String>,
    /// The root whose removal waits for a second Enter.
    confirming: Option<String>,
}

pub struct Settings {
    section: Section,
    /// The cursor, by its place among the section's stops.
    at: usize,
    /// A menu or a text field over the row.
    edit: Option<edit::Edit>,
    pending: HashMap<String, Pending>,
    /// The key rampantd last refused to write, and why.
    refused: Option<Refused>,
    roots: Roots,
    /// The first line shown, kept between draws.
    scroll: Cell<usize>,
}

impl Settings {
    pub fn new(section: Section) -> Self {
        Self {
            section,
            at: 0,
            edit: None,
            pending: HashMap::new(),
            refused: None,
            roots: Roots::default(),
            scroll: Cell::new(0),
        }
    }

    pub fn section(&self) -> Section {
        self.section
    }

    /// The write rampantd last refused, until its key changes.
    pub fn refused(&self) -> Option<&Refused> {
        self.refused.as_ref()
    }

    /// Shows `section`, its first stop under the cursor.
    pub fn show(&mut self, section: Section, out: &mut Out) {
        if self.section != section {
            self.section = section;
            self.at = 0;
            self.edit = None;
            self.scroll.set(0);
        }
        if section == Section::Projects {
            self.list_roots(out);
        }
    }

    fn list_roots(&mut self, out: &mut Out) {
        self.roots.asked = None;
        out.fetch(FetchReq::Repos {});
    }

    /// The section's stops, in order.
    pub fn stops(&self, servers: &[crate::remote::Info], config: Option<&AppConfig>) -> Vec<Stop> {
        let mut stops: Vec<Stop> = rows(self.section).map(|r| Stop::Row(r.key)).collect();
        if self.section == Section::Servers {
            stops.extend(servers.iter().map(|s| Stop::Server(s.id().clone())));
            stops.push(Stop::AddServer);
        }
        if self.section == Section::Projects {
            for root in self.roots.listed.iter().flatten() {
                stops.push(Stop::Root(root.path.clone()));
            }
            stops.push(Stop::AddRoot);
        }
        if let Some(config) = config {
            stops.extend(
                (config.settings.iter())
                    .filter(|s| self.section.lists(s) && !gui_only(&s.key))
                    .map(|s| Stop::Listed(s.key.clone())),
            );
        }
        stops
    }

    fn stop(&self, servers: &[crate::remote::Info], config: Option<&AppConfig>) -> Option<Stop> {
        let stops = self.stops(servers, config);
        stops
            .get(self.at.min(stops.len().saturating_sub(1)))
            .cloned()
    }

    /// The value shown for `key`: one being written, else rampantd's.
    pub fn value(&self, config: &AppConfig, key: &str) -> Option<String> {
        if let Some(p) = self.pending.get(key) {
            return Some(p.value.clone().unwrap_or_default());
        }
        setting(config, key).map(|s| s.value.clone())
    }

    /// Whether `key` waits for rampantd to publish a write.
    pub fn is_pending(&self, key: &str) -> bool {
        self.pending.contains_key(key)
    }

    /// Asks rampantd to write `value` as `key`, or to take it out of the
    /// file.
    fn set(&mut self, key: &str, value: Option<String>, out: &mut Out) {
        if self.refused.as_ref().is_some_and(|r| r.key == key) {
            self.refused = None;
        }
        let action = out.act(Action::SetConfig {
            key: key.to_owned(),
            value: value.clone(),
        });
        self.pending.insert(
            key.to_owned(),
            Pending {
                value,
                action,
                acked: false,
            },
        );
    }

    /// Forgets the writes the config now says.
    fn reconcile(&mut self, config: Option<&AppConfig>) {
        self.pending.retain(|key, p| {
            if !p.acked {
                return true;
            }
            let current = config.and_then(|c| setting(c, key));
            !current.is_some_and(|s| match &p.value {
                Some(v) => s.value == *v,
                None => s.source != Source::File,
            })
        });
    }

    /// Why `key` can't be changed now, if it can't.
    pub fn locked(&self, ctx: &Ctx, config: &AppConfig, key: &str) -> Option<&'static str> {
        match away(ctx, config) {
            Some(Away::Daemon) => return Some("rampantd isn't connected, so this is read-only."),
            Some(Away::File) => return Some("The config file doesn't read. Fix it first."),
            None => {}
        }
        match setting(config, key).and_then(|s| s.lock) {
            Some(Lock::Channel) => {
                Some("This channel's entry under channels sets it; edit it in the file.")
            }
            Some(Lock::Form) => {
                Some("The file writes it in a form Rampant doesn't edit; edit it in the file.")
            }
            None => None,
        }
    }

    /// Changes the row under the cursor by a step: the next or previous
    /// of its values, or a number up or down.
    fn step(
        &mut self,
        ctx: &Ctx,
        config: &AppConfig,
        row: &'static Row,
        forward: bool,
        out: &mut Out,
    ) {
        if let Some(why) = self.locked(ctx, config, row.key) {
            return out.message(Tone::Plain, why);
        }
        let value = self.value(config, row.key).unwrap_or_default();
        let next = match row.control {
            Control::Toggle { on, off } => Some(if value == on { off } else { on }.to_owned()),
            Control::Segments(options) | Control::Select(options) => {
                Some(cycle(options.iter().map(|(v, _)| *v), &value, forward))
            }
            Control::Sound => Some(cycle(
                edit::sounds().iter().map(|(v, _)| v.as_str()),
                &value,
                forward,
            )),
            Control::Step { step, min, max } => {
                let now: f32 = value.parse().unwrap_or(min);
                let by = if forward { step } else { -step };
                let next = ((now + by) / step).round() * step;
                Some(format_number(next.clamp(min, max), step))
            }
            Control::Theme | Control::ThemeId(_) | Control::Spinner | Control::SpinnerColor => {
                return self.enter(ctx, config, row, out);
            }
            Control::Fixed => None,
        };
        if let Some(next) = next.filter(|n| *n != value) {
            self.set(row.key, Some(next), out);
        }
    }

    /// Enter on a row: flips a switch, opens the menu or the field that
    /// changes it, or the theme picker.
    fn enter(&mut self, ctx: &Ctx, config: &AppConfig, row: &'static Row, out: &mut Out) {
        if let Some(why) = self.locked(ctx, config, row.key) {
            return out.message(Tone::Plain, why);
        }
        let value = self.value(config, row.key).unwrap_or_default();
        match row.control {
            Control::Toggle { .. } => self.step(ctx, config, row, true, out),
            Control::Segments(options) | Control::Select(options) => {
                let options = options
                    .iter()
                    .map(|(v, l)| ((*v).to_owned(), (*l).to_owned()))
                    .collect();
                self.edit = Some(edit::Edit::menu(row.key, options, &value));
            }
            Control::Sound => {
                self.edit = Some(edit::Edit::menu(row.key, edit::sounds(), &value));
            }
            Control::Theme => out.ui(Ui::Overlay(Box::new(crate::themes::Picker::new(
                crate::themes::Target::Theme,
                Some(config),
                light(ctx),
            )))),
            Control::ThemeId(target) => out.ui(Ui::Overlay(Box::new(crate::themes::Picker::new(
                target,
                Some(config),
                light(ctx),
            )))),
            Control::Step { .. } | Control::Fixed | Control::Spinner | Control::SpinnerColor => {
                let shown = setting(config, row.key)
                    .filter(|s| !s.unset)
                    .map_or(String::new(), |_| value);
                self.edit = Some(edit::Edit::text(row.key, Input::new(shown)));
            }
        }
    }

    /// Opens the config file, at the line that sets `key` if it does.
    fn open_at(&self, config: &AppConfig, key: Option<&str>, out: &mut Out) {
        let line = key.and_then(|k| setting(config, k)).and_then(|s| s.line);
        crate::diagnostics::open_file(std::path::Path::new(&config.path), line, out);
    }

    fn move_by(&mut self, by: isize, stops: usize) {
        if stops == 0 {
            self.at = 0;
            return;
        }
        let at = self.at.min(stops - 1) as isize + by;
        self.at = at.clamp(0, stops as isize - 1) as usize;
    }

    fn step_section(&mut self, forward: bool, out: &mut Out) {
        let all = sections();
        let at = all.iter().position(|s| *s == self.section).unwrap_or(0) as isize;
        let n = all.len() as isize;
        let next = all[(at + if forward { 1 } else { -1 }).rem_euclid(n) as usize];
        self.show(next, out);
    }
}

/// The setting `key` as rampantd publishes it.
pub fn setting<'a>(config: &'a AppConfig, key: &str) -> Option<&'a Setting> {
    config.settings.iter().find(|s| s.key == key)
}

/// Why nothing can be written now, if nothing can.
pub fn away(ctx: &Ctx, config: &AppConfig) -> Option<Away> {
    if !ctx.sync.state().connected() {
        return Some(Away::Daemon);
    }
    (config.diagnostics.iter())
        .any(|d| d.severity == Severity::Error && d.line.is_none() && d.file.is_none())
        .then_some(Away::File)
}

/// Whether the terminal's background is light, for `system`.
fn light(ctx: &Ctx) -> bool {
    ctx.env.light
}

/// The value after or before `value` among `values`, wrapping; the first
/// for one that isn't among them.
fn cycle<'a>(values: impl Iterator<Item = &'a str>, value: &str, forward: bool) -> String {
    let values: Vec<&str> = values.collect();
    let Some(at) = values.iter().position(|v| *v == value) else {
        return values.first().map_or_else(String::new, |v| (*v).to_owned());
    };
    let n = values.len() as isize;
    values[(at as isize + if forward { 1 } else { -1 }).rem_euclid(n) as usize].to_owned()
}

/// `n` as the config file spells a number changed in steps of `step`.
fn format_number(n: f32, step: f32) -> String {
    if step.fract() == 0. {
        format!("{}", n.round() as i64)
    } else {
        let s = format!("{n:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn config<'a>(ctx: &Ctx<'a>) -> Option<&'a AppConfig> {
    ctx.sync.workspace().and_then(|w| w.config.as_ref())
}

impl View for Settings {
    fn shown(&self) -> Option<crate::shell::last_place::Shown> {
        Some(crate::shell::last_place::Shown::Settings)
    }

    fn title(&self, _: &Ctx) -> String {
        format!("Settings · {}", self.section.title())
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Topic::Workspace {}]
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        if self.section == Section::Projects {
            self.list_roots(out);
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        draw::render(self, ctx, area, buf);
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        draw::cursor(self, ctx, area)
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if let Some(mut open) = self.edit.take() {
            match open.key(p) {
                edit::Done::Open => self.edit = Some(open),
                edit::Done::Cancel => {}
                edit::Done::Set(key, value) => {
                    let config = config(ctx);
                    let same = config.and_then(|c| self.value(c, key)) == value;
                    let unset = config
                        .and_then(|c| setting(c, key))
                        .is_some_and(|s| s.unset);
                    if !same || (value.is_none() && !unset) {
                        self.set(key, value, out);
                    }
                }
            }
            return true;
        }
        let Some(config) = config(ctx) else {
            // Nothing to show yet but the sections.
            if is(p, "tab") || is(p, "]") {
                self.step_section(true, out);
                return true;
            }
            if is(p, "shift-tab") || is(p, "[") {
                self.step_section(false, out);
                return true;
            }
            return false;
        };
        let servers = ctx.env.hosts.servers();
        let stops = self.stops(servers, Some(config));
        let stop = self.stop(servers, Some(config));
        let row = match &stop {
            Some(Stop::Row(key)) => rows(self.section).find(|r| r.key == *key),
            _ => None,
        };
        if is(p, "up") || is(p, "k") {
            self.move_by(-1, stops.len());
        } else if is(p, "down") || is(p, "j") {
            self.move_by(1, stops.len());
        } else if is(p, "pageup") {
            self.move_by(-10, stops.len());
        } else if is(p, "pagedown") {
            self.move_by(10, stops.len());
        } else if is(p, "home") || is(p, "g") {
            self.at = 0;
        } else if is(p, "end") || is(p, "shift-g") {
            self.at = stops.len().saturating_sub(1);
        } else if is(p, "tab") || is(p, "]") {
            self.step_section(true, out);
        } else if is(p, "shift-tab") || is(p, "[") {
            self.step_section(false, out);
        } else if let (Some(row), true) = (row, is(p, "right") || is(p, "l")) {
            self.step(ctx, config, row, true, out);
        } else if let (Some(row), true) = (row, is(p, "left") || is(p, "h")) {
            self.step(ctx, config, row, false, out);
        } else if is(p, "enter") || is(p, "space") {
            match stop {
                Some(Stop::Row(_)) => self.enter(ctx, config, row.expect("a row"), out),
                Some(Stop::Listed(key)) => self.open_at(config, Some(&key), out),
                Some(Stop::Root(path)) => self.root(ctx, config, path, out),
                Some(Stop::AddRoot) => out.ui(Ui::Command(Cmd::AddProjectRoot)),
                Some(Stop::Server(id)) => {
                    out.ui(Ui::Remote(crate::remote::Request::Menu(id)));
                }
                Some(Stop::AddServer) => out.ui(Ui::Command(Cmd::AddServer)),
                None => {}
            }
        } else if is(p, "r") || is(p, "backspace") || is(p, "delete") {
            if let Some(Stop::Row(key)) = &stop {
                if let Some(why) = self.locked(ctx, config, key) {
                    out.message(Tone::Plain, why);
                } else if setting(config, key).is_some_and(|s| s.source == Source::File) {
                    self.set(key, None, out);
                } else {
                    out.message(Tone::Plain, "It has its default value already");
                }
            }
        } else if is(p, "e") {
            let key = match &stop {
                Some(Stop::Row(key)) => Some((*key).to_owned()),
                Some(Stop::Listed(key)) => Some(key.clone()),
                _ => None,
            };
            self.open_at(config, key.as_deref(), out);
        } else if is(p, "o") {
            self.open_at(config, None, out);
        } else if is(p, "d") {
            out.ui(Ui::Command(Cmd::ShowDiagnostics));
        } else if is(p, "escape") && self.roots.confirming.take().is_some() {
        } else {
            return false;
        }
        if !matches!(self.stop(servers, Some(config)), Some(Stop::Root(_))) {
            self.roots.confirming = None;
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        match &mut self.edit {
            Some(open) => {
                open.paste(text);
                true
            }
            None => false,
        }
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            Cmd::ShowSettings => {
                out.ui(Ui::FocusMain);
                true
            }
            Cmd::AddProjectRoot if ctx.focused => {
                self.show(Section::Projects, out);
                false
            }
            _ => false,
        }
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], out: &mut Out) {
        if !topics.contains(&Topic::Workspace {}) {
            return;
        }
        let config = config(ctx);
        // A refusal goes once its key's value in force changes.
        if let Some(refused) = &self.refused {
            let now = config
                .and_then(|c| setting(c, &refused.key))
                .map(|s| s.value.clone());
            if now != refused.was {
                self.refused = None;
            }
        }
        self.reconcile(config);
        // The roots, as the file may have changed them.
        if self.section == Section::Projects && self.roots.asked.is_some() {
            self.list_roots(out);
        }
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(key) = (self.pending.iter())
            .find(|(_, p)| p.action == id)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        match result {
            ActResult::Rejected { reason } => {
                self.pending.remove(&key);
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, format!("Can't write {key}: {why}"));
                let was = config(ctx)
                    .and_then(|c| setting(c, &key))
                    .map(|s| s.value.clone());
                self.refused = Some(Refused { key, why, was });
            }
            ActResult::Done { .. } => {
                if let Some(p) = self.pending.get_mut(&key) {
                    p.acked = true;
                }
                // rampantd may have published the file before it answered.
                self.reconcile(config(ctx));
            }
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if matches!(req, FetchReq::Repos {}) {
            self.roots.asked = Some(id);
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        if self.roots.asked != Some(id) {
            return;
        }
        match body {
            Ok(FetchBody::Repos { roots, .. }) => {
                self.roots.listed = Some(roots.clone());
                self.roots.failed = None;
            }
            Ok(_) => self.roots.failed = Some("rampantd answered something else".into()),
            Err(e) => self.roots.failed = Some(format!("{e:?}")),
        }
    }
}

impl Settings {
    /// Enter on a project root: asks first, then stops listing it.
    fn root(&mut self, ctx: &Ctx, config: &AppConfig, path: String, out: &mut Out) {
        if let Some(why) = self.locked(ctx, config, "project_roots") {
            return out.message(Tone::Plain, why);
        }
        let of_profile =
            (self.roots.listed.iter().flatten()).any(|r| r.path == path && r.of_profile.is_some());
        if of_profile {
            return out.message(Tone::Plain, "A profile's roots are edited in the file");
        }
        if self.roots.confirming.as_deref() != Some(path.as_str()) {
            self.roots.confirming = Some(path);
            return;
        }
        self.roots.confirming = None;
        out.act(Action::RemoveProjectRoot { path });
        self.list_roots(out);
    }
}

#[cfg(test)]
pub(crate) mod tests;
