//! The mouse on a terminal pane, as the desktop's terminal takes it
//! (`rampant-terminal-view`'s pointer):
//!
//! A button press picks who gets the whole gesture, through its release:
//!
//! 1. Ctrl on a link, an OSC 8 one, a plain URL or a file reference
//!    ([`super::links`]), opens it on release over the same link, even
//!    when the program asked for mouse reports.
//! 2. When the program asked for mouse reports and the pane shows the live
//!    screen, the program gets presses, releases and motion as cells, for
//!    the shim to encode. Shift or Alt keeps the gesture local (where the
//!    TUI's own terminal passes it on at all).
//! 3. Otherwise the left button selects: drag for cells, double-click for
//!    words, triple-click for lines, Shift-click extends. Dragging past the
//!    top or bottom edge scrolls. With `terminal.copy_on_select` on, the
//!    release copies a selection that isn't empty, which stays selected
//!    for `terminal-add-to-chat`. A right click copies the selection, or
//!    the link under it.
//!
//! The wheel goes to the program when it takes input, the pane is live, no
//! selection is being dragged, neither Shift nor Alt is held, and the
//! program asked for mouse reports or, on the alternate screen, for
//! alternate scroll (the shim sends it arrow keys). Otherwise it scrolls
//! through the primary screen's history.
//!
//! [`route`] gives the window's mouse events to the pane under them, or
//! the one whose gesture they go on, and focuses a pane clicked; a wheel
//! no pane takes is ↑ and ↓ ([`wheel_key`]), as the terminal's alternate
//! scroll sent them before the TUI asked for the mouse.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rampant_shim_protocol::{Button, InputEvent, Modes, Mods, MouseKind};
use rampant_terminal_model::links::Link;
use rampant_terminal_model::selection::{Mode, Point, Selection};
use rampant_terminal_model::viewport::Position;
use ratatui::layout::Rect;

use super::TerminalView;
use super::links::{self, Place};
use crate::app::{App, Focus};
use crate::views::{Ctx, Home, Out};

/// Two presses closer than this, on the same cell, are a double click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
/// Lines a wheel notch scrolls through history.
const LINES_PER_NOTCH: i64 = 3;

#[derive(Debug, Default)]
enum Gesture {
    #[default]
    None,
    /// The program gets this button's motion and release.
    Report {
        button: Button,
        cell: (u16, u16),
    },
    Select,
    /// Ctrl pressed on this link.
    Link(Link),
}

/// What the pane keeps of the mouse between events.
#[derive(Debug, Default)]
pub struct Pointer {
    /// Where the grid was last drawn.
    pub area: Cell<Option<Rect>>,
    gesture: Gesture,
    /// The last press of the left button: when, on which cell, and how
    /// many presses in a row it was.
    click: Option<(Instant, (u16, u16), u8)>,
    /// The last cell buttonless motion was reported in.
    motion_cell: Option<(u16, u16)>,
    /// The boundary a cell selection started from.
    anchor: Option<Point>,
}

/// A cell under the pointer, clamped to the grid.
#[derive(Clone, Copy, Debug)]
struct Hit {
    col: usize,
    row: usize,
}

impl Hit {
    fn cell(self) -> (u16, u16) {
        (self.col as u16, self.row as u16)
    }
}

fn button(b: MouseButton) -> Button {
    match b {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
    }
}

fn mods(m: KeyModifiers) -> Mods {
    let mut bits = 0;
    for (key, bit) in [
        (KeyModifiers::SHIFT, Mods::SHIFT),
        (KeyModifiers::ALT, Mods::ALT),
        (KeyModifiers::CONTROL, Mods::CTRL),
    ] {
        if m.contains(key) {
            bits |= bit;
        }
    }
    Mods(bits)
}

/// Shift or Alt: the user wants the gesture, not the program.
fn local_override(m: KeyModifiers) -> bool {
    m.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// To the program: both axes as mouse reports, or only vertical steps
    /// for alternate scroll, which the shim sends as arrow keys.
    Program {
        horizontal: bool,
    },
    History,
}

/// Where the wheel goes, given whether the program may have it (`open`)
/// and its `modes` on the screen shown.
fn wheel_route(open: bool, modes: Option<Modes>, alt_screen: bool) -> Route {
    match modes {
        Some(m) if open && m.intersects(Modes::MOUSE_ANY) => Route::Program { horizontal: true },
        Some(m) if open && alt_screen && m.contains(Modes::ALTERNATE_SCROLL) => {
            Route::Program { horizontal: false }
        }
        _ => Route::History,
    }
}

impl TerminalView {
    /// Whether the program takes input now.
    fn takes_input(&self) -> bool {
        self.screen.is_some() && !self.ended() && !self.gone
    }

    fn is_live(&self) -> bool {
        self.scroll.position == Position::Live
    }

    /// The program's modes, when it gets mouse reports.
    fn reporting(&self) -> Option<Modes> {
        let modes = self.screen.as_ref()?.modes?;
        (self.takes_input() && self.is_live() && modes.intersects(Modes::MOUSE_ANY))
            .then_some(modes)
    }

    /// The cell at `(x, y)` of the window, clamped to the grid; `None`
    /// outside the pane unless `clamp`.
    fn hit(&self, x: u16, y: u16, clamp: bool) -> Option<Hit> {
        let area = self.pointer.area.get()?;
        let screen = self.screen.as_ref()?;
        let inside =
            (area.left()..area.right()).contains(&x) && (area.top()..area.bottom()).contains(&y);
        if !inside && !clamp {
            return None;
        }
        let cols = usize::from(screen.size.0).min(usize::from(area.width));
        let rows = screen.rows.len().min(usize::from(area.height));
        if cols == 0 || rows == 0 {
            return None;
        }
        Some(Hit {
            col: usize::from(x.saturating_sub(area.x)).min(cols - 1),
            row: usize::from(y.saturating_sub(area.y)).min(rows - 1),
        })
    }

    /// The link that opens at `hit`, and where it goes.
    fn link_under(&self, ctx: &Ctx, hit: Hit) -> Option<(Link, links::Route)> {
        let screen = self.screen.as_ref()?;
        let line = self.scroll.line(screen, hit.row)?;
        let place = Place::of(ctx.sidebar, self.id, self.server.is_some());
        links::at(screen, &self.scroll, line, hit.col, &place)
    }

    fn report(&mut self, button: Button, kind: MouseKind, cell: (u16, u16), m: KeyModifiers) {
        self.send(InputEvent::Mouse {
            col: cell.0,
            row: cell.1,
            button,
            kind,
            mods: mods(m),
        });
    }

    /// Ends a gesture without its release, releasing a button reported to
    /// the program so that it isn't left held.
    fn cancel_pointer(&mut self) {
        if let Gesture::Report { button, cell } = self.pointer.gesture
            && self.reporting().is_some()
        {
            self.report(button, MouseKind::Release, cell, KeyModifiers::NONE);
        }
        self.pointer.gesture = Gesture::None;
        self.pointer.motion_cell = None;
    }

    /// Takes `event` if it is over the pane or goes on its gesture.
    pub(super) fn on_mouse(&mut self, ctx: &Ctx, event: &MouseEvent, out: &mut Out) -> bool {
        let (x, y, m) = (event.column, event.row, event.modifiers);
        match event.kind {
            MouseEventKind::Down(b) => {
                let Some(hit) = self.hit(x, y, false) else {
                    return false;
                };
                self.press(ctx, b, hit, m, out);
                true
            }
            MouseEventKind::Drag(b) => {
                if matches!(self.pointer.gesture, Gesture::None) {
                    return false;
                }
                self.drag(b, x, y, m);
                true
            }
            MouseEventKind::Up(b) => {
                if matches!(self.pointer.gesture, Gesture::None) {
                    return false;
                }
                self.release(ctx, b, x, y, m, out);
                true
            }
            MouseEventKind::Moved => {
                let Some(hit) = self.hit(x, y, false) else {
                    return false;
                };
                if local_override(m) || !matches!(self.pointer.gesture, Gesture::None) {
                    return false;
                }
                if !self
                    .reporting()
                    .is_some_and(|m| m.contains(Modes::MOUSE_MOTION))
                {
                    return false;
                }
                if self.pointer.motion_cell != Some(hit.cell()) {
                    self.pointer.motion_cell = Some(hit.cell());
                    self.report(Button::None, MouseKind::Motion, hit.cell(), m);
                }
                true
            }
            MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                let Some(hit) = self.hit(x, y, false) else {
                    return false;
                };
                self.wheel(event.kind, hit, x, y, m);
                true
            }
        }
    }

    fn press(&mut self, ctx: &Ctx, b: MouseButton, hit: Hit, m: KeyModifiers, out: &mut Out) {
        // One gesture at a time: a press means the last one's release was
        // lost (say, to another window).
        if !matches!(self.pointer.gesture, Gesture::None) {
            self.cancel_pointer();
        }
        let ctrl = m.contains(KeyModifiers::CONTROL);
        if ctrl
            && b == MouseButton::Left
            && let Some((link, _)) = self.link_under(ctx, hit)
        {
            self.pointer.gesture = Gesture::Link(link);
            return;
        }
        if b == MouseButton::Right && (self.reporting().is_none() || ctrl || local_override(m)) {
            if let Some(selection) = self.selection.clone().filter(|s| !s.is_empty()) {
                self.copy_text(selection, out);
            } else if let Some((link, _)) = self.link_under(ctx, hit) {
                let text = link.target.shown();
                out.message(crate::status::Tone::Plain, format!("Copied {text}"));
                out.effect(crate::app::Effect::Copy(text));
            }
            return;
        }
        if self.reporting().is_some() && !local_override(m) {
            self.selection = None;
            let button = button(b);
            self.pointer.gesture = Gesture::Report {
                button,
                cell: hit.cell(),
            };
            self.report(button, MouseKind::Press, hit.cell(), m);
            return;
        }
        if b != MouseButton::Left {
            return;
        }
        let Some(screen) = &self.screen else {
            return;
        };
        let Some(line) = self.scroll.line(screen, hit.row) else {
            return;
        };
        let now = ctx.now;
        let count = match self.pointer.click {
            Some((at, cell, n)) if cell == hit.cell() && now.duration_since(at) < MULTI_CLICK => {
                n % 3 + 1
            }
            _ => 1,
        };
        self.pointer.click = Some((now, hit.cell(), count));
        let mode = match count {
            1 => Mode::Cells,
            2 => Mode::Words,
            _ => Mode::Lines,
        };
        let cols = usize::from(screen.size.0);
        let at = Point { line, col: hit.col };
        let scroll = &self.scroll;
        let rows = |l| scroll.row(screen, l).map(|(row, _)| row);
        self.copy = None;
        match &mut self.selection {
            // Shift-click goes on with the selection there.
            Some(selection)
                if m.contains(KeyModifiers::SHIFT)
                    && mode == Mode::Cells
                    && !selection.is_empty()
                    && scroll.exists(screen, selection.end.line)
                    && selection.start.line.same_screen(line) =>
            {
                let past = if self.pointer.anchor.is_none_or(|a| at >= a) {
                    Point {
                        col: hit.col + 1,
                        ..at
                    }
                } else {
                    at
                };
                selection.extend(past, hit.col, cols, rows);
            }
            _ => {
                self.selection = Some(Selection::new(mode, at, hit.col, cols, rows));
                self.pointer.anchor = Some(at);
            }
        }
        self.pointer.gesture = Gesture::Select;
    }

    fn drag(&mut self, b: MouseButton, x: u16, y: u16, m: KeyModifiers) {
        match &self.pointer.gesture {
            Gesture::Report { button, cell } => {
                let (button, cell) = (*button, *cell);
                let drag = Modes::MOUSE_DRAG | Modes::MOUSE_MOTION;
                if let (Some(modes), Some(hit)) = (self.reporting(), self.hit(x, y, true))
                    && modes.intersects(drag)
                    && hit.cell() != cell
                {
                    self.pointer.gesture = Gesture::Report {
                        button,
                        cell: hit.cell(),
                    };
                    self.report(button, MouseKind::Motion, hit.cell(), m);
                }
            }
            Gesture::Select if b == MouseButton::Left => {
                // Past an edge, it scrolls a line a move.
                if let Some(area) = self.pointer.area.get() {
                    if y < area.top() {
                        self.scroll_by(1);
                    } else if y >= area.bottom() {
                        self.scroll_by(-1);
                    }
                    self.request_rows();
                }
                self.extend_selection(x, y);
            }
            Gesture::Select | Gesture::Link(_) | Gesture::None => {}
        }
    }

    fn release(
        &mut self,
        ctx: &Ctx,
        b: MouseButton,
        x: u16,
        y: u16,
        m: KeyModifiers,
        out: &mut Out,
    ) {
        // Only the button that started a local gesture ends it.
        if matches!(self.pointer.gesture, Gesture::Select | Gesture::Link(_))
            && b != MouseButton::Left
        {
            return;
        }
        match std::mem::take(&mut self.pointer.gesture) {
            Gesture::None => {}
            Gesture::Report { button: was, cell } => {
                if button(b) != was {
                    self.pointer.gesture = Gesture::Report { button: was, cell };
                    return;
                }
                let cell = self.hit(x, y, true).map_or(cell, Hit::cell);
                self.report(was, MouseKind::Release, cell, m);
            }
            Gesture::Select => match &self.selection {
                Some(s) if s.is_empty() => self.selection = None,
                Some(s) if copy_on_select(ctx) => self.copy_text(s.clone(), out),
                Some(_) | None => {}
            },
            Gesture::Link(link) => {
                let over = self
                    .hit(x, y, false)
                    .and_then(|hit| self.link_under(ctx, hit));
                if let Some((found, route)) = over
                    && found == link
                {
                    route.open(out);
                }
            }
        }
    }

    fn wheel(&mut self, kind: MouseEventKind, hit: Hit, x: u16, y: u16, m: KeyModifiers) {
        let local =
            !self.is_live() || matches!(self.pointer.gesture, Gesture::Select) || local_override(m);
        let route = match &self.screen {
            Some(screen) => wheel_route(
                self.takes_input() && !local,
                screen.modes,
                screen.alt_screen,
            ),
            None => Route::History,
        };
        match route {
            Route::Program { horizontal } => {
                let button = match kind {
                    MouseEventKind::ScrollUp => Button::WheelUp,
                    MouseEventKind::ScrollDown => Button::WheelDown,
                    MouseEventKind::ScrollLeft if horizontal => Button::WheelLeft,
                    MouseEventKind::ScrollRight if horizontal => Button::WheelRight,
                    _ => return,
                };
                self.report(button, MouseKind::Press, hit.cell(), m);
            }
            Route::History => {
                let lines = match kind {
                    MouseEventKind::ScrollUp => LINES_PER_NOTCH,
                    MouseEventKind::ScrollDown => -LINES_PER_NOTCH,
                    _ => return,
                };
                self.scroll_by(lines);
                self.request_rows();
                if matches!(self.pointer.gesture, Gesture::Select) {
                    self.extend_selection(x, y);
                }
            }
        }
    }

    /// Extends the selection being dragged to the cell at `(x, y)`.
    fn extend_selection(&mut self, x: u16, y: u16) {
        let Some(hit) = self.hit(x, y, true) else {
            return;
        };
        let Some(screen) = &self.screen else {
            return;
        };
        let Some(line) = self.scroll.line(screen, hit.row) else {
            return;
        };
        let cols = usize::from(screen.size.0);
        let scroll = &self.scroll;
        let rows = |l| scroll.row(screen, l).map(|(row, _)| row);
        let at = Point { line, col: hit.col };
        // A cell selection takes the cell under the pointer, on either side
        // of where it began.
        let at = match self.pointer.anchor {
            Some(anchor) if at >= anchor => Point {
                col: hit.col + 1,
                ..at
            },
            _ => at,
        };
        if let Some(selection) = &mut self.selection {
            selection.extend(at, hit.col, cols, rows);
        }
    }
}

/// Whether a finished selection is copied (`terminal.copy_on_select`).
fn copy_on_select(ctx: &Ctx) -> bool {
    (ctx.sync.workspace().and_then(|w| w.config.as_ref())).is_none_or(|c| c.copy_on_select)
}

/// Gives `event` to the pane under it, or the one whose gesture it goes
/// on, and focuses a pane pressed. Returns whether one took it.
pub fn route(app: &mut App, event: &MouseEvent, now: Instant, out: &mut Out) -> bool {
    if app.prefix.card_open() {
        return false;
    }
    if let Some(mut overlay) = app.overlay.take() {
        let took = overlay.mouse(&app.ctx(true, now), event, out);
        app.overlay = Some(overlay);
        return took;
    }
    if crate::shell::layout::strip_mouse(app, event, out) {
        return true;
    }
    let pressed = matches!(event.kind, MouseEventKind::Down(_));
    let main_focused = app.focus == Focus::Main;
    let focused_pane = app.focused_pane();
    match (app.shown_window(), app.selected_worktree()) {
        (Some((_, window)), _) => {
            let zoomed = (window.zoomed)
                .then(|| window.root.binding(window.selected))
                .flatten()
                .map(rampant_view::workspace::Selection::from);
            let mut panes = std::mem::take(&mut app.panes);
            let mut took = None;
            for (shows, view) in panes.iter_mut() {
                if zoomed.is_some_and(|z| z != shows) {
                    continue;
                }
                let ctx = app.ctx(main_focused && focused_pane == Some(shows), now);
                if view.mouse(&ctx, event, out) {
                    took = Some(shows);
                    break;
                }
            }
            app.panes = panes;
            let Some(shows) = took else {
                return false;
            };
            if pressed {
                if focused_pane == Some(shows) {
                    app.focus = Focus::Main;
                } else {
                    app.show(shows, out);
                }
            }
            true
        }
        (None, Some(_)) if !app.shell.loose => false,
        _ => {
            let mut main = std::mem::replace(&mut app.main, Box::new(Home));
            let ctx = app.ctx(main_focused && focused_pane.is_none(), now);
            let took = main.mouse(&ctx, event, out);
            app.main = main;
            if took && pressed {
                app.focus = Focus::Main;
            }
            took
        }
    }
}

/// The key a wheel no pane takes is: ↑ or ↓.
pub fn wheel_key(event: &MouseEvent) -> Option<KeyEvent> {
    let code = match event.kind {
        MouseEventKind::ScrollUp => KeyCode::Up,
        MouseEventKind::ScrollDown => KeyCode::Down,
        _ => return None,
    };
    Some(KeyEvent::new(code, KeyModifiers::NONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_goes_to_programs_that_take_it() {
        let reports = Some(Modes(Modes::MOUSE_CLICK));
        let alt = Some(Modes(Modes::ALTERNATE_SCROLL));
        assert_eq!(
            wheel_route(true, reports, false),
            Route::Program { horizontal: true }
        );
        assert_eq!(wheel_route(false, reports, false), Route::History);
        assert_eq!(
            wheel_route(true, alt, true),
            Route::Program { horizontal: false }
        );
        assert_eq!(wheel_route(true, alt, false), Route::History);
        assert_eq!(wheel_route(true, None, true), Route::History);
    }
}
