//! Drawing the main area from the `Workspace` topic: the selected
//! worktree's tab strip, and its active tab's split tree, each split a
//! ratatui split at its ratio with a one-cell divider, each leaf a header
//! and its pane's view. A zoomed tab shows its selected pane alone. A
//! selected worktree without tabs shows its card: the branch and what it
//! has.

use rampant_keymap::Cmd;
use rampant_model::PaneId;
use rampant_protocol::WorktreeRef;
use rampant_protocol::layout::{Axis, Binding, Node, Window};
use rampant_view::sidebar::{Mark, agent_status};
use rampant_view::workspace::{self, Selection};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::app::App;
use crate::views::Ctx;

/// Where each leaf of `node` goes in `area`, and the dividers between
/// them: a split gives its first child its ratio of the room left by the
/// divider.
pub fn place(
    node: &Node,
    area: Rect,
    leaves: &mut Vec<(PaneId, Rect)>,
    rules: &mut Vec<(Rect, Axis)>,
) {
    match node {
        Node::Leaf { pane, .. } => leaves.push((*pane, area)),
        Node::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => {
            let share = |room: u16| -> u16 {
                let first = u32::from(room) * u32::from(ratio.get()) / 1000;
                (first as u16).clamp(1.min(room), room.saturating_sub(1))
            };
            let (a, rule, b) = match axis {
                Axis::LeftRight if area.width >= 3 => {
                    let room = area.width - 1;
                    let w = share(room);
                    (
                        Rect { width: w, ..area },
                        Rect {
                            x: area.x + w,
                            width: 1,
                            ..area
                        },
                        Rect {
                            x: area.x + w + 1,
                            width: room - w,
                            ..area
                        },
                    )
                }
                Axis::TopBottom if area.height >= 3 => {
                    let room = area.height - 1;
                    let h = share(room);
                    (
                        Rect { height: h, ..area },
                        Rect {
                            y: area.y + h,
                            height: 1,
                            ..area
                        },
                        Rect {
                            y: area.y + h + 1,
                            height: room - h,
                            ..area
                        },
                    )
                }
                // No room to split: the first child takes it all.
                _ => return place(first, area, leaves, rules),
            };
            rules.push((rule, *axis));
            place(first, a, leaves, rules);
            place(second, b, leaves, rules);
        }
    }
}

/// The shown leaves of a window and where each goes, and the dividers
/// between them.
pub type Placed = (Vec<(PaneId, Rect)>, Vec<(Rect, Axis)>);

/// Where each shown leaf of `window` goes in `area`.
pub fn leaves(window: &Window, area: Rect) -> Placed {
    let mut leaves = Vec::new();
    let mut rules = Vec::new();
    if window.zoomed {
        leaves.push((window.selected, area));
    } else {
        place(&window.root, area, &mut leaves, &mut rules);
    }
    (leaves, rules)
}

/// What a click in the tab strip lands on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StripHit {
    Tab(WorktreeRef, rampant_model::WindowId, Vec<PaneId>),
    /// The new tab menu's button.
    New(WorktreeRef),
    /// The worktree's popup shell's chip.
    Popup,
}

/// The popup shell ⌃F p shows over `worktree`, as `terminal.popup_scope`
/// says, while it runs: its name, for the strip's chip.
pub fn popup_chip(ctx: &Ctx, worktree: &WorktreeRef) -> Option<String> {
    let global = (ctx.sync.workspace().and_then(|w| w.config.as_ref())).is_some_and(|c| {
        c.interaction.popup_shell_scope == rampant_model::config::PopupScope::Global
    });
    let row = match global {
        true => ctx.sidebar.global_popup(None),
        false => ctx.sidebar.popup(worktree),
    };
    row.filter(|p| p.is_live()).map(|p| p.name().to_owned())
}

/// Draws the tab strip of `worktree` in the row `area`: its tabs numbered
/// as the keys pick them, the new tab menu's `+`, and the chip of its
/// popup shell while one runs. Where each is goes to
/// [`super::Shell::strip`], for the mouse.
pub fn tab_strip(app: &App, ctx: &Ctx, worktree: &WorktreeRef, area: Rect, buf: &mut Buffer) {
    let styles = ctx.styles;
    let Some(view) = app.workspace_view() else {
        return;
    };
    let label = (ctx.sidebar.worktree(worktree))
        .map_or_else(|| worktree.path.clone(), |(_, w)| w.label.clone());
    let mut spans = vec![
        Span::styled(" ⎇ ", styles.faint()),
        Span::styled(label, styles.muted()),
        Span::styled(" │", styles.faint()),
    ];
    let mut hits = Vec::new();
    let x = |spans: &[Span]| area.x + spans.iter().map(|s| s.width() as u16).sum::<u16>();
    let mut hit = |spans: &[Span], from: u16, what: StripHit| {
        let to = x(spans).min(area.right());
        if from < to {
            hits.push((Rect::new(from, area.y, to - from, 1), what));
        }
    };
    if let Some(layout) = view.layouts.get(worktree) {
        for tab in workspace::tabs(layout, ctx.sidebar, |_| Mark::None) {
            let style = match tab.active {
                true => styles.selected(ctx.focused).patch(styles.strong()),
                false => styles.muted(),
            };
            spans.push(Span::raw(" "));
            let from = x(&spans);
            let attention = match tab.attention {
                Some(rampant_protocol::AttentionRank::NeedsYou) => {
                    Some(Span::styled("!", styles.fg(styles.colors.ask)))
                }
                Some(rampant_protocol::AttentionRank::FinishedUnread) => {
                    Some(Span::styled("•", styles.fg(styles.colors.done)))
                }
                None => None,
            };
            spans.push(Span::styled(
                format!(" {} {} ", tab.number, tab.name),
                style,
            ));
            spans.extend(attention);
            hit(
                &spans,
                from,
                StripHit::Tab(worktree.clone(), tab.id, tab.panes),
            );
        }
    }
    spans.push(Span::raw(" "));
    let from = x(&spans);
    spans.push(Span::styled(" + ", styles.faint()));
    hit(&spans, from, StripHit::New(worktree.clone()));
    if let Some(name) = popup_chip(ctx, worktree) {
        spans.push(Span::raw("  "));
        let from = x(&spans);
        spans.push(Span::styled("●", styles.fg(styles.colors.done)));
        spans.push(Span::styled(format!(" popup · {name} "), styles.muted()));
        hit(&spans, from, StripHit::Popup);
    }
    *app.shell.strip.borrow_mut() = hits;
    Paragraph::new(Line::from(spans)).render(area, buf);
}

/// The new tab menu of `worktree`, as the strip's `+` opens it: a new
/// agent or shell tab, with the keys that make one.
pub fn new_tab_menu(app: &App, worktree: &WorktreeRef) -> super::menu::Menu {
    let keys = |cmd: Cmd| {
        let caps = crate::palette::keycaps(&app.keymap, &app.keymap.bound_to(cmd));
        match caps.first() {
            Some(key) => format!("  {key}"),
            None => String::new(),
        }
    };
    let entry = |label: String, pick| super::menu::Entry {
        label,
        disabled: None,
        pick,
    };
    super::menu::Menu::new(
        "New tab",
        vec![
            entry(
                format!("New agent{}", keys(Cmd::NewAgentTab)),
                super::Pick::NewAgent(worktree.clone()),
            ),
            entry(
                format!("New shell{}", keys(Cmd::NewShellTab)),
                super::Pick::NewShell(worktree.clone()),
            ),
        ],
    )
}

/// A click in the tab strip: a tab selects it or, with the middle button,
/// closes it; `+` opens the new tab menu; the chip shows or hides the
/// popup shell. Returns whether it was in the strip.
pub fn strip_mouse(
    app: &mut App,
    event: &crossterm::event::MouseEvent,
    out: &mut crate::views::Out,
) -> bool {
    use crossterm::event::{MouseButton, MouseEventKind};
    let button = match event.kind {
        MouseEventKind::Down(button) => button,
        _ => return false,
    };
    let at = (event.column, event.row);
    let hit = (app.shell.strip.borrow().iter())
        .find(|(r, _)| r.contains(ratatui::layout::Position::new(at.0, at.1)))
        .map(|(_, hit)| hit.clone());
    let Some(hit) = hit else {
        return false;
    };
    match (hit, button) {
        (StripHit::Tab(worktree, window, _), MouseButton::Left) => {
            app.layout(rampant_protocol::layout::LayoutAction::SelectTab {
                target: workspace::target(&worktree),
                window,
            });
            app.focus = crate::app::Focus::Main;
        }
        (StripHit::Tab(worktree, window, _), MouseButton::Middle) => app.pick(
            super::Pick::CloseTab(worktree, window),
            std::time::Instant::now(),
            out,
        ),
        (StripHit::New(worktree), MouseButton::Left) => {
            let menu = new_tab_menu(app, &worktree);
            out.ui(crate::views::Ui::Overlay(Box::new(menu)));
        }
        (StripHit::Popup, MouseButton::Left) => out.ui(crate::views::Ui::Command(Cmd::TogglePopup)),
        _ => {}
    }
    true
}

/// The header of a pane showing `binding`: its status and its view's
/// title.
pub fn header(
    ctx: &Ctx,
    binding: &Binding,
    title: String,
    selected: bool,
    area: Rect,
    buf: &mut Buffer,
) {
    let styles = ctx.styles;
    let mut spans = vec![Span::raw(" ")];
    match Selection::from(binding) {
        Selection::Agent(id) => {
            let row = ctx.sidebar.agent(id);
            let (glyph, tone) = agent_status(row);
            let now_ms = rampant_view::sidebar::now_ms();
            spans.push(Span::styled(
                crate::sidebar::render_glyph(glyph, now_ms),
                crate::sidebar::render_tone(styles, tone),
            ));
            spans.push(Span::raw(" "));
            let style = if selected {
                styles.strong()
            } else {
                styles.muted()
            };
            spans.push(Span::styled(title, style));
            if let Some(model) = row.and_then(|r| r.model.clone()) {
                spans.push(Span::styled(format!("  {model}"), styles.faint()));
            }
            if let Some(limit) = row.and_then(|r| {
                rampant_view::sidebar::limit::Limit::of(r.effective.as_ref(), r.usage_limit)
            }) {
                spans.push(Span::styled(
                    format!("  {}", limit.label(now_ms)),
                    styles.fg(styles.colors.wait),
                ));
            }
        }
        Selection::Terminal(_) => {
            spans.push(Span::styled("$ ", styles.muted()));
            let style = if selected {
                styles.strong()
            } else {
                styles.muted()
            };
            spans.push(Span::styled(title, style));
        }
    }
    let style = if selected && ctx.focused {
        styles.selected(true)
    } else {
        ratatui::style::Style::new()
    };
    buf.set_style(area, style);
    Paragraph::new(Line::from(spans))
        .style(style)
        .render(area, buf);
}

/// Draws the shown tab's panes in `area`; returns where the cursor goes,
/// if the selected pane shows one.
pub fn panes(
    app: &App,
    ctx: &Ctx,
    window: &Window,
    area: Rect,
    buf: &mut Buffer,
) -> Option<(u16, u16)> {
    let styles = ctx.styles;
    let (leaves, rules) = leaves(window, area);
    for (rule, axis) in rules {
        let symbol = match axis {
            Axis::LeftRight => "│",
            Axis::TopBottom => "─",
        };
        for y in rule.top()..rule.bottom() {
            for x in rule.left()..rule.right() {
                buf[(x, y)].set_symbol(symbol).set_style(styles.border());
            }
        }
    }
    let mut cursor = None;
    for (pane, rect) in leaves {
        let Some(binding) = window.root.binding(pane) else {
            continue;
        };
        let selected = pane == window.selected;
        let shows = Selection::from(binding);
        let focused = ctx.focused && selected;
        let pane_ctx = Ctx { focused, ..*ctx };
        let [head, body] = split_head(rect);
        match app.panes.get(shows) {
            Some(view) => {
                let title = (window.root.pane_name(pane).map(str::to_owned))
                    .unwrap_or_else(|| view.title(&pane_ctx));
                header(&pane_ctx, binding, title, selected, head, buf);
                view.render(&pane_ctx, body, buf);
                if focused {
                    cursor = view.cursor(&pane_ctx, body);
                }
            }
            None => header(&pane_ctx, binding, String::new(), selected, head, buf),
        }
    }
    cursor
}

fn split_head(rect: Rect) -> [Rect; 2] {
    let head = Rect {
        height: 1.min(rect.height),
        ..rect
    };
    let body = Rect {
        y: rect.y + head.height,
        height: rect.height - head.height,
        ..rect
    };
    [head, body]
}

/// A selected worktree with no tab: its branch and what it has, and how
/// to open something in it.
pub fn worktree_card(
    ctx: &Ctx,
    worktree: &WorktreeRef,
    recent: Option<&super::recent::Recent>,
    log: Option<super::worktree_log::Said>,
    area: Rect,
    buf: &mut Buffer,
) {
    let styles = ctx.styles;
    let mut lines = vec![Line::default()];
    let fact = |label: &str, value: String| {
        Line::from(vec![
            Span::styled(format!("  {label:<12}"), styles.muted()),
            Span::styled(value, styles.text()),
        ])
    };
    match ctx.sidebar.worktree(worktree) {
        Some((project, group)) => {
            lines.push(Line::from(Span::styled(
                format!("  {} · {}", project.name, group.label),
                styles.strong(),
            )));
            lines.push(Line::default());
            if let Some(base) = &group.base {
                lines.push(fact("Base", base.clone()));
            }
            if let Some(d) = &group.diff {
                lines.push(fact(
                    "Branch",
                    format!(
                        "{} · +{} −{}",
                        rampant_view::fmt::plural(d.files as usize, "file", "files"),
                        d.added,
                        d.deleted
                    ),
                ));
            }
            if group.commits > 0 {
                lines.push(fact("Commits", format!("{} only it has", group.commits)));
            }
            if let Some(d) = &group.uncommitted {
                lines.push(fact(
                    "Uncommitted",
                    format!(
                        "{} · +{} −{}",
                        rampant_view::fmt::plural(d.files as usize, "file", "files"),
                        d.added,
                        d.deleted
                    ),
                ));
            }
            if let Some(pr) = &group.pr {
                lines.push(fact(
                    "Pull request",
                    format!("#{} {:?}", pr.number, pr.state),
                ));
            }
            if let Some(summary) =
                rampant_view::sidebar::upstream::summary(group, rampant_view::sidebar::now_ms())
            {
                lines.push(fact("Upstream", summary));
            }
            lines.push(fact("Folder", group.path.clone()));
            if !group.signals.is_empty() {
                lines.push(Line::default());
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  ⚑ {} ", crate::worktree::flags_title(group.signals.len())),
                        styles.fg(styles.colors.fail),
                    ),
                    Span::styled("· merging it needs your confirmation", styles.muted()),
                ]));
                for s in group.signals.iter().take(crate::worktree::FLAGS_LISTED) {
                    lines.push(Line::from(Span::styled(
                        format!("  {}", s.describe()),
                        styles.text(),
                    )));
                }
                if group.signals.len() > crate::worktree::FLAGS_LISTED {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "  +{} more: rampant ctl worktree signals",
                            group.signals.len() - crate::worktree::FLAGS_LISTED
                        ),
                        styles.faint(),
                    )));
                }
            }
        }
        None => lines.push(fact("Folder", worktree.path.clone())),
    }
    if let Some(log) = log {
        super::worktree_log::lines(styles, log, &mut lines);
    }
    if let Some(recent) = recent {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled("  Past sessions", styles.muted())));
        let now = rampant_view::sidebar::now_ms();
        for hit in &recent.hits {
            let title = match hit.title.trim() {
                "" => rampant_model::UNTITLED.to_owned(),
                t => t.lines().next().unwrap_or_default().to_owned(),
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<8}", hit.harness.display_name()),
                    styles.faint(),
                ),
                Span::styled(title, styles.text()),
                Span::styled(
                    format!("  {}", crate::pickers::project::ago(now, hit.last_ms)),
                    styles.faint(),
                ),
            ]));
        }
        let more = if recent.more {
            "More, and continuing one: "
        } else {
            "Continuing one: "
        };
        lines.push(Line::from(Span::styled(
            format!("  {more}the worktree's menu, Past sessions"),
            styles.faint(),
        )));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "  No tabs open here.",
        styles.muted(),
    )));
    for (cmd, what) in [
        (Cmd::NewAgentTab, "new agent tab"),
        (Cmd::NewShellTab, "new shell tab"),
    ] {
        if let Some(key) = ctx.keymap.shortcut(cmd) {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(format!(" {key} "), styles.key()),
                Span::styled(format!("  {what}"), styles.text()),
            ]));
        }
    }
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .render(area, buf);
}
