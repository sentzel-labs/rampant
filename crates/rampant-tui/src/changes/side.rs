//! The changes panel beside the main area, as the desktop app shows it:
//! a line between them, the panel taking [`SHARE`] of the room until the
//! resize keys move the line while it has the keys, the share kept under
//! the `display` blob's `changes_panel_share` as the GUI keeps it.
//! Maximised, it covers the tabs and has the keys.
//!
//! It follows the worktree in view: what the main area shows, or the
//! sidebar's selection. Another worktree's changes arrive held back
//! ([`ChangesView::arriving`]) so its parts show together.

use rampant_keymap::Cmd;
use rampant_protocol::layout::Direction;
use rampant_protocol::{Action, FetchId, FetchReq, WorktreeRef};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};

use super::ChangesView;
use crate::app::{App, Focus};
use crate::sidebar::Item;
use crate::views::{Ctx, Out, View};

/// The panel's share of the room until its line is moved.
const SHARE: f32 = 0.45;
/// The least either side keeps, in columns.
const LEAST: u16 = 30;
/// How far the resize keys move the line, in thousandths of the room.
const STEP: i32 = 50;
/// The key of the `display` blob the chosen share is kept under.
const SHARE_KEY: &str = "changes_panel_share";

/// The panel beside the main area.
pub struct Side {
    pub view: ChangesView,
    /// Over the tabs rather than beside them.
    pub max: bool,
    /// It has the keys while the main area does.
    pub keys: bool,
    /// The worktree it follows, as last seen in view: the panel itself
    /// may be pointed elsewhere by a chat's link.
    followed: Option<WorktreeRef>,
}

/// Whether the panel takes the main area's keys.
pub fn has_keys(app: &App) -> bool {
    app.focus == Focus::Main && (app.changes.as_ref()).is_some_and(|s| s.keys || s.max)
}

/// The worktree in view, and the agent there whose comments it gets.
fn in_view(app: &App) -> (Option<WorktreeRef>, Option<rampant_model::SessionId>) {
    let item = app.here();
    let worktree = crate::terminal::worktree_of(item.as_ref(), &app.sidebar.model);
    let agent = match item {
        Some(Item::Session(id)) => Some(id),
        _ => None,
    };
    (worktree, agent)
}

/// Shows the panel on the worktree in view and gives it the keys, or
/// hides it.
pub fn toggle(app: &mut App, out: &mut Out) {
    if app.changes.is_some() {
        return close(app, out);
    }
    let (Some(worktree), agent) = in_view(app) else {
        out.message(
            crate::status::Tone::Plain,
            "Choose a worktree or an agent in one first",
        );
        return;
    };
    let mut view = ChangesView::new(worktree.clone(), agent, None);
    view.side = true;
    let now = std::time::Instant::now();
    view.opened(&app.ctx(true, now), out);
    app.changes = Some(Side {
        view,
        max: false,
        keys: true,
        followed: Some(worktree),
    });
    app.focus = Focus::Main;
}

/// Hides the panel; the keys go back to the main area.
pub fn close(app: &mut App, out: &mut Out) {
    if let Some(mut side) = app.changes.take() {
        let now = std::time::Instant::now();
        side.view.closed(&app.ctx(false, now), out);
    }
}

/// Puts the panel over the tabs, opening it first, or back beside them.
pub fn maximise(app: &mut App, out: &mut Out) {
    if app.changes.is_none() {
        toggle(app, out);
    }
    if let Some(side) = &mut app.changes {
        side.max = !side.max;
        // What had the keys is covered.
        side.keys |= side.max;
        app.focus = Focus::Main;
    }
}

/// Points the panel at the worktree in view when that changes; the
/// sidebar taking the keys takes them from the panel.
pub fn follow(app: &mut App, out: &mut Out) {
    if app.focus == Focus::Sidebar
        && let Some(side) = &mut app.changes
    {
        side.keys = false;
    }
    let (worktree, agent) = in_view(app);
    let Some(side) = &app.changes else {
        return;
    };
    let Some(worktree) = worktree.filter(|w| side.followed.as_ref() != Some(w)) else {
        return;
    };
    let mut side = app.changes.take().expect("checked");
    let now = std::time::Instant::now();
    let focused = app.focus == Focus::Main && side.keys;
    side.view.closed(&app.ctx(focused, now), out);
    let mut view = ChangesView::new(worktree.clone(), agent, None);
    view.side = true;
    view.carry(&side.view);
    view.arriving();
    view.opened(&app.ctx(focused, now), out);
    side.view = view;
    side.followed = Some(worktree);
    app.changes = Some(side);
}

/// Runs `cmd` where it is the panel's rather than the main area's: the
/// line moved by the resize keys, the panel closed as a pane is, the keys
/// moved to it and from it. Returns whether it did.
pub fn command(app: &mut App, cmd: Cmd, out: &mut Out) -> bool {
    let Some(side) = &app.changes else {
        return false;
    };
    let (max, keys) = (side.max, has_keys(app));
    let set_keys = |app: &mut App, keys: bool| {
        if let Some(side) = &mut app.changes {
            side.keys = keys;
        }
    };
    match cmd {
        Cmd::Resize(dir @ (Direction::Left | Direction::Right)) if keys && !max => {
            resize(app, dir, out);
            true
        }
        Cmd::ClosePane if keys => {
            close(app, out);
            true
        }
        Cmd::Focus(Direction::Left) if keys && !max => {
            set_keys(app, false);
            true
        }
        Cmd::Focus(Direction::Right) if !keys && app.focus == Focus::Main && !max => {
            // Only past the rightmost pane.
            let rightmost = app.shown_window().is_none_or(|(_, window)| {
                window
                    .root
                    .neighbour(window.selected, Direction::Right)
                    .is_none()
            });
            if rightmost {
                set_keys(app, true);
            }
            rightmost
        }
        _ => false,
    }
}

/// The share of the room the panel has, in thousandths.
fn share(app: &App) -> u16 {
    let blob = app.sync.workspace().and_then(|w| w.display.as_deref());
    rampant_view::display_blob::share(blob, SHARE_KEY).unwrap_or((SHARE * 1000.) as u16)
}

/// Moves the line that way, keeping the share chosen.
fn resize(app: &mut App, dir: Direction, out: &mut Out) {
    let delta = match dir {
        Direction::Left => STEP,
        _ => -STEP,
    };
    let share = (i32::from(share(app)) + delta).clamp(150, 850) as u64;
    let blob = app.sync.workspace().and_then(|w| w.display.clone());
    if let Some(display) =
        rampant_view::display_blob::with_number(blob.as_deref(), SHARE_KEY, Some(share))
    {
        out.act(Action::SetDisplayState { display });
    }
}

/// Splits the main area: what the tabs keep, if anything shows them, and
/// the panel's room with the line at its left.
pub fn split(app: &App, area: Rect) -> (Option<Rect>, Option<Rect>) {
    let Some(side) = &app.changes else {
        return (Some(area), None);
    };
    if side.max || area.width < 2 * LEAST + 1 {
        return match side.max || side.keys {
            true => (None, Some(area)),
            false => (Some(area), None),
        };
    }
    let wanted = (u32::from(area.width) * u32::from(share(app)) / 1000) as u16;
    let width = wanted.clamp(LEAST, area.width - LEAST - 1);
    let main = Rect {
        width: area.width - width,
        ..area
    };
    let panel = Rect {
        x: area.x + main.width,
        width,
        ..area
    };
    (Some(main), Some(panel))
}

/// Draws the panel in `area`: the line at its left when it is `beside`
/// the tabs, its title, then the panel. Returns where the cursor goes.
pub fn render(
    app: &App,
    ctx: &Ctx,
    area: Rect,
    beside: bool,
    buf: &mut Buffer,
) -> Option<(u16, u16)> {
    let side = app.changes.as_ref()?;
    let mut area = area;
    if beside {
        Block::new()
            .borders(Borders::LEFT)
            .border_style(ctx.theme.border())
            .render(Rect { width: 1, ..area }, buf);
        area.x += 1;
        area.width -= 1;
    }
    if area.height < 2 {
        return None;
    }
    let title = Rect { height: 1, ..area };
    let pane = Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    };
    let style = match ctx.focused {
        true => ctx.theme.strong(),
        false => ctx.theme.muted(),
    };
    let mut spans = vec![Span::raw(" "), Span::styled(side.view.title(ctx), style)];
    if side.max {
        spans.push(Span::styled("  · maximised", ctx.theme.faint()));
    }
    Paragraph::new(Line::from(spans)).render(title, buf);
    side.view.render(ctx, pane, buf);
    ctx.focused.then(|| side.view.cursor(ctx, pane)).flatten()
}

/// The runtime sent `req` as `id`.
pub fn fetch_sent(app: &mut App, id: FetchId, req: &FetchReq) {
    if let Some(side) = &mut app.changes {
        side.view.fetch_sent(id, req);
    }
}
