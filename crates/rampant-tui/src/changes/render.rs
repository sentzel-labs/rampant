//! Drawing the panel: a header naming what is shown, the commits and the
//! files' tree on the left, the diff (or the whole file) on the right, and
//! a bar at the foot for what is typed or asked; the menu of writes and
//! the sheet of keys over them. A narrow panel shows only the area the
//! keys are in.

use rampant_protocol::ChangeScope;
use rampant_view::changes::conflict::{Part, Version};
use rampant_view::changes::diff::{DiffRows, Row, Sign};
use rampant_view::changes::items::Item;
use rampant_view::changes::short_oid;
use rampant_view::changes::timeline::{Chosen, Row as TimelineRow, Shown};
use rampant_view::changes::tree::TreeRow;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use rampant_core::fmt::plural;

use super::find::Find;
use super::keys::LISTED;
use super::rows::Patch;
use super::whole::Mark;
use super::{Area, Bar, ChangesView, Listing};
use crate::style::Styles;
use crate::views::Ctx;

/// Narrower than this, the panel shows one area at a time.
const NARROW: u16 = 70;

/// The parts of the panel's area.
struct Parts {
    header: Rect,
    timeline: Option<Rect>,
    tree: Option<Rect>,
    rule: Option<Rect>,
    diff: Option<Rect>,
    bar: Rect,
}

fn parts(view: &ChangesView, area: Rect) -> Parts {
    let header = Rect { height: 1, ..area };
    let bar = Rect {
        y: area.bottom().saturating_sub(1),
        height: 1.min(area.height),
        ..area
    };
    let body = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(2),
        ..area
    };
    let areas = view.areas();
    let timeline = areas.contains(&Area::List);
    let tree = areas.contains(&Area::Files);
    if area.width < NARROW || !(timeline || tree) {
        let shown = Some(body);
        return match view.area() {
            Area::List if view.viewing.is_none() => Parts {
                header,
                timeline: shown,
                tree: None,
                rule: None,
                diff: None,
                bar,
            },
            Area::Files if view.viewing.is_none() => Parts {
                header,
                timeline: None,
                tree: shown,
                rule: None,
                diff: None,
                bar,
            },
            _ => Parts {
                header,
                timeline: None,
                tree: None,
                rule: None,
                diff: shown,
                bar,
            },
        };
    }
    let width = (area.width / 3).clamp(24, 44);
    let left = Rect { width, ..body };
    let rule = Rect {
        x: body.x + width,
        width: 1,
        ..body
    };
    let diff = Rect {
        x: body.x + width + 1,
        width: body.width.saturating_sub(width + 1),
        ..body
    };
    let (timeline, tree) = match (timeline, tree) {
        (true, true) => {
            let rows = view.shown_history().map_or(1, |s| s.rows().len()) as u16;
            let height = rows.min(left.height / 2).max(3.min(left.height));
            (
                Some(Rect { height, ..left }),
                Some(Rect {
                    y: left.y + height,
                    height: left.height.saturating_sub(height),
                    ..left
                }),
            )
        }
        (true, false) => (Some(left), None),
        _ => (None, Some(left)),
    };
    Parts {
        header,
        timeline,
        tree,
        rule: Some(rule),
        diff: Some(diff),
        bar,
    }
}

pub(super) fn render(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    if area.height < 3 || area.width < 10 {
        return;
    }
    let styles = ctx.styles;
    let parts = parts(view, area);
    if view.held_back() {
        let label = (ctx.sidebar.worktree(&view.worktree))
            .map_or_else(|| view.worktree.path.clone(), |(_, w)| w.label.clone());
        let line = Rect {
            y: area.y + 1,
            height: 1,
            ..area
        };
        Paragraph::new(Line::from(Span::styled(
            format!(" Reading the changes of {label}…"),
            ctx.styles.faint(),
        )))
        .render(line, buf);
        return;
    }
    header(view, ctx, parts.header, buf);
    if let Some(rect) = parts.timeline {
        timeline(view, ctx, rect, buf);
    }
    if let Some(rect) = parts.tree {
        tree(view, ctx, rect, buf);
    }
    if let Some(rule) = parts.rule {
        Block::new()
            .borders(Borders::LEFT)
            .border_style(styles.border())
            .render(rule, buf);
    }
    if let Some(mut rect) = parts.diff {
        if let Some(note) = view.departure_note().filter(|_| rect.height > 2) {
            Paragraph::new(Line::from(Span::styled(format!(" {note}"), styles.muted())))
                .render(Rect { height: 1, ..rect }, buf);
            rect.y += 1;
            rect.height -= 1;
        }
        view.height.set(usize::from(rect.height));
        match &view.viewing {
            Some(_) => whole(view, ctx, rect, buf),
            None => diff(view, ctx, rect, buf),
        }
    }
    bar(view, ctx, parts.bar, buf);
    if view.menu.is_some() {
        menu(view, ctx, area, buf);
    }
    if let Some(at) = view.tray {
        super::tray::render(view, ctx, at, area, buf);
    }
    if view.keys_open {
        keys_sheet(styles, area, buf);
    }
}

pub(super) fn cursor(view: &ChangesView, _ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
    let bar = parts(view, area).bar;
    if let Some(Bar::Naming(input)) = &view.bar {
        return Some(input.cursor_at(NAMING, bar));
    }
    if let Some(draft) = &view.draft {
        return Some(draft.input.cursor_at(COMMENT, bar));
    }
    let find = view.find.as_ref()?;
    Some(find.input.cursor_at(find.prompt(), bar))
}

const NAMING: &str = " Branch name: ";
const COMMENT: &str = " Comment: ";

/// What the scope is called over the panel.
fn scope_name(view: &ChangesView) -> String {
    let base = view.history.as_ref().and_then(|h| h.base.as_ref());
    match &view.scope {
        ChangeScope::Branch {} => match base {
            Some(base) => format!("Everything since {}", base.name),
            None => "Everything".into(),
        },
        ChangeScope::Uncommitted {} => "Uncommitted".into(),
        ChangeScope::Commits { first, last } if first == last => {
            format!("Commit {}", short_oid(last))
        }
        ChangeScope::Commits { first, last } => {
            format!("Commits {} to {}", short_oid(first), short_oid(last))
        }
        ChangeScope::Since { first } => format!("Since {}", short_oid(first)),
        ChangeScope::From { .. } => "Since departure".into(),
        ChangeScope::Stopped {} => "The stopped rebase".into(),
        ChangeScope::Turn { session, prompt } => match view.turn_title(*session, *prompt) {
            Some(title) => format!("Turn “{title}”"),
            None => "One turn".into(),
        },
    }
}

fn header(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let s = styles.colors;
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(scope_name(view), styles.strong()),
    ];
    if let Listing::Ready(changes) = &view.listing {
        let (added, removed) = (changes.files.iter())
            .filter_map(|f| f.lines)
            .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
        spans.push(Span::styled(
            format!("  {}", plural(changes.files.len(), "file", "files")),
            styles.muted(),
        ));
        spans.push(Span::styled(format!("  +{added}"), styles.fg(s.diff_added)));
        spans.push(Span::styled(
            format!(" −{removed}"),
            styles.fg(s.diff_removed),
        ));
    }
    if let Some(doing) = view.under_way() {
        spans.push(Span::styled(format!("  {doing}…"), styles.fg(s.wait)));
    }
    let mut right = Vec::new();
    if !view.comments.is_empty() {
        right.push(Span::styled(
            plural(view.comments.len(), "comment", "comments"),
            styles.accent(),
        ));
        let unplaced = view.unplaced();
        if unplaced > 0 {
            right.push(Span::styled(
                format!(" ({unplaced} not here)"),
                styles.faint(),
            ));
        }
        right.push(Span::raw(" "));
    }
    if let Some(to) = view.comments_go(ctx) {
        right.push(Span::styled(format!("→ {} ", to.name()), styles.muted()));
    }
    let width: usize = right.iter().map(Span::width).sum();
    Paragraph::new(Line::from(spans)).render(area, buf);
    if width < usize::from(area.width) / 2 {
        let at = Rect {
            x: area.right() - width as u16,
            width: width as u16,
            ..area
        };
        Paragraph::new(Line::from(right)).render(at, buf);
    }
}

/// What a row of the timeline says.
fn timeline_text(shown: &Shown, row: TimelineRow) -> (String, Option<String>) {
    let history = shown.history;
    let stat =
        |s: Option<rampant_protocol::DiffStat>| s.map(|s| format!("+{} −{}", s.added, s.deleted));
    let commit = |c: Option<&rampant_protocol::HistoryCommit>| match c {
        Some(c) => format!("{} {}", short_oid(&c.oid), c.subject),
        None => String::new(),
    };
    match row {
        TimelineRow::All => (
            match &history.base {
                Some(base) => format!("Everything since {}", base.name),
                None => "Everything".into(),
            },
            stat(history.everything),
        ),
        TimelineRow::Last => match &history.last_turn {
            Some(turn) if shown.last_changed() => {
                (format!("Last turn: {}", turn.title), stat(turn.changed))
            }
            _ => ("Last turn changed nothing".into(), None),
        },
        TimelineRow::Work => match history.uncommitted {
            Some(u) if u.files > 0 => (
                "Uncommitted".into(),
                Some(plural(u.files as usize, "file", "files")),
            ),
            Some(_) => ("Nothing uncommitted".into(), None),
            None => ("What is uncommitted can't be read".into(), None),
        },
        TimelineRow::Turn(turn, _) => match turn.and_then(|t| history.turns.get(t as usize)) {
            Some(turn) => (format!("Agent's turn: {}", turn.title), None),
            None => ("Outside any turn".into(), None),
        },
        TimelineRow::Commit(at) => {
            let number = shown.number(at);
            (commit(shown.commit_of(row)), Some(format!("{number}")))
        }
        TimelineRow::Todo(_) => (format!("↻ {}", commit(shown.commit_of(row))), None),
        TimelineRow::Stopped => match shown.commit_of(row) {
            Some(c) => (
                format!("Stopped at {} {}", short_oid(&c.oid), c.subject),
                None,
            ),
            None => ("Between two commits".into(), None),
        },
        TimelineRow::Unlisted(n) => (
            format!("{} more", plural(n as usize, "commit", "commits")),
            None,
        ),
        TimelineRow::Base => match &history.base {
            Some(base) if base.new_total > 0 => {
                (base.name.clone(), Some(format!("{} new", base.new_total)))
            }
            Some(base) => (base.name.clone(), None),
            None => (String::new(), None),
        },
        TimelineRow::New(_) | TimelineRow::Earlier(_) => (commit(shown.commit_of(row)), None),
        TimelineRow::NewUnlisted(n) => (format!("{n} more"), None),
        TimelineRow::Before => (
            match &history.branch {
                Some(branch) => format!("Before {branch} started"),
                None => "Before the branch started".into(),
            },
            None,
        ),
    }
}

/// Whether the scope shown takes in `row`.
fn lit(shown: &Shown, row: TimelineRow) -> bool {
    if let Some(place) = shown.place_of(row) {
        return shown.lit(place);
    }
    match (shown.chosen(), row) {
        (Chosen::All, TimelineRow::All) | (Chosen::Last, TimelineRow::Last) => true,
        (Chosen::Turn(t), TimelineRow::Turn(Some(of), _)) => t == of,
        (Chosen::Other(other), row) => other == row,
        _ => false,
    }
}

fn timeline(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let Some(shown) = view.shown_history() else {
        let text = match &view.history_error {
            Some(why) => format!(" The commits can't be read: {why}"),
            None => " Reading the commits…".into(),
        };
        Paragraph::new(Span::styled(text, styles.muted())).render(area, buf);
        return;
    };
    let rows = shown.rows();
    let cursor = shown.cursor(view.span_from);
    let keyed = ctx.focused && view.area() == Area::List;
    let at = cursor
        .and_then(|c| rows.iter().position(|r| *r == c))
        .unwrap_or(0);
    let height = usize::from(area.height);
    let top = at.saturating_sub(height.saturating_sub(1));
    for (i, row) in rows.iter().enumerate().skip(top).take(height) {
        let y = area.y + (i - top) as u16;
        let (text, detail) = timeline_text(&shown, *row);
        let on = lit(&shown, *row);
        let style = match row {
            TimelineRow::Base
            | TimelineRow::Unlisted(_)
            | TimelineRow::NewUnlisted(_)
            | TimelineRow::Before => styles.muted(),
            TimelineRow::New(_) | TimelineRow::Earlier(_) => styles.faint(),
            _ if shown.scope_of(*row).is_none() => styles.faint(),
            _ if on => styles.strong(),
            _ => styles.text(),
        };
        let mark = match on {
            true => Span::styled("▌", styles.accent()),
            false => Span::raw(" "),
        };
        let mut spans = vec![mark, Span::styled(text, style)];
        if let Some(detail) = detail {
            spans.push(Span::styled(format!("  {detail}"), styles.faint()));
        }
        let line_area = Rect {
            y,
            height: 1,
            ..area
        };
        let mut paragraph = Paragraph::new(Line::from(spans));
        if Some(*row) == cursor {
            paragraph = paragraph.style(styles.selected(keyed));
        }
        paragraph.render(line_area, buf);
    }
}

/// The colour of a file's status letter.
fn status_style(styles: &Styles, status: char) -> Style {
    let s = styles.colors;
    match status {
        'A' | 'C' => styles.fg(s.diff_added),
        'D' => styles.fg(s.diff_removed),
        'R' | 'T' => styles.accent(),
        _ => styles.fg(s.wait),
    }
}

fn tree(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let message = match &view.listing {
        Listing::Loading => Some(" Reading the changes…".to_owned()),
        Listing::Failed(why) => Some(format!(" {why}")),
        Listing::Ready(changes) if changes.files.is_empty() => Some(match &changes.unavailable {
            Some(why) => format!(" {}", view.unavailable(why)),
            None => " No changes".into(),
        }),
        Listing::Ready(_) => None,
    };
    if let Some(message) = message {
        Paragraph::new(Span::styled(message, styles.muted())).render(area, buf);
        return;
    }
    let visible = view.visible();
    let height = usize::from(area.height);
    let top = view.tree_at.saturating_sub(height.saturating_sub(1));
    let keyed = ctx.focused && view.area() == Area::Files;
    for (i, &r) in visible.iter().enumerate().skip(top).take(height) {
        let y = area.y + (i - top) as u16;
        let row = &view.tree[r];
        let indent = "  ".repeat(row.depth());
        let spans = match row {
            TreeRow::Dir { name, path, .. } => {
                let fold = match view.collapsed.contains(path) {
                    true => "▸ ",
                    false => "▾ ",
                };
                vec![
                    Span::raw(format!(" {indent}")),
                    Span::styled(fold, styles.faint()),
                    Span::styled(format!("{name}/"), styles.muted()),
                ]
            }
            TreeRow::File { .. } => {
                let index = view.file_of(row).unwrap_or(usize::MAX);
                let Some(file) = view.files().get(index) else {
                    continue;
                };
                let name = rampant_view::paths::basename(&file.path).to_owned();
                let selected = view.selected == Some(index);
                let mut spans = vec![
                    Span::raw(format!(" {indent}")),
                    Span::styled(
                        format!("{} ", file.status),
                        status_style(styles, file.status),
                    ),
                    Span::styled(
                        name,
                        match selected {
                            true => styles.strong(),
                            false => styles.text(),
                        },
                    ),
                ];
                if let Some((a, d)) = file.lines {
                    spans.push(Span::styled(
                        format!(" +{a}"),
                        styles.fg(styles.colors.diff_added),
                    ));
                    spans.push(Span::styled(
                        format!(" −{d}"),
                        styles.fg(styles.colors.diff_removed),
                    ));
                }
                let n = view.comments.iter().filter(|c| c.path == file.path).count();
                if n > 0 {
                    spans.push(Span::styled(format!(" ✎{n}"), styles.accent()));
                }
                spans
            }
        };
        let mut paragraph = Paragraph::new(Line::from(spans));
        if i == view.tree_at {
            paragraph = paragraph.style(styles.selected(keyed));
        }
        paragraph.render(
            Rect {
                y,
                height: 1,
                ..area
            },
            buf,
        );
    }
}

/// `text` from column `skip` on, its tabs as spaces.
fn visible_text(text: &str, skip: usize) -> String {
    text.replace('\t', "    ").chars().skip(skip).collect()
}

/// `text` in `style`, what find looks for in it marked.
fn with_hits(text: String, style: Style, find: Option<&Find>) -> Vec<Span<'static>> {
    let hits = find.map(|f| f.hits(&text)).unwrap_or_default();
    if hits.is_empty() {
        return vec![Span::styled(text, style)];
    }
    let mut spans = Vec::new();
    let mut at = 0;
    for (from, to) in hits {
        if from < at || !text.is_char_boundary(from) || !text.is_char_boundary(to) {
            continue;
        }
        spans.push(Span::styled(text[at..from].to_owned(), style));
        spans.push(Span::styled(
            text[from..to].to_owned(),
            style.add_modifier(Modifier::REVERSED),
        ));
        at = to;
    }
    spans.push(Span::styled(text[at..].to_owned(), style));
    spans
}

/// `text` cut into pieces of `width` characters, at least one.
fn chunks(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || width == 0 {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

/// `spans` padded with spaces, or cut, to `width` columns.
fn fit(mut spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut used = 0;
    let mut out = Vec::new();
    for span in spans.drain(..) {
        let left = width.saturating_sub(used);
        if left == 0 {
            break;
        }
        let n = span.content.chars().count();
        if n <= left {
            used += n;
            out.push(span);
        } else {
            let cut: String = span.content.chars().take(left).collect();
            used += left;
            out.push(Span::styled(cut, span.style));
        }
    }
    if used < width {
        out.push(Span::raw(" ".repeat(width - used)));
    }
    out
}

/// What the diff's drawing reads of the panel, once per draw.
struct Drawing<'a> {
    view: &'a ChangesView,
    ctx: &'a Ctx<'a>,
    find: Option<&'a Find>,
    /// The rows a range being marked takes in, of the file the keys are on.
    picked: Option<(usize, usize, usize)>,
    /// Columns the whole diff is wide.
    width: usize,
    wrap: bool,
}

impl Drawing<'_> {
    /// The widest line number of the file at `f`, for its gutter.
    fn numbers(&self, f: usize) -> usize {
        let rows = self.view.patch(f).and_then(Patch::rows);
        rows.map(|r| {
            (r.rows().iter())
                .filter_map(|row| match row {
                    Row::Line { at: (o, n), .. } => o.max(n).map(|n| n.to_string().len()),
                    _ => None,
                })
                .max()
                .unwrap_or(1)
        })
        .unwrap_or(1)
        .max(3)
    }

    /// The style and sign of a line.
    fn sign(&self, sign: Sign) -> (char, Style) {
        let (styles, s) = (self.ctx.styles, self.ctx.styles.colors);
        match sign {
            Sign::Added => ('+', styles.fg(s.diff_added)),
            Sign::Removed => ('-', styles.fg(s.diff_removed)),
            Sign::Same => (' ', styles.text()),
        }
    }

    /// The mark left of row `row` of the file at `f`: in the range being
    /// marked, or under a comment.
    fn gutter(&self, f: usize, row: usize) -> Span<'static> {
        let styles = self.ctx.styles;
        match (self.view.commented(f, row), self.picked) {
            (_, Some((g, a, b))) if g == f && (a..=b).contains(&row) => {
                Span::styled("┃", styles.accent())
            }
            (true, _) => Span::styled("▌", styles.accent()),
            _ => Span::raw(" "),
        }
    }

    /// A line of a file, unified: the gutter, both numbers, the sign and
    /// the text, wrapped or scrolled.
    fn row_lines(&self, f: usize, row: usize, rows: &super::rows::Rows) -> Vec<Line<'static>> {
        let styles = self.ctx.styles;
        let width = self.numbers(f);
        let Some(Row::Line {
            sign,
            at: (old, new),
            ..
        }) = rows.rows().get(row)
        else {
            return vec![self.gap_line(f, row, rows, width * 2 + 1)];
        };
        let num = |n: Option<u32>| n.map_or(" ".repeat(width), |n| format!("{n:>width$}"));
        let (mark, style) = self.sign(*sign);
        let head = vec![
            self.gutter(f, row),
            Span::styled(format!("{} {} ", num(*old), num(*new)), styles.faint()),
            Span::styled(format!("{mark} "), style),
        ];
        let text = rows.text(row).unwrap_or("");
        if !self.wrap {
            let mut spans = head;
            spans.extend(with_hits(
                visible_text(text, self.view.scroll_x),
                style,
                self.find,
            ));
            return vec![Line::from(spans)];
        }
        let lead = 1 + width * 2 + 2 + 2;
        let text = text.replace('\t', "    ");
        (chunks(&text, self.width.saturating_sub(lead).max(8)).into_iter())
            .enumerate()
            .map(|(k, chunk)| {
                let mut spans = match k {
                    0 => head.clone(),
                    _ => vec![Span::raw(" ".repeat(lead))],
                };
                spans.extend(with_hits(chunk, style, self.find));
                Line::from(spans)
            })
            .collect()
    }

    /// A row between hunks: lines not shown, and git's name for where
    /// the next hunk is.
    fn gap_line(
        &self,
        f: usize,
        row: usize,
        rows: &super::rows::Rows,
        indent: usize,
    ) -> Line<'static> {
        let styles = self.ctx.styles;
        let within = match self.view.patch(f) {
            Some(Patch::Ready { within, .. }) => Some(within),
            _ => None,
        };
        let next = rows.hunk_of(row + 1);
        let name = next
            .and_then(|k| within.and_then(|w| w.get(k)))
            .filter(|w| !w.is_empty())
            .map_or(String::new(), |w| format!(" {w}"));
        let hidden = match rows.rows().get(row) {
            Some(Row::Hidden(lines)) => {
                format!(" {} · Enter shows them", super::unchanged::says(*lines))
            }
            _ => String::new(),
        };
        Line::from(vec![
            Span::styled(format!(" {}⋯{name}", " ".repeat(indent)), styles.faint()),
            Span::styled(hidden, styles.faint()),
        ])
    }

    /// A pair of rows side by side: the old line left, the new right,
    /// each wrapped or cut to its half.
    fn pair_lines(&self, f: usize, k: usize, rows: &super::rows::Rows) -> Vec<Line<'static>> {
        let styles = self.ctx.styles;
        let Some(pair) = self.view.pairs_of(f).get(k).copied() else {
            return vec![Line::default()];
        };
        let width = self.numbers(f);
        if let Some(row) = pair
            .old
            .filter(|r| !matches!(rows.rows().get(*r), Some(Row::Line { .. })))
        {
            return vec![self.gap_line(f, row, rows, width + 2)];
        }
        let half = self.width.saturating_sub(1) / 2;
        let lead = width + 3;
        let room = half.saturating_sub(lead).max(4);
        // A side's lines: its number and sign, then its text in pieces.
        let side = |row: Option<usize>, old: bool| -> Vec<Vec<Span<'static>>> {
            let Some(row) = row else {
                return vec![vec![Span::styled(" ".repeat(half), styles.faint())]];
            };
            let Some(Row::Line { sign, at, .. }) = rows.rows().get(row) else {
                return vec![Vec::new()];
            };
            let n = if old { at.0 } else { at.1 };
            let num = n.map_or(" ".repeat(width), |n| format!("{n:>width$}"));
            let (mark, style) = self.sign(*sign);
            let text = rows.text(row).unwrap_or("").replace('\t', "    ");
            let pieces = match self.wrap {
                true => chunks(&text, room),
                false => vec![text.chars().skip(self.view.scroll_x).collect()],
            };
            (pieces.into_iter().enumerate())
                .map(|(i, piece)| {
                    let mut spans = match i {
                        0 => vec![
                            Span::styled(format!("{num} "), styles.faint()),
                            Span::styled(format!("{mark} "), style),
                        ],
                        _ => vec![Span::raw(" ".repeat(lead))],
                    };
                    spans.extend(with_hits(piece, style, self.find));
                    fit(spans, half)
                })
                .collect()
        };
        let (left, right) = (side(pair.old, true), side(pair.new, false));
        let gutter = pair
            .new
            .or(pair.old)
            .map_or(Span::raw(" "), |row| self.gutter(f, row));
        (0..left.len().max(right.len()))
            .map(|i| {
                let blank = || vec![Span::raw(" ".repeat(half))];
                let mut spans = vec![match i {
                    0 => gutter.clone(),
                    _ => Span::raw(" "),
                }];
                spans.extend(left.get(i).cloned().unwrap_or_else(blank));
                spans.push(Span::styled("│", styles.faint()));
                spans.extend(right.get(i).cloned().unwrap_or_default());
                Line::from(spans)
            })
            .collect()
    }

    /// The lines `item` is drawn as.
    fn lines(&self, item: Item) -> Vec<Line<'static>> {
        let (view, styles) = (self.view, self.ctx.styles);
        let s = styles.colors;
        let find = self.find;
        let indent = |f: usize| " ".repeat(self.numbers(f) * 2 + 1);
        let one = |line: Line<'static>| vec![line];
        match item {
            Item::About => one(Line::from(Span::styled(
                format!(" {}", view.about().unwrap_or_default()),
                styles.accent(),
            ))),
            Item::Nothing => one(Line::from(Span::styled(
                match &view.listing {
                    Listing::Ready(c) => (c.unavailable.as_deref())
                        .map_or(" No changes".into(), |w| {
                            format!(" {}", view.unavailable(w))
                        }),
                    _ => String::new(),
                },
                styles.muted(),
            ))),
            Item::Header(f) => {
                let Some(file) = view.files().get(f) else {
                    return one(Line::default());
                };
                let mut spans = vec![Span::styled(
                    format!(" {} ", file.status),
                    status_style(styles, file.status),
                )];
                spans.extend(with_hits(file.path.clone(), styles.strong(), find));
                if let Some(old) = &file.old_path {
                    spans.push(Span::styled(format!("  (was {old})"), styles.muted()));
                }
                if let Some((a, d)) = file.lines {
                    spans.push(Span::styled(format!("  +{a}"), styles.fg(s.diff_added)));
                    spans.push(Span::styled(format!(" −{d}"), styles.fg(s.diff_removed)));
                }
                if view.patch(f).is_some_and(|p| !p.is_current()) {
                    spans.push(Span::styled("  reading again…", styles.faint()));
                }
                one(Line::from(spans))
            }
            Item::Note(f) => {
                let text = match view.patch(f) {
                    Some(Patch::Note(why)) => why.clone(),
                    _ => "Reading its changes…".into(),
                };
                one(Line::from(Span::styled(
                    format!("   {text}"),
                    styles.muted(),
                )))
            }
            Item::Whitespace(_) => one(Line::from(Span::styled(
                "   Only its whitespace changed, and whitespace changes are hidden.",
                styles.muted(),
            ))),
            Item::Hunk(f, k) => {
                let name = view.hunks_of(f).map(|s| s.name(k)).unwrap_or_default();
                one(Line::from(vec![
                    Span::styled(format!(" {}─ {name}", indent(f)), styles.faint()),
                    Span::styled("  Enter discards this part", styles.faint()),
                ]))
            }
            Item::Row(f, row) => match view.patch(f).and_then(Patch::rows) {
                Some(rows) => self.row_lines(f, row, rows),
                None => one(Line::default()),
            },
            Item::Pair(f, k) => match view.patch(f).and_then(Patch::rows) {
                Some(rows) => self.pair_lines(f, k, rows),
                None => one(Line::default()),
            },
            Item::Card(f, id) => {
                let text = view.comment(id).map_or(String::new(), |c| c.text.clone());
                let mut spans = vec![Span::styled(format!(" {}▎ ", indent(f)), styles.accent())];
                spans.extend(with_hits(text, styles.text(), find));
                one(Line::from(spans))
            }
            Item::Draft(f) => {
                let text = view
                    .draft
                    .as_ref()
                    .map_or("", |d| d.input.text())
                    .to_owned();
                let shown = match text.is_empty() {
                    true => Span::styled("Write the comment below", styles.faint()),
                    false => Span::styled(text, styles.text()),
                };
                one(Line::from(vec![
                    Span::styled(format!(" {}✎ ", indent(f)), styles.accent()),
                    shown,
                ]))
            }
            Item::More(_) | Item::Next => one(Line::default()),
        }
    }
}

/// The items of the diff drawn as lines, a wrapped one over several.
fn diff(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    view.width.set(area.width);
    let items = view.items();
    if items.is_empty() {
        let text = match &view.listing {
            Listing::Loading => " Reading the changes…".to_owned(),
            Listing::Failed(why) => format!(" {why}"),
            Listing::Ready(_) => String::new(),
        };
        Paragraph::new(Span::styled(text, styles.muted())).render(area, buf);
        return;
    }
    let height = usize::from(area.height);
    let at = view.diff_at.min(items.len() - 1);
    let keyed = ctx.focused && view.area() == Area::Diff && view.draft.is_none();
    let line = items.get(at).and_then(|i| view.line_of(*i));
    let picked = match (view.mark, line) {
        (Some(mark), Some((f, row))) => Some((f, mark.min(row), mark.max(row))),
        (Some(mark), None) => Some((usize::MAX, mark, mark)),
        _ => None,
    };
    let drawing = Drawing {
        view,
        ctx,
        find: view.find.as_ref(),
        picked,
        width: usize::from(area.width),
        wrap: view.wraps(),
    };
    // The keys' item in view, whole if it fits.
    let mut top = view.top.get().min(at);
    let tall = |i: usize| drawing.lines(items[i]).len();
    loop {
        let below: usize = (top..=at).map(tall).sum();
        if below <= height || top == at {
            break;
        }
        top += 1;
    }
    view.top.set(top);
    let mut y = 0usize;
    for (i, item) in items.iter().enumerate().skip(top) {
        if y >= height {
            break;
        }
        for line in drawing.lines(*item) {
            if y >= height {
                break;
            }
            let mut paragraph = Paragraph::new(line);
            if i == at {
                paragraph = paragraph.style(styles.selected(keyed));
            }
            paragraph.render(
                Rect {
                    y: area.y + y as u16,
                    height: 1,
                    ..area
                },
                buf,
            );
            y += 1;
        }
    }
}

/// The file whole, its lines numbered and marked.
fn whole(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let s = styles.colors;
    let Some(viewing) = &view.viewing else {
        return;
    };
    let mut head = vec![
        Span::styled(format!(" {}", viewing.path), styles.strong()),
        Span::styled("  whole · o or Esc goes back to the diff", styles.faint()),
    ];
    if viewing.picture {
        head.push(Span::styled(" · Enter opens it outside", styles.faint()));
    }
    match viewing.rendered.as_ref().map(|r| r.shown) {
        Some(true) => head.push(Span::styled(" · r source", styles.faint())),
        Some(false) => head.push(Span::styled(" · r rendered", styles.faint())),
        None => {}
    }
    let head = Line::from(head);
    Paragraph::new(head).render(Rect { height: 1, ..area }, buf);
    let body = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(1),
        ..area
    };
    if let Some(rendered) = viewing.rendering() {
        let page = Rect {
            x: body.x + 1,
            width: body.width.saturating_sub(2),
            ..body
        };
        let drawn = rendered.lines(styles, page.width);
        let height = usize::from(page.height);
        let top = rendered.top.get().min(drawn.0.len().saturating_sub(1));
        let shown: Vec<Line> = (drawn.0.iter()).skip(top).take(height).cloned().collect();
        Paragraph::new(shown).render(page, buf);
        return;
    }
    let lines = match &viewing.text {
        _ if viewing.picture => {
            let picture = (viewing.image).get_or_init(|| ctx.env.pictures.load(&viewing.full));
            picture.render(body, buf, styles.muted());
            return;
        }
        crate::pickers::viewer::Text::Lines(lines) => lines,
        crate::pickers::viewer::Text::Binary => {
            let text = format!(" {} is binary", viewing.path);
            Paragraph::new(Span::styled(text, styles.muted())).render(body, buf);
            return;
        }
        crate::pickers::viewer::Text::Unreadable(why) => {
            let text = format!(" Can't read {}: {why}", viewing.path);
            Paragraph::new(Span::styled(text, styles.muted())).render(body, buf);
            return;
        }
    };
    let height = usize::from(body.height);
    let at = viewing.at.min(lines.len().saturating_sub(1));
    let mut top = viewing.top.get().min(at);
    if at >= top + height {
        top = at + 1 - height;
    }
    viewing.top.set(top);
    let width = lines.len().to_string().len().max(3);
    let find = view.find.as_ref();
    for (i, text) in lines.iter().enumerate().skip(top).take(height) {
        let y = body.y + (i - top) as u16;
        let number = (i + 1) as u32;
        let mark = match viewing.marks.get(&number) {
            Some(Mark::Added) => Span::styled("▌", styles.fg(s.diff_added)),
            Some(Mark::After) => Span::styled("▔", styles.fg(s.diff_removed)),
            None => Span::raw(" "),
        };
        let style = match viewing.part(i) {
            Some(Part::Label(_) | Part::End) => styles.strong(),
            Some(Part::Line(Version::Head)) => styles.fg(s.diff_removed),
            Some(Part::Line(Version::Commit)) => styles.fg(s.diff_added),
            Some(Part::Line(Version::Before)) => styles.muted(),
            None => styles.text(),
        };
        let mut spans = vec![
            mark,
            Span::styled(format!("{number:>width$} "), styles.faint()),
        ];
        spans.extend(with_hits(visible_text(text, view.scroll_x), style, find));
        let mut paragraph = Paragraph::new(Line::from(spans));
        if i == at {
            paragraph = paragraph.style(styles.selected(ctx.focused));
        }
        paragraph.render(
            Rect {
                y,
                height: 1,
                ..body
            },
            buf,
        );
    }
}

fn bar(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    match &view.bar {
        Some(Bar::Confirm(question, _)) => {
            let line = Line::from(vec![
                Span::styled(format!(" {question}"), styles.strong()),
                Span::styled("  y yes · n no", styles.muted()),
            ]);
            Paragraph::new(line).render(area, buf);
            return;
        }
        Some(Bar::Naming(input)) => {
            input.render(NAMING, "a new branch at this commit", styles, area, buf);
            return;
        }
        None => {}
    }
    if let Some(draft) = &view.draft {
        let hint = "Enter saves · ⌃Enter sends it · Esc drops it";
        input_with_hint(&draft.input, COMMENT, hint, styles, area, buf);
        return;
    }
    if let Some(find) = &view.find {
        let hint = match (find.line, view.find_count()) {
            (true, _) => "Enter goes to it · Esc".to_owned(),
            (false, Some((at, n))) if !find.input.is_empty() => {
                format!("{at} of {n} · Enter next · Esc")
            }
            _ => "Enter next · Esc".to_owned(),
        };
        input_with_hint(&find.input, find.prompt(), &hint, styles, area, buf);
        return;
    }
    let hint = match (view.viewing.is_some(), view.area()) {
        (true, _) => "j k move · / find · ⌃G line · o back · ? keys",
        (_, Area::List) => "j k choose · ⇧J ⇧K take in more · Tab files · m actions · ? keys",
        (_, Area::Files) => "j k files · Enter diff · Tab next · m actions · ? keys",
        (_, Area::Diff) => {
            "Enter comment · v mark · { } hunks · S send · o file · m actions · ? keys"
        }
    };
    Paragraph::new(Span::styled(format!(" {hint}"), styles.faint())).render(area, buf);
}

/// `input` after `prompt`, with `hint` at the right where there is room.
fn input_with_hint(
    input: &crate::pickers::input::Input,
    prompt: &str,
    hint: &str,
    styles: &Styles,
    area: Rect,
    buf: &mut Buffer,
) {
    let hint_width = hint.chars().count() as u16 + 2;
    let wide = area.width > hint_width * 2;
    let field = match wide {
        true => Rect {
            width: area.width - hint_width,
            ..area
        },
        false => area,
    };
    input.render(prompt, "", styles, field, buf);
    if wide {
        let at = Rect {
            x: area.right() - hint_width,
            width: hint_width,
            ..area
        };
        Paragraph::new(Span::styled(format!(" {hint}"), styles.faint())).render(at, buf);
    }
}

/// A box of `height` rows and `width` columns in the middle of `area`.
pub(super) fn boxed(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn menu(view: &ChangesView, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let offers = view.offers(ctx);
    let at = view.menu.unwrap_or(0).min(offers.len().saturating_sub(1));
    let widest = (offers.iter())
        .map(|o| o.label.chars().count() + o.blocked.as_ref().map_or(0, |b| b.len() + 3) + 6)
        .max()
        .unwrap_or(20) as u16;
    let rect = boxed(area, widest.max(30) + 2, offers.len() as u16 + 2);
    Clear.render(rect, buf);
    let block = Block::bordered()
        .title(" What can be done ")
        .border_style(styles.border())
        .style(styles.panel());
    let inner = block.inner(rect);
    block.render(rect, buf);
    for (i, offer) in offers.iter().enumerate().take(usize::from(inner.height)) {
        let style = match offer.blocked {
            Some(_) => styles.faint(),
            None => styles.text(),
        };
        let mut spans = vec![
            Span::styled(format!(" {:<2} ", offer.key), styles.muted()),
            Span::styled(offer.label.clone(), style),
        ];
        if let Some(why) = &offer.blocked {
            spans.push(Span::styled(format!(" · {why}"), styles.faint()));
        }
        let mut paragraph = Paragraph::new(Line::from(spans));
        if i == at {
            paragraph = paragraph.style(styles.selected(true));
        }
        paragraph.render(
            Rect {
                y: inner.y + i as u16,
                height: 1,
                ..inner
            },
            buf,
        );
    }
}

fn keys_sheet(styles: &Styles, area: Rect, buf: &mut Buffer) {
    let width = LISTED
        .iter()
        .map(|(k, w)| k.chars().count() + w.len() + 6)
        .max()
        .unwrap_or(40) as u16;
    let rect = boxed(area, width + 2, LISTED.len() as u16 + 3);
    Clear.render(rect, buf);
    let block = Block::bordered()
        .title(" The changes' keys ")
        .border_style(styles.border())
        .style(styles.panel());
    let inner = block.inner(rect);
    block.render(rect, buf);
    let mut lines: Vec<Line> = (LISTED.iter())
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(format!(" {keys:<11}"), styles.key()),
                Span::styled(format!(" {what}"), styles.text()),
            ])
        })
        .collect();
    lines.push(Line::from(Span::styled(" Any key closes", styles.faint())));
    Paragraph::new(lines).render(inner, buf);
}
