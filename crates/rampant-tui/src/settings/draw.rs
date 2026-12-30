//! Drawing the settings page: the sections at the left, the section's
//! rows at the right, the keys that change them at the bottom.

use rampant_model::config::{Setting, Source, ThemeId};
use rampant_protocol::{AppConfig, RootStatus};
use rampant_view::settings::{Control, Row};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};

use super::edit::Edit;
use super::{Section, Settings, away, config, sections, setting};
use crate::theme::Theme;
use crate::views::Ctx;

/// The sections' column, at most.
const NAV: u16 = 24;
/// The labels' column.
const LABEL: usize = 34;

/// The page's lines in `width` columns: each line, the line each stop
/// starts on, and where a field being typed in is (its line and column).
struct Page {
    lines: Vec<Line<'static>>,
    stops: Vec<usize>,
    field: Option<(usize, u16)>,
}

fn areas(area: Rect) -> (Rect, Rect, Rect, Rect) {
    let [body, hints] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let nav = NAV.min(body.width / 3);
    let [nav, rule, rest] = Layout::horizontal([
        Constraint::Length(nav),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(body);
    (nav, rule, rest, hints)
}

pub fn render(page: &Settings, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let theme = ctx.theme;
    let (nav, rule, rest, hints) = areas(area);
    let nav_lines: Vec<Line> = sections()
        .into_iter()
        .map(|s| {
            let style = if s == page.section {
                theme.strong().patch(theme.selected(ctx.focused))
            } else {
                theme.text()
            };
            let mark = if s == page.section { "›" } else { " " };
            Line::from(Span::styled(format!("{mark} {}", s.title()), style))
        })
        .collect();
    Paragraph::new(nav_lines).render(nav, buf);
    Block::new()
        .borders(Borders::LEFT)
        .border_style(theme.border())
        .render(rule, buf);
    let content = Rect {
        x: rest.x + 1,
        width: rest.width.saturating_sub(2),
        ..rest
    };
    let built = build(page, ctx, content.width);
    let top = scroll(page, &built, content.height);
    let shown: Vec<Line> = built
        .lines
        .into_iter()
        .skip(top)
        .take(usize::from(content.height))
        .collect();
    Paragraph::new(shown).render(content, buf);
    let keys: &[(&str, &str)] = match &page.edit {
        Some(Edit::Menu { .. }) => &[("↑↓", "choose"), ("Enter", "keep"), ("Esc", "cancel")],
        Some(Edit::Text { .. }) => &[("Enter", "keep; empty for the default"), ("Esc", "cancel")],
        None => &[
            ("↑↓", "move"),
            ("←→", "change"),
            ("Enter", "edit"),
            ("r", "default"),
            ("e", "in the file"),
            ("Tab", "section"),
            ("d", "diagnostics"),
        ],
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, what) in keys {
        spans.push(Span::styled(format!(" {key} "), theme.key()));
        spans.push(Span::styled(format!(" {what}  "), theme.muted()));
    }
    Paragraph::new(Line::from(spans)).render(hints, buf);
}

pub fn cursor(page: &Settings, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
    let (_, _, rest, _) = areas(area);
    let content = Rect {
        x: rest.x + 1,
        width: rest.width.saturating_sub(2),
        ..rest
    };
    let built = build(page, ctx, content.width);
    let (line, column) = built.field?;
    let top = scroll(page, &built, content.height);
    let row = line.checked_sub(top)?;
    (row < usize::from(content.height)).then(|| {
        (
            content.x + column.min(content.width.saturating_sub(1)),
            content.y + row as u16,
        )
    })
}

/// The first line shown: the last one, unless the cursor's stop (and
/// what opens under it) would leave the view.
fn scroll(page: &Settings, built: &Page, height: u16) -> usize {
    let height = usize::from(height).max(1);
    let mut top = page.scroll.get();
    let at = page.at.min(built.stops.len().saturating_sub(1));
    let start = built.stops.get(at).copied().unwrap_or(0);
    let end = built
        .stops
        .get(at + 1)
        .copied()
        .unwrap_or(built.lines.len());
    // The stop's heading, if it has one just above, comes with it.
    let start = if at == 0 { 0 } else { start };
    if start < top {
        top = start;
    }
    if end > top + height {
        top = end.saturating_sub(height).min(start);
    }
    top = top.min(built.lines.len().saturating_sub(height));
    page.scroll.set(top);
    top
}

/// The registered servers, each with how it is, and adding one; returns
/// the index of the next stop. Enter on one opens its menu.
fn servers(ctx: &Ctx, at: usize, mut index: usize, width: usize, out: &mut Page) -> usize {
    let theme = ctx.theme;
    out.lines.push(Line::default());
    out.lines
        .push(Line::from(Span::styled("Servers", theme.strong())));
    let servers = ctx.env.hosts.servers();
    if servers.is_empty() {
        out.lines
            .push(Line::from(Span::styled("  No servers yet.", theme.faint())));
    }
    for info in servers {
        out.stops.push(out.lines.len());
        let selected = index == at;
        let h = info.health();
        let mut spans = vec![
            Span::styled(mark(selected), theme.accent()),
            Span::styled(info.name().to_owned(), theme.text()),
            Span::raw("  "),
            Span::styled(h.label, h.tone.style(theme)),
            Span::styled(format!("  {}", info.record.destination), theme.faint()),
        ];
        let pending = info.record.pending_launches.len();
        if pending > 0 {
            spans.push(Span::styled(
                format!(
                    "  · {} waiting",
                    rampant_view::fmt::plural(pending, "launch", "launches")
                ),
                crate::status::Tone::Busy.style(theme),
            ));
        }
        if info.outdated {
            spans.push(Span::styled(
                "  · an update is ready for it",
                crate::status::Tone::Busy.style(theme),
            ));
        }
        out.lines
            .push(styled_line(theme, spans, selected, ctx.focused));
        if let (true, Some(detail)) = (selected, h.detail) {
            for line in wrap(&detail, width.saturating_sub(4)) {
                out.lines.push(Line::from(Span::styled(
                    format!("    {line}"),
                    theme.faint(),
                )));
            }
        }
        index += 1;
    }
    out.stops.push(out.lines.len());
    let selected = index == at;
    out.lines.push(styled_line(
        theme,
        vec![
            Span::styled(mark(selected), theme.accent()),
            Span::styled("+ Add a server…", theme.accent()),
        ],
        selected,
        ctx.focused,
    ));
    index + 1
}

/// `text` broken into lines of at most `width` columns, at spaces.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let len = line.chars().count();
        if len > 0 && len + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn build(page: &Settings, ctx: &Ctx, width: u16) -> Page {
    let theme = ctx.theme;
    let width = usize::from(width);
    let mut out = Page {
        lines: Vec::new(),
        stops: Vec::new(),
        field: None,
    };
    let section = page.section;
    let about = section.about();
    let plain = |out: &mut Page, text: &str, style: Style, indent: &str| {
        for line in wrap(text, width.saturating_sub(indent.len())) {
            out.lines
                .push(Line::from(Span::styled(format!("{indent}{line}"), style)));
        }
    };
    let about = if section == Section::StatusBar {
        "How the status bar draws plan usage. What stands at either end of it is arranged in the file (status_bar.left and status_bar.right)."
    } else {
        about
    };
    if !about.is_empty() {
        plain(&mut out, about, theme.muted(), "");
    }
    let Some(config) = config(ctx) else {
        out.lines.push(Line::default());
        out.lines.push(Line::from(Span::styled(
            "Waiting for rampantd to send the settings…",
            theme.muted(),
        )));
        return out;
    };
    match away(ctx, config) {
        Some(super::Away::Daemon) => plain(
            &mut out,
            "rampantd isn't connected, so settings are read-only.",
            crate::status::Tone::Bad.style(theme),
            "",
        ),
        Some(super::Away::File) => plain(
            &mut out,
            "The config file doesn't read, so nothing in it applies and the settings read before stay in force, read-only here until it reads. d shows why.",
            crate::status::Tone::Bad.style(theme),
            "",
        ),
        None if !config.diagnostics.is_empty() => {
            let n = config.diagnostics.len();
            let noun = if n == 1 { "problem" } else { "problems" };
            plain(
                &mut out,
                &format!("The config file has {n} {noun}: d shows them."),
                crate::status::Tone::Busy.style(theme),
                "",
            );
        }
        None => {}
    }
    let stops = page.stops(ctx.env.hosts.servers(), Some(config));
    let at = page.at.min(stops.len().saturating_sub(1));
    let mut index = 0;
    for group in section.groups() {
        let shown: Vec<&'static Row> = (group.rows.iter())
            .filter(|r| !super::gui_only(r.key))
            .collect();
        if shown.is_empty() {
            continue;
        }
        out.lines.push(Line::default());
        if let Some(title) = group.title {
            out.lines
                .push(Line::from(Span::styled(title.to_owned(), theme.strong())));
        }
        for row in shown {
            out.stops.push(out.lines.len());
            let selected = index == at;
            row_lines(page, ctx, config, row, selected, width, &mut out);
            index += 1;
        }
    }
    if section == Section::Projects {
        out.lines.push(Line::default());
        out.lines
            .push(Line::from(Span::styled("Project roots", theme.strong())));
        if let Some(why) = &page.roots.failed {
            plain(
                &mut out,
                &format!("Can't list them: {why}"),
                theme.faint(),
                "  ",
            );
        } else if page.roots.listed.is_none() {
            out.lines
                .push(Line::from(Span::styled("  Scanning…", theme.faint())));
        } else if page.roots.listed.as_ref().is_some_and(Vec::is_empty) {
            out.lines.push(Line::from(Span::styled(
                "  No project roots. Projects you open still stay listed.",
                theme.faint(),
            )));
        }
        for root in page.roots.listed.iter().flatten() {
            out.stops.push(out.lines.len());
            let selected = index == at;
            let (tone, status) = match &root.status {
                RootStatus::Scanned { count } => (
                    theme.faint(),
                    format!("{count} repositor{}", if *count == 1 { "y" } else { "ies" }),
                ),
                RootStatus::Missing {} => {
                    (crate::status::Tone::Bad.style(theme), "not found".into())
                }
                RootStatus::Unreadable { message } => (
                    crate::status::Tone::Bad.style(theme),
                    format!("can't be read: {message}"),
                ),
            };
            let mut spans = vec![
                Span::styled(mark(selected), theme.accent()),
                Span::styled(rampant_view::paths::tilde(&root.path), theme.text()),
                Span::raw("  "),
                Span::styled(status, tone),
            ];
            if let Some(profile) = &root.of_profile {
                spans.push(Span::styled(
                    format!("  · {} profile", rampant_view::fmt::capitalised(profile)),
                    theme.faint(),
                ));
            }
            out.lines
                .push(styled_line(theme, spans, selected, ctx.focused));
            if selected && page.roots.confirming.as_deref() == Some(root.path.as_str()) {
                plain(
                    &mut out,
                    "Stop listing repositories in it? Projects you've opened from it stay, and no files are touched. Enter again removes it, Esc keeps it.",
                    crate::status::Tone::Busy.style(theme),
                    "    ",
                );
            }
            index += 1;
        }
        out.stops.push(out.lines.len());
        let selected = index == at;
        out.lines.push(styled_line(
            theme,
            vec![
                Span::styled(mark(selected), theme.accent()),
                Span::styled("+ Add project root…", theme.accent()),
            ],
            selected,
            ctx.focused,
        ));
        index += 1;
    }
    if section == Section::Servers {
        index = servers(ctx, at, index, width, &mut out);
    }
    let listed: Vec<&Setting> = (config.settings.iter())
        .filter(|s| section.lists(s) && !super::gui_only(&s.key))
        .collect();
    if !listed.is_empty() {
        out.lines.push(Line::default());
        let heading = match section {
            Section::All => "Every setting in force",
            Section::Agents => "Presets",
            _ => "In force",
        };
        out.lines.push(Line::from(vec![
            Span::styled(heading, theme.strong()),
            Span::styled("  edited in the file: Enter opens it", theme.faint()),
        ]));
        for s in listed {
            out.stops.push(out.lines.len());
            let selected = index == at;
            let (value, style) = shown_value(page, theme, s, None);
            let mut spans = vec![
                Span::styled(mark(selected), theme.accent()),
                Span::styled(s.key.clone(), theme.text()),
                Span::styled(": ", theme.faint()),
                Span::styled(value, style),
            ];
            if let Some(line) = s.line {
                spans.push(Span::styled(format!("  · line {line}"), theme.faint()));
            }
            out.lines
                .push(styled_line(theme, spans, selected, ctx.focused));
            index += 1;
        }
    }
    if out.stops.is_empty() {
        out.lines.push(Line::default());
        out.lines.push(Line::from(Span::styled(
            "Nothing here is set. o opens the config file.",
            theme.faint(),
        )));
    }
    out
}

fn mark(selected: bool) -> &'static str {
    if selected { "› " } else { "  " }
}

fn styled_line(
    theme: &Theme,
    spans: Vec<Span<'static>>,
    selected: bool,
    focused: bool,
) -> Line<'static> {
    let line = Line::from(spans);
    if selected {
        line.style(theme.selected(focused))
    } else {
        line
    }
}

/// A row: its label and value, and under the cursor what it does, where
/// its value comes from, and the menu or field that changes it.
fn row_lines(
    page: &Settings,
    ctx: &Ctx,
    config: &AppConfig,
    row: &'static Row,
    selected: bool,
    width: usize,
    out: &mut Page,
) {
    let theme = ctx.theme;
    let s = setting(config, row.key);
    let locked = page.locked(ctx, config, row.key);
    let (value, style) = match s {
        Some(s) => shown_value(page, theme, s, Some(row)),
        None => ("—".to_owned(), theme.faint()),
    };
    // A label longer than the column pushes its value along.
    let label = row.label.to_owned();
    let pad = LABEL.saturating_sub(label.chars().count()).max(2);
    let mut spans = vec![
        Span::styled(mark(selected), theme.accent()),
        Span::styled(label, theme.text()),
        Span::raw(" ".repeat(pad)),
        Span::styled(value, style),
    ];
    if page.is_pending(row.key) {
        spans.push(Span::styled("  saving…", theme.faint()));
    } else if locked.is_some() {
        spans.push(Span::styled("  read-only", theme.faint()));
    }
    out.lines
        .push(styled_line(theme, spans, selected, ctx.focused));
    if !selected {
        return;
    }
    let indent = "    ";
    let wrapped = |text: &str, style: Style, out: &mut Page| {
        for line in wrap(text, width.saturating_sub(indent.len())) {
            out.lines
                .push(Line::from(Span::styled(format!("{indent}{line}"), style)));
        }
    };
    match &page.edit {
        Some(Edit::Menu { key, options, at }) if *key == row.key => {
            for (i, (_, label)) in options.iter().enumerate() {
                let chosen = i == *at;
                let line = Line::from(vec![
                    Span::raw(indent),
                    Span::styled(if chosen { "● " } else { "○ " }, theme.accent()),
                    Span::styled(label.clone(), theme.text()),
                ]);
                out.lines.push(if chosen {
                    line.style(theme.selected(true))
                } else {
                    line
                });
            }
        }
        Some(Edit::Text { key, input }) if *key == row.key => {
            let prompt = format!("{indent}✎ ");
            let area = Rect::new(0, 0, width as u16, 1);
            let (column, _) = input.cursor_at(&prompt, area);
            out.field = Some((out.lines.len(), column));
            let mut line = vec![Span::styled(prompt, theme.accent())];
            line.push(Span::styled(input.text().to_owned(), theme.strong()));
            out.lines.push(Line::from(line));
        }
        _ => {}
    }
    wrapped(row.about, theme.muted(), out);
    let mut facts = vec![row.key.to_owned()];
    match s {
        Some(s) if s.source == Source::File => facts.push(match s.line {
            Some(line) => format!("set in the file at line {line}"),
            None => "set in the file".to_owned(),
        }),
        Some(s) if s.source == Source::Channel => facts.push("set by this channel's entry".into()),
        Some(s) if s.source == Source::Ghostty => facts.push("from Ghostty's config".into()),
        Some(_) => facts.push("default".into()),
        None => {}
    }
    wrapped(&facts.join(" · "), theme.faint(), out);
    if let Some(why) = locked {
        wrapped(why, theme.faint(), out);
    }
    if let Some(refused) = page.refused().filter(|r| r.key == row.key) {
        wrapped(
            &format!("Rampant couldn't write it: {}", refused.why),
            crate::status::Tone::Bad.style(theme),
            out,
        );
    }
}

/// How a setting's value shows: its label where the row names one, its
/// default in words while unset.
fn shown_value(
    page: &Settings,
    theme: &Theme,
    s: &Setting,
    row: Option<&'static Row>,
) -> (String, Style) {
    let pending = page.pending.get(&s.key);
    let value = match pending {
        Some(p) => p.value.clone().unwrap_or_else(|| "default".to_owned()),
        None => s.value.clone(),
    };
    let style = if pending.is_some() {
        theme.accent()
    } else if s.unset || s.source == Source::Default {
        theme.muted()
    } else {
        theme.strong()
    };
    let label = match row.map(|r| r.control) {
        Some(Control::Toggle { on, .. }) if value == on => "On".to_owned(),
        Some(Control::Toggle { off, .. }) if value == off => "Off".to_owned(),
        Some(Control::Segments(options) | Control::Select(options)) => (options.iter())
            .find(|(v, _)| *v == value)
            .map_or(value, |(_, l)| (*l).to_owned()),
        Some(Control::Sound) => (super::edit::sounds().into_iter())
            .find(|(v, _)| *v == value)
            .map_or(value, |(_, l)| l),
        Some(Control::Theme | Control::ThemeId(_)) => match value.as_str() {
            "system" => "System".to_owned(),
            v => ThemeId::parse(v).map_or_else(|| v.to_owned(), |id| id.label().to_owned()),
        },
        _ => value,
    };
    (label, style)
}
