//! The update sheet: the offer
//! with its notes and Restart to update, the check looking for one or why
//! it failed, why a build doesn't update itself; and What's new.

use rampant_keymap::Cmd;
use rampant_update::changelog::{self, ReleaseNotes};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use semver::Version;

use super::{Check, Mode, Phase, Updates};
use crate::keys::is;
use crate::status::Tone;
use crate::style::Styles;
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct Sheet {
    mode: Mode,
    scroll: usize,
}

impl Sheet {
    pub fn new(mode: Mode) -> Self {
        Self { mode, scroll: 0 }
    }

    pub fn mode(&self) -> &Mode {
        &self.mode
    }
}

/// A release date `YYYY-MM-DD` as "25 January 2027".
pub fn long_date(date: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut parts = date.splitn(3, '-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return date.to_owned();
    };
    match (m.parse::<usize>(), d.parse::<u32>()) {
        (Ok(m @ 1..=12), Ok(d)) => format!("{d} {} {y}", MONTHS[m - 1]),
        _ => date.to_owned(),
    }
}

/// The notes of `releases`, as lines.
fn notes(styles: &Styles, releases: &[ReleaseNotes], width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for release in releases {
        lines.push(Line::default());
        let date = release.date.as_deref().map(long_date).unwrap_or_default();
        lines.push(Line::from(vec![
            Span::styled(format!(" {}", release.version), styles.strong()),
            Span::styled(format!("  {date}"), styles.faint()),
        ]));
        for group in &release.groups {
            lines.push(Line::from(Span::styled(
                format!("  {}", group.kind.label()),
                styles.accent(),
            )));
            for entry in &group.entries {
                for (i, l) in crate::settings::wrap(entry, width.saturating_sub(6))
                    .into_iter()
                    .enumerate()
                {
                    let lead = if i == 0 { "   • " } else { "     " };
                    lines.push(Line::from(Span::styled(
                        format!("{lead}{l}"),
                        styles.text(),
                    )));
                }
            }
        }
    }
    lines
}

/// What the sheet says of the update: its lines and the keys it takes.
fn update_lines(
    u: &Updates,
    styles: &Styles,
    width: usize,
) -> (Vec<Line<'static>>, Vec<(&'static str, &'static str)>) {
    let mut lines = Vec::new();
    let mut keys = Vec::new();
    let say = |lines: &mut Vec<Line<'static>>, text: String, style| {
        for l in crate::settings::wrap(&text, width.saturating_sub(2)) {
            lines.push(Line::from(Span::styled(format!(" {l}"), style)));
        }
    };
    let current = u.current();
    if let Some(id) = u.newer_installed() {
        let short: String = id.chars().take(12).collect();
        say(
            &mut lines,
            format!("Rampant {short} is installed and rampantd runs it."),
            styles.strong(),
        );
        say(
            &mut lines,
            "Restart the TUI to run it too.".into(),
            styles.muted(),
        );
        keys.push(("Enter", "restart"));
        keys.push(("Esc", "later"));
        return (lines, keys);
    }
    let check = u.check_state();
    let offer = u.offer();
    match (&check, &offer) {
        (Check::Running { .. }, None) => {
            say(&mut lines, "Checking for updates…".into(), styles.muted());
        }
        (Check::Failed { message, network }, None) => {
            let head = if *network {
                "Couldn't reach the releases."
            } else {
                "The check for updates failed."
            };
            say(&mut lines, head.into(), Tone::Bad.style(styles));
            say(&mut lines, message.clone(), styles.muted());
            keys.push(("r", "try again"));
        }
        (_, None) if u.source_build() => {
            say(
                &mut lines,
                format!("This is Rampant {current}, built from source."),
                styles.strong(),
            );
            if let Some(why) = u.not_updatable() {
                say(&mut lines, why, styles.muted());
            }
        }
        (_, None) => {
            say(
                &mut lines,
                format!("Rampant {current} is the latest version."),
                styles.strong(),
            );
        }
        (_, Some(offer)) => {
            let version = offer.version().to_string();
            let date = long_date(&offer.manifest.date);
            lines.push(Line::from(vec![
                Span::styled(format!(" Rampant {version}"), styles.strong()),
                Span::styled(format!("  {date} · you have {current}"), styles.faint()),
            ]));
            let (text, tone) = match u.phase() {
                Phase::Idle => (String::new(), Tone::Plain),
                Phase::Downloading(p) => (
                    format!("Downloading… {}%", (super::share(p) * 100.).floor()),
                    Tone::Plain,
                ),
                Phase::Ready => (
                    "Downloaded and verified. Restart to update installs it.".into(),
                    Tone::Good,
                ),
                Phase::Available => (
                    u.not_updatable().unwrap_or_else(|| "Available.".into()),
                    Tone::Plain,
                ),
                Phase::DownloadFailed(e) => (format!("The download failed: {e}"), Tone::Busy),
                Phase::VerifyFailed(e) => (format!("The download didn't verify: {e}"), Tone::Bad),
                Phase::Restarting => ("Installing and handing rampantd over…".into(), Tone::Busy),
                Phase::RestartFailed {
                    swapped: true,
                    message,
                } => (
                    format!(
                        "The new build is installed, but starting it failed ({message}). Quit and start Rampant again."
                    ),
                    Tone::Busy,
                ),
                Phase::RestartFailed {
                    swapped: false,
                    message,
                } => (
                    format!("Installing the update failed: {message}"),
                    Tone::Bad,
                ),
            };
            if !text.is_empty() {
                say(&mut lines, text, tone.style(styles));
            }
            if let Some(page) = u.release_page() {
                say(&mut lines, page, styles.faint());
            }
            lines.extend(notes(styles, &offer.notes(), width));
            if u.can_restart() {
                keys.push(("Enter", "restart to update"));
            }
            if matches!(
                u.phase(),
                Phase::DownloadFailed(_)
                    | Phase::VerifyFailed(_)
                    | Phase::RestartFailed { swapped: false, .. }
            ) {
                keys.push(("r", "try again"));
            }
            keys.push(("l", "later"));
        }
    }
    keys.push(("Esc", "close"));
    (lines, keys)
}

impl View for Sheet {
    fn title(&self, _: &Ctx) -> String {
        match &self.mode {
            Mode::Update => "Updates".to_owned(),
            Mode::WhatsNew { .. } => "What's new".to_owned(),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let u = &ctx.env.updates;
        let width = usize::from(area.width);
        let (lines, keys) = match &self.mode {
            Mode::Update => update_lines(u, styles, width),
            Mode::WhatsNew { from } => {
                let current = u.current();
                let after = from.clone().unwrap_or_else(|| Version::new(0, 0, 0));
                let releases = changelog::releases_between(changelog::EMBEDDED, &after, &current);
                let sub = match from {
                    Some(from) => format!("Updated from {from}"),
                    None => "Every release so far".to_owned(),
                };
                let mut lines = vec![
                    Line::from(Span::styled(
                        format!(" What's new in Rampant {current}"),
                        styles.strong(),
                    )),
                    Line::from(Span::styled(
                        format!(" {sub} · {}", u.changelog_page()),
                        styles.faint(),
                    )),
                ];
                lines.extend(notes(styles, &releases, width));
                (lines, vec![("↑↓", "scroll"), ("Esc", "done")])
            }
        };
        let [body, hints] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        let top = self.scroll.min(lines.len().saturating_sub(1));
        Paragraph::new(lines.into_iter().skip(top).collect::<Vec<_>>()).render(body, buf);
        let mut spans = vec![Span::raw(" ")];
        for (key, what) in keys {
            spans.push(Span::styled(format!(" {key} "), styles.key()));
            spans.push(Span::styled(format!(" {what}  "), styles.muted()));
        }
        Paragraph::new(Line::from(spans)).render(hints, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let u = &ctx.env.updates;
        if is(p, "up") || is(p, "k") {
            self.scroll = self.scroll.saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.scroll += 1;
        } else if is(p, "pageup") {
            self.scroll = self.scroll.saturating_sub(10);
        } else if is(p, "pagedown") {
            self.scroll += 10;
        } else if is(p, "escape") || is(p, "q") {
            out.ui(Ui::Close);
        } else if self.mode == Mode::Update && is(p, "enter") {
            super::restart(u, out);
        } else if self.mode == Mode::Update && is(p, "l") {
            u.later();
            out.ui(Ui::Close);
        } else if self.mode == Mode::Update && is(p, "r") {
            u.retry();
        }
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        match cmd {
            Cmd::CheckForUpdates if self.mode == Mode::Update => {
                ctx.env.updates.retry();
                true
            }
            Cmd::WhatsNew if matches!(self.mode, Mode::WhatsNew { .. }) => {
                out.ui(Ui::Close);
                true
            }
            _ => false,
        }
    }
}
