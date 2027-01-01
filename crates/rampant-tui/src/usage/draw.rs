//! The usage page drawn: the tabs, the range and split, the weekly limit,
//! the totals, the chart of tokens by day, week or month in a colour per
//! series, what each series used, and the chats.

use chrono::{DateTime, Datelike as _, Local};
use rampant_view::usage::figures::{Chat, Figures, Of, Opens, Series, Split, Sum, counted};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line as TLine, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::{Bar, Drawn, Line, Range, UsageView, cost_amount, ktok};
use crate::style::Styles;
use crate::views::Ctx;

/// The chart's rows of bars.
const CHART: usize = 8;

type Now = DateTime<Local>;

fn at(ms: i64) -> Option<Now> {
    DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&Local))
}

/// The cost in a column of them.
pub fn dollars(sum: &Sum) -> String {
    match sum.cost {
        None => "–".to_owned(),
        Some(..=0.) if sum.partial() => "–".to_owned(),
        Some(..0.005) if sum.partial() => "≥ <$0.01".to_owned(),
        Some(cost) if sum.partial() => format!("≥ {}", cost_amount(cost)),
        Some(..=0.) => "$0".to_owned(),
        Some(..0.005) => "<$0.01".to_owned(),
        Some(cost) => cost_amount(cost),
    }
}

/// A part of the limit, as an estimate.
fn points(p: f64) -> String {
    match p {
        ..=0. => "–".to_owned(),
        ..0.1 => "<0.1%".to_owned(),
        ..9.95 => format!("~{p:.1}%"),
        _ => format!("~{p:.0}%"),
    }
}

/// The time a report is of, after its range's name.
fn period(drawn: &Drawn) -> Option<String> {
    let from = at(drawn.report.from_ms)?;
    let to = at(drawn.report.to_ms - 1)?;
    let days = match (from.year(), from.month()) == (to.year(), to.month()) {
        true if from.day() == to.day() => to.format("%-d %b").to_string(),
        true => format!("{}–{}", from.format("%-d"), to.format("%-d %b")),
        false => format!("{} – {}", from.format("%-d %b"), to.format("%-d %b")),
    };
    Some(match drawn.asked.range {
        Range::Week => format!("since {}", from.format("%a %-d %b, %-H:%M")),
        Range::LastWeek => format!("{days}, reset to reset"),
        Range::SevenDays | Range::ThirtyDays | Range::NinetyDays => days,
        Range::All => format!("since {}", from.format("%-d %b %Y")),
    })
}

/// The colour of the `n`th series.
fn color(styles: &Styles, of: &Of, n: usize) -> ratatui::style::Color {
    let s = styles.colors;
    if *of == Of::Rest {
        return s.faint;
    }
    [s.accent, s.run, s.wait, s.merged, s.ask, s.done][n % 6]
}

fn split_label(split: Split) -> &'static str {
    match split {
        Split::Agent => "agent",
        Split::Project => "project",
        Split::Model => "model",
    }
}

/// What a figure takes from the styles.
struct Page<'a> {
    styles: &'a Styles,
    width: usize,
    lines: Vec<TLine<'static>>,
    /// The line of the selected chat.
    selected: Option<usize>,
}

impl Page<'_> {
    fn push(&mut self, spans: Vec<Span<'static>>) {
        self.lines.push(TLine::from(spans));
    }

    fn text(&mut self, text: impl Into<String>, style: Style) {
        self.push(vec![Span::styled(text.into(), style)]);
    }

    fn blank(&mut self) {
        self.lines.push(TLine::default());
    }
}

pub fn render(view: &UsageView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let mut page = Page {
        styles,
        width: usize::from(area.width),
        lines: Vec::new(),
        selected: None,
    };
    tabs(view, ctx, &mut page);
    toolbar(view, &mut page);
    page.blank();
    match &view.drawn {
        None => match &view.error {
            Some(e) => page.text(format!(" Can't tell what was used: {e}"), styles.muted()),
            None => page.text(" Adding up what was used…", styles.muted()),
        },
        Some(drawn) => content(view, drawn, &mut page),
    }
    // The selected chat in view.
    let height = usize::from(area.height);
    let mut scroll = view.scroll.get();
    if let Some(y) = page.selected {
        if y < scroll + 3 {
            scroll = y.saturating_sub(3);
        } else if y >= scroll + height {
            scroll = y + 1 - height;
        }
    }
    let scroll = scroll.min(page.lines.len().saturating_sub(height));
    view.scroll.set(scroll);
    view.selected_y.set(page.selected);
    for (row, line) in page.lines.into_iter().skip(scroll).take(height).enumerate() {
        let y = area.y + row as u16;
        Paragraph::new(line).render(Rect::new(area.x, y, area.width, 1), buf);
    }
}

fn tabs(view: &UsageView, ctx: &Ctx, page: &mut Page) {
    let styles = page.styles;
    let mut spans = vec![Span::raw(" ")];
    let tabs: Vec<Option<rampant_model::Harness>> = (view.tabs(ctx).into_iter().map(Some))
        .chain([None])
        .collect();
    for tab in tabs {
        let name = tab.map_or("All agents", |h| h.display_name());
        let style = match tab == view.tab {
            true => styles.selected(true).patch(styles.strong()),
            false => styles.muted(),
        };
        spans.push(Span::styled(format!(" {name} "), style));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(" ← →", styles.faint()));
    page.push(spans);
}

fn toolbar(view: &UsageView, page: &mut Page) {
    let styles = page.styles;
    let mut spans = vec![Span::styled(
        format!(" {}", view.range.label()),
        styles.strong(),
    )];
    if let Some(period) = view.drawn.as_ref().and_then(period) {
        spans.push(Span::styled(format!(" · {period}"), styles.muted()));
    }
    let workers = match view.workers_with_lead {
        true => "with lead",
        false => "alone",
    };
    spans.push(Span::styled(
        format!(
            "  r range · s by {} · w workers {workers}",
            split_label(view.split)
        ),
        styles.faint(),
    ));
    page.push(spans);
}

fn content(view: &UsageView, drawn: &Drawn, page: &mut Page) {
    let styles = page.styles;
    let report = &drawn.report;
    let figures = &drawn.figures;
    if let Some(reading) = report.reading {
        page.text(
            format!(
                " Still reading older sessions ({} of {}), so the figures grow.",
                reading.done, reading.total
            ),
            styles.faint(),
        );
    }
    if let Some(e) = &view.error {
        page.text(
            format!(" Can't tell what was used now: {e}"),
            styles.faint(),
        );
    }
    if report.nothing {
        page.text(
            " No session has used anything yet, as far as is known.",
            styles.muted(),
        );
        return;
    }
    if let Some(limit) = &report.limit {
        let cells = 30usize;
        let used = usize::from(limit.used_pct.min(100)) * cells / 100;
        let resets = at(limit.resets_at_ms)
            .map(|t| t.format("%a %-d %b %-H:%M").to_string())
            .unwrap_or_default();
        let fill = match limit.used_pct {
            90.. => styles.fg(styles.colors.fail),
            70.. => styles.fg(styles.colors.wait),
            _ => styles.accent(),
        };
        page.push(vec![
            Span::styled(" Weekly limit  ", styles.text()),
            Span::styled("█".repeat(used), fill),
            Span::styled("░".repeat(cells - used), styles.faint()),
            Span::styled(format!("  {}% used", limit.used_pct), styles.strong()),
            Span::styled(format!(" · resets {resets}"), styles.muted()),
        ]);
    }
    let total = &figures.total;
    let mut spans = vec![
        Span::styled(" Tokens in ", styles.muted()),
        Span::styled(ktok(total.input + total.cached), styles.strong()),
    ];
    if total.cached > 0 {
        spans.push(Span::styled(" · cached ", styles.muted()));
        spans.push(Span::styled(ktok(total.cached), styles.text()));
    }
    spans.push(Span::styled(" · out ", styles.muted()));
    spans.push(Span::styled(ktok(total.output), styles.strong()));
    spans.push(Span::styled(" · cost ", styles.muted()));
    spans.push(Span::styled(dollars(total), styles.strong()));
    page.push(spans);
    if total.cost.is_some() {
        page.text(
            " Cost is the agents' estimate at API prices, not what a subscription charges.",
            styles.faint(),
        );
    }
    page.blank();
    chart(drawn, page);
    page.blank();
    breakdown(drawn, page);
    page.blank();
    chats(view, figures, page);
}

/// The bars, a column of cells each, stacked in the series' colours.
fn chart(drawn: &Drawn, page: &mut Page) {
    let styles = page.styles;
    let figures = &drawn.figures;
    let n = drawn.report.days.len();
    if n == 0 || figures.series.is_empty() {
        return;
    }
    // Each day's tokens by series, in the series' order.
    let stacks: Vec<Vec<(usize, u64)>> = (0..n)
        .map(|d| {
            (figures.series.iter().enumerate())
                .map(|(s, series)| (s, series.days.get(d).map_or(0, Sum::new_tokens)))
                .filter(|(_, t)| *t > 0)
                .collect()
        })
        .collect();
    let max = stacks
        .iter()
        .map(|s| s.iter().map(|(_, t)| t).sum::<u64>())
        .max()
        .unwrap_or(0);
    let axis = 7;
    let room = page.width.saturating_sub(axis + 2);
    let (bar_w, gap) = match room / n.max(1) {
        0 => (1, 0),
        1 => (1, 0),
        2 => (1, 1),
        3 => (2, 1),
        _ => (3, 1),
    };
    let shown = (room / (bar_w + gap)).max(1).min(n);
    let first = n - shown;
    let eighths = |t: u64| -> usize {
        match max {
            0 => 0,
            max => ((t as f64 / max as f64) * (CHART * 8) as f64).round() as usize,
        }
    };
    let colors: Vec<Style> = (figures.series.iter().enumerate())
        .map(|(i, s)| styles.fg(color(styles, &s.of, i)))
        .collect();
    for row in (0..CHART).rev() {
        let label = match row {
            r if r == CHART - 1 => ktok(max),
            0 => "0".to_owned(),
            _ => String::new(),
        };
        let mut spans = vec![Span::styled(format!("{label:>axis$} "), styles.faint())];
        for stack in &stacks[first..] {
            let lo = row * 8;
            let mut acc = 0;
            let mut cell: Option<(usize, usize)> = None;
            for (s, t) in stack {
                acc += eighths(*t);
                if acc > lo {
                    // The series that covers the middle of the cell, else
                    // the top of the stack.
                    cell = Some((*s, (acc - lo).min(8)));
                    if acc >= lo + 4 {
                        break;
                    }
                }
            }
            let glyph = match cell {
                None => " ".to_owned(),
                Some((_, h)) => {
                    let total = acc.min(lo + 8) - lo;
                    let h = if total >= 8 { 8 } else { h.min(total) };
                    [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][h].to_owned()
                }
            };
            let style = cell.map_or(styles.faint(), |(s, _)| colors[s]);
            spans.push(Span::styled(glyph.repeat(bar_w), style));
            spans.push(Span::raw(" ".repeat(gap)));
        }
        page.push(spans);
    }
    // The names under the bars, every so often.
    let mut names = " ".repeat(axis + 1);
    let every = (8 / (bar_w + gap)).max(1);
    let mut skip = 0;
    for (i, day) in drawn.report.days[first..].iter().enumerate() {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let Some(t) = at(*day) else {
            names.push_str(&" ".repeat(bar_w + gap));
            continue;
        };
        let name = match drawn.asked.range.bar() {
            Bar::Day if shown <= 7 => t.format("%a").to_string(),
            Bar::Day => t.format("%-d").to_string(),
            Bar::Week => t.format("%-d %b").to_string(),
            Bar::Month => t.format("%b").to_string(),
        };
        let cells = (bar_w + gap) * every;
        if i % every == 0 && name.chars().count() <= cells {
            names.push_str(&format!("{name:<cells$}"));
            skip = every - 1;
        } else {
            names.push_str(&" ".repeat(bar_w + gap));
        }
    }
    page.text(names, styles.faint());
}

fn breakdown(drawn: &Drawn, page: &mut Page) {
    let styles = page.styles;
    let figures = &drawn.figures;
    page.text(format!(" By {}", split_label(drawn.split)), styles.accent());
    let name_w = (figures.series.iter())
        .map(|s| s.name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(8, 32);
    for (i, s) in figures.series.iter().enumerate() {
        let name: String = s.name.chars().take(name_w).collect();
        let mut spans = vec![
            Span::styled(" ■ ", styles.fg(color(styles, &s.of, i))),
            Span::styled(format!("{name:<name_w$}"), styles.text()),
            Span::styled(
                format!("  {:>6}", ktok(s.sum.new_tokens())),
                styles.strong(),
            ),
            Span::styled(format!("  {:>9}", dollars(&s.sum)), styles.text()),
        ];
        if figures.split_limit {
            spans.push(Span::styled(
                format!("  {:>6} of the limit", points(s.sum.limit.unwrap_or(0.))),
                styles.muted(),
            ));
        }
        spans.push(Span::styled(
            format!("  {}", series_chats(s)),
            styles.faint(),
        ));
        page.push(spans);
    }
}

fn series_chats(s: &Series) -> String {
    let n = counted(s.chats, "chat");
    match s.at_most {
        true => format!("up to {n}"),
        false => n,
    }
}

fn chats(view: &UsageView, figures: &Figures, page: &mut Page) {
    let styles = page.styles;
    let n: usize = figures.chats.iter().map(|l| l.chat.count).sum();
    page.text(format!(" Chats · {}", counted(n, "chat")), styles.accent());
    if figures.chats.is_empty() {
        page.text("   None used anything in this range.", styles.muted());
        return;
    }
    let lines = view.lines();
    let find = |key: &rampant_view::usage::figures::ChatKey| {
        (figures.chats.iter())
            .flat_map(|led| std::iter::once(&led.chat).chain(&led.workers))
            .find(|c| c.key == *key)
    };
    for line in &lines {
        let selected = view.selected.as_ref() == Some(line);
        if selected {
            page.selected = Some(page.lines.len());
        }
        let mark = if selected { " ›" } else { "  " };
        let row = match line {
            Line::Chat(key) => {
                let Some(led) = figures.chats.iter().find(|l| l.chat.key == *key) else {
                    continue;
                };
                let workers = led.worker_count();
                let open = view.open.contains_key(key);
                let tag = match (workers, open) {
                    (0, _) => String::new(),
                    (n, false) => format!(" ▸ {}", counted(n, "worker")),
                    (n, true) => format!(" ▾ {}", counted(n, "worker")),
                };
                chat_row(styles, &led.chat, &led.sum, &tag, "")
            }
            Line::Own(key) => match find(key) {
                Some(chat) => {
                    let mut own = chat.clone();
                    own.title = "itself".into();
                    chat_row(styles, &own, &chat.sum, "", "    ")
                }
                None => continue,
            },
            Line::Worker(_, key) => match find(key) {
                Some(chat) => chat_row(styles, chat, &chat.sum, "", "    ↳ "),
                None => continue,
            },
            Line::MoreWorkers(lead) => {
                let led = figures.chats.iter().find(|l| l.chat.key == *lead);
                let more = led.map_or(0, |l| l.workers.len().saturating_sub(super::WORKERS));
                vec![Span::styled(
                    format!("    + {} more", counted(more, "worker")),
                    styles.muted(),
                )]
            }
            Line::MoreChats => vec![Span::styled("  + Show more chats", styles.muted())],
        };
        let mut spans = vec![Span::styled(mark, styles.accent())];
        spans.extend(row);
        let at = page.lines.len();
        page.push(spans);
        if selected {
            let line = std::mem::take(&mut page.lines[at]);
            page.lines[at] = line.patch_style(styles.selected(true));
        }
    }
    page.text("   ↑ ↓ choose · ↵ open · Space workers", styles.faint());
}

fn chat_row(
    styles: &Styles,
    chat: &Chat,
    sum: &Sum,
    tag: &str,
    indent: &str,
) -> Vec<Span<'static>> {
    let style = match chat.opens {
        Opens::Yes => styles.text(),
        _ => styles.muted(),
    };
    let title: String = chat.title.chars().take(48).collect();
    let mut about = vec![chat.project.clone(), chat.harness.short_name().to_owned()];
    about.retain(|s| !s.is_empty());
    vec![
        Span::styled(format!("{indent}{title}"), style),
        Span::styled(tag.to_owned(), styles.faint()),
        Span::styled(format!("  {}", about.join(" · ")), styles.faint()),
        Span::styled(format!("  {}", ktok(sum.new_tokens())), styles.strong()),
        Span::styled(format!(" · {}", dollars(sum)), styles.muted()),
    ]
}
