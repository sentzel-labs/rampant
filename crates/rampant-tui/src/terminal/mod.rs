//! The terminal pane: a shell run's PTY shim, attached directly with
//! [`Viewer`] (as the desktop's `rampant-terminal-view` attaches), drawn
//! into the main pane or, for the popup shell, over everything.
//!
//! - The viewer reads the shim on its own thread and wakes the loop
//!   through the app's [`Waker`](crate::event::Waker); the view takes the
//!   viewer's updates in [`View::woken`]: the screen, history pages for
//!   the scrollback, find's answers, the shell's bell and clipboard.
//! - The pane's size goes to the shim whenever it is drawn at another, and
//!   its focus as it gains or loses the keyboard, which makes it the
//!   terminal's owner.
//! - Keys no binding takes go to the program ([`keys`]); the prefix key
//!   still reaches the TUI, so ⌃F h gives the keyboard back to the sidebar.
//!   Pasted text goes as a paste, which the shim brackets when the program
//!   asked for it.
//! - ⇧PgUp opens copy mode on the scrollback ([`Copy`]): the keys move a
//!   mark and select, `y` copies (OSC 52 to the TUI's own terminal), Esc
//!   goes back to the live screen. `terminal-select-all` copies it all.
//! - `find` opens the find bar ([`find`]); `terminal-clear` clears.
//! - The mouse reports to a program that asks, else selects, copies and
//!   scrolls ([`mouse`]); Ctrl-click, or `o` in copy mode, opens a link
//!   ([`links`]); `terminal-add-to-chat` gives the selection to a chat
//!   ([`to_chat`]).
//! - A shell that ended says so; ↵ starts a new run of it.
//!
//! [`NewShell`] starts a shell (`new-shell-tab`) or finds the popup shell
//! (`toggle-popup`) and opens it; [`command`] runs configured popups and
//! scripts. A bell or a finished command out of view marks the sidebar's
//! line ([`marks`]).

pub mod colors;
pub mod command;
pub mod find;
pub mod handoff;
pub mod keys;
pub mod links;
pub mod marks;
pub mod mouse;
mod new;
pub mod render;
pub mod to_chat;

use std::cell::Cell;

use rampant_client::terminal::{Status, Viewer, fit};
use rampant_model::{ActionId, RunSeq, TerminalId};
use rampant_protocol::{
    ActResult, Action, Key as RowKey, Row, TerminalLifecycle, TerminalRow, Topic,
};
use rampant_shim_protocol::{Effect as ShimEffect, InputEvent, MAX_INPUT_TEXT, Rgb, Screen};
use rampant_terminal_model::selection::{CopyText, Point, Selection};
use rampant_terminal_model::viewport::{LineId, Position, Scrollback};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

pub use new::{NewShell, worktree_of};

use self::colors::Palette;
use self::find::Find;
use self::render::{Mark, Paint};

/// Copy mode: a mark moved over the rows shown, and a selection from
/// where `v` dropped its anchor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub mark: Point,
    pub anchor: Option<Point>,
}

pub struct TerminalView {
    id: TerminalId,
    /// Shown over everything, as the popup shell is.
    popup: bool,
    /// The run attached to, and its viewer.
    run: Option<RunSeq>,
    viewer: Option<Viewer>,
    screen: Option<Screen>,
    status: Status,
    scroll: Scrollback,
    /// The terminal's row: what rampantd says of it.
    lifecycle: Option<TerminalLifecycle>,
    /// The row is gone: the terminal was closed.
    gone: bool,
    /// The size and focus the viewer was last given.
    sent_size: Cell<Option<(u16, u16)>>,
    sent_focus: Cell<Option<bool>>,
    find: Option<Find>,
    copy: Option<Copy>,
    /// A copy waiting for scrollback rows.
    copying: Option<CopyText>,
    /// Where the copy goes instead of the clipboard, and once read, its
    /// text ([`to_chat`]).
    to_chat: Option<(to_chat::AddTo, Option<String>)>,
    notice: Option<String>,
    /// A reopen or start sent, and not answered yet.
    asked: Option<ActionId>,
    /// The server whose shell it is, attached to over SSH; `None` for
    /// this machine's.
    server: Option<crate::remote::ServerId>,
    /// The mouse's gesture and where the grid is ([`mouse`]).
    pointer: mouse::Pointer,
    /// What the mouse selected.
    selection: Option<Selection>,
    /// What went to the program, for tests, which have no shim.
    #[cfg(test)]
    sent: Vec<InputEvent>,
    /// Files pasted here on their way to the server, whose paths there
    /// are typed once they are.
    sending: Option<crate::remote::files::ToTerminal>,
}

impl TerminalView {
    pub fn new(id: TerminalId) -> Self {
        Self {
            id,
            popup: false,
            run: None,
            viewer: None,
            screen: None,
            status: Status::Connecting,
            scroll: Scrollback::default(),
            lifecycle: None,
            gone: false,
            sent_size: Cell::new(None),
            sent_focus: Cell::new(None),
            find: None,
            copy: None,
            copying: None,
            to_chat: None,
            notice: None,
            asked: None,
            server: None,
            pointer: mouse::Pointer::default(),
            selection: None,
            #[cfg(test)]
            sent: Vec::new(),
            sending: None,
        }
    }

    /// The shell `id` of `server`'s, shown here through
    /// [`OnServer`](crate::remote::OnServer).
    pub fn on_server(id: TerminalId, server: crate::remote::ServerId) -> Self {
        Self {
            server: Some(server),
            ..Self::new(id)
        }
    }

    /// The popup shell `id`, over everything.
    pub fn popup(id: TerminalId) -> Self {
        Self {
            popup: true,
            ..Self::new(id)
        }
    }

    pub fn id(&self) -> TerminalId {
        self.id
    }

    /// The screen as the view has it, for tests.
    pub fn screen(&self) -> Option<&Screen> {
        self.screen.as_ref()
    }

    fn row<'a>(&self, ctx: &'a Ctx) -> Option<&'a TerminalRow> {
        match ctx.sync.index()?.get(&RowKey::Terminal { id: self.id })? {
            Row::Terminal(t) => Some(t),
            _ => None,
        }
    }

    /// Attaches to the run the terminal's row names, if it isn't attached
    /// to it already.
    fn attach(&mut self, ctx: &Ctx) {
        let Some(index) = ctx.sync.index() else {
            return;
        };
        let Some(Row::Terminal(row)) = index.get(&RowKey::Terminal { id: self.id }) else {
            // Before its row comes, a terminal just made isn't gone.
            self.gone = self.run.is_some() || self.lifecycle.is_some();
            return;
        };
        self.gone = false;
        self.lifecycle = Some(row.lifecycle.clone());
        if matches!(row.lifecycle, TerminalLifecycle::Waiting {}) || self.run == Some(row.run) {
            return;
        }
        let waker = ctx.env.waker.clone();
        let wake = move || waker.wake();
        let viewer = match &self.server {
            None => {
                let Some(paths) = ctx.env.paths.clone() else {
                    return;
                };
                Viewer::open(paths, self.id, row.run, wake)
            }
            Some(server) => {
                let Some(info) = ctx.env.hosts.get(server) else {
                    return;
                };
                match info.viewer(self.id, row.run, wake) {
                    Ok(viewer) => viewer,
                    Err(why) => {
                        // Not tried again until the run changes.
                        self.run = Some(row.run);
                        self.status = Status::Failed(
                            rampant_client::terminal::Failure::Unreachable(why.clone()),
                        );
                        self.notice = Some(why);
                        return;
                    }
                }
            }
        };
        let t = &ctx.theme.scheme.terminal;
        let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
        viewer
            .set_theme(
                rgb(t.foreground),
                rgb(t.background),
                rgb(t.cursor),
                Some(t.ansi.map(rgb)),
            )
            .ok();
        self.run = Some(row.run);
        self.viewer = Some(viewer);
        self.screen = None;
        self.status = Status::Connecting;
        self.scroll = Scrollback::default();
        self.copy = None;
        self.copying = None;
        self.to_chat = None;
        self.selection = None;
        self.notice = None;
        self.sent_size.set(None);
        self.sent_focus.set(None);
    }

    fn ended(&self) -> bool {
        matches!(self.status, Status::Exited { .. } | Status::Failed(_))
    }

    /// Takes the viewer's updates.
    fn pump(&mut self, out: &mut Out) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        let mut updates = viewer.take_updates_into(&mut self.screen);
        self.status = updates.status.clone();
        for effect in updates.effects.drain(..) {
            match effect {
                ShimEffect::Bell => out.effect(Effect::Bell),
                ShimEffect::Clipboard(text) => out.effect(Effect::Copy(text)),
                ShimEffect::Notify { title, body } => {
                    let text = [title, body].join(" ");
                    out.message(Tone::Plain, text.trim().to_owned());
                }
            }
        }
        if let Some(refused) = updates.refusals.last() {
            self.notice = Some(format!("The shell refused: {refused}"));
        }
        let Some(screen) = &self.screen else {
            return;
        };
        let pages = std::mem::take(&mut updates.pages);
        self.scroll
            .sync(screen, pages, updates.screen_changed, self.pin());
        if matches!(self.status, Status::Exited { .. }) {
            self.scroll.exited(screen);
        }
        if let (Some(find), Some(found)) = (&mut self.find, updates.found) {
            let bottom = bottom_line(&self.scroll, screen);
            if let Some(m) = find.found(found, bottom) {
                self.scroll.reveal(screen, m.start_line, m.end_line);
            }
        }
        self.continue_copy(out);
        self.request_rows();
    }

    /// The lines a copy waits for, kept over others.
    fn pin(&self) -> Option<std::ops::Range<u64>> {
        self.copying.as_ref().and_then(CopyText::lines_left)
    }

    fn request_rows(&mut self) {
        let (Some(viewer), Some(screen)) = (&self.viewer, &self.screen) else {
            return;
        };
        let must = self.copying.as_ref().and_then(CopyText::lines_left);
        self.scroll
            .request(screen, must, |from, count| viewer.get_rows(from, count));
    }

    /// Sends `event` to the program, back on the live screen.
    fn send(&mut self, event: InputEvent) {
        #[cfg(test)]
        self.sent.push(event.clone());
        let Some(viewer) = &self.viewer else {
            return;
        };
        let events = match viewer.status() {
            Status::Ready(attached) => fit(event, attached.features),
            _ => vec![event],
        };
        for event in events {
            if let Err(e) = viewer.input(event) {
                self.notice = Some(format!("Not sent: {e}"));
                return;
            }
        }
        self.notice = None;
        self.copy = None;
        self.scroll.follow_live();
    }

    /// Starts the shell again once it ended, or starts one that waits.
    fn restart(&mut self, ctx: &Ctx, out: &mut Out) {
        if self.asked.is_some() {
            return;
        }
        let action = if matches!(self.lifecycle, Some(TerminalLifecycle::Waiting {})) {
            Action::StartTerminal { terminal: self.id }
        } else if let Some(run) = self.row(ctx).map(|r| r.run).or(self.run) {
            Action::ReopenTerminal {
                terminal: self.id,
                expected_run: run,
                fallback_to_worktree: true,
            }
        } else {
            return;
        };
        self.asked = Some(out.act(action));
    }

    // Copy mode.

    /// Opens copy mode, the mark at the cursor or the view's top.
    fn open_copy(&mut self) {
        let Some(screen) = &self.screen else {
            return;
        };
        let slot = (self
            .scroll
            .screen_slot(screen, usize::from(screen.cursor.row)))
        .unwrap_or_default();
        let Some(line) = self.scroll.line(screen, slot) else {
            return;
        };
        self.copy = Some(Copy {
            mark: Point {
                line,
                col: usize::from(screen.cursor.col).min(cols(screen).saturating_sub(1)),
            },
            anchor: None,
        });
    }

    /// Moves the mark `down` rows (up when negative) and `right` columns,
    /// scrolling to keep it shown.
    fn move_mark(&mut self, down: i64, right: i64) {
        let (Some(screen), Some(copy)) = (&self.screen, &mut self.copy) else {
            return;
        };
        let width = cols(screen);
        copy.mark.col = (copy.mark.col as i64 + right).clamp(0, width as i64 - 1) as usize;
        for _ in 0..down.unsigned_abs() {
            let next = if down < 0 {
                copy.mark.line.prev()
            } else {
                copy.mark.line.next()
            };
            let Some(next) = next.filter(|l| self.scroll.exists(screen, *l)) else {
                break;
            };
            if slot(&self.scroll, screen, next).is_none() {
                let moved = self.scroll.scroll(screen, if down < 0 { 1 } else { -1 });
                if !moved || slot(&self.scroll, screen, next).is_none() {
                    break;
                }
            }
            copy.mark.line = next;
        }
    }

    /// Scrolls the view `lines` back (forward when negative), the mark
    /// staying in the same slot.
    fn scroll_by(&mut self, lines: i64) {
        let Some(screen) = &self.screen else {
            return;
        };
        let at = self
            .copy
            .as_ref()
            .and_then(|c| slot(&self.scroll, screen, c.mark.line));
        self.scroll.scroll(screen, lines);
        if let (Some(copy), Some(at)) = (&mut self.copy, at)
            && let Some(line) = self.scroll.line(screen, at)
        {
            copy.mark.line = line;
        }
    }

    /// What is selected in copy mode: from the anchor to the mark, both
    /// cells within.
    fn selection(&self) -> Option<Selection> {
        let copy = self.copy.as_ref()?;
        let anchor = copy.anchor?;
        let (start, end) = if anchor <= copy.mark {
            (anchor, copy.mark)
        } else {
            (copy.mark, anchor)
        };
        Some(Selection::between(
            start,
            Point {
                line: end.line,
                col: end.col + 1,
            },
        ))
    }

    /// Copies `selection`, now if the view has its rows, else as they come.
    fn copy_text(&mut self, selection: Selection, out: &mut Out) {
        self.copying = Some(CopyText::new(selection));
        self.continue_copy(out);
        if self.copying.is_some() {
            self.request_rows();
            out.message(Tone::Busy, "Copying…");
        }
    }

    fn continue_copy(&mut self, out: &mut Out) {
        let ended = self.ended();
        let (Some(screen), Some(copying)) = (&self.screen, &mut self.copying) else {
            return;
        };
        copying.skip_gone(self.scroll.oldest(screen));
        let width = cols(screen);
        let rows = |l| self.scroll.row(screen, l).map(|(row, _)| row);
        let done = copying.advance(width, rows);
        if !done && !ended {
            return;
        }
        if !done {
            copying.finish(width, rows);
        }
        let copying = self.copying.take().expect("checked");
        let whole = copying.whole();
        let text = copying.into_text();
        if let Some((_, read)) = &mut self.to_chat {
            if !whole {
                out.message(
                    Tone::Plain,
                    "Older lines left the scrollback: only the last ones were added",
                );
            }
            *read = Some(text);
            return;
        }
        let lines = text.lines().count();
        out.effect(Effect::Copy(text));
        let what = if lines == 1 { "line" } else { "lines" };
        let tone = if whole { Tone::Good } else { Tone::Plain };
        let part = if whole {
            ""
        } else {
            ", all the shell still has"
        };
        out.message(tone, format!("Copied {lines} {what}{part}"));
    }

    /// Takes a command popup's result for the program: as a paste, or as
    /// typed keys; one that ended gets nothing, and the text goes to the
    /// clipboard.
    fn take_handed(&mut self, ctx: &Ctx, out: &mut Out) {
        use rampant_model::config::Paste;
        use rampant_shim_protocol::{Key as ShimKey, KeyKind, Mods};
        for (text, paste) in ctx.env.handoffs.take_for_terminal(self.id) {
            if self.screen.is_none() || self.ended() || self.gone {
                out.effect(Effect::Copy(text));
                out.message(Tone::Plain, "Copied the popup's result");
                continue;
            }
            match paste {
                Paste::Paste => self.send(InputEvent::Paste(text)),
                Paste::Typed => {
                    for c in text.chars() {
                        let (key, text) = match c {
                            '\n' | '\r' => (ShimKey::Enter, None),
                            '\t' => (ShimKey::Tab, None),
                            c => (
                                ShimKey::Char(c.to_lowercase().to_string()),
                                Some(c.to_string()),
                            ),
                        };
                        self.send(InputEvent::Key {
                            key,
                            mods: Mods(0),
                            text,
                            kind: KeyKind::Press,
                            shifted_key: None,
                            base_layout_key: None,
                        });
                    }
                }
            }
        }
    }

    /// Gives the selection read for a chat to it.
    fn give_to_chat(&mut self, ctx: &Ctx, out: &mut Out) {
        if !matches!(self.to_chat, Some((_, Some(_)))) {
            return;
        }
        let Some((to, Some(text))) = self.to_chat.take() else {
            return;
        };
        self.selection = None;
        // The popup gives way to the chat.
        if self.popup {
            out.ui(Ui::Close);
        }
        to_chat::add(ctx, self.id, &text, to, out);
    }

    /// Everything: the scrollback the shim has and the screen.
    fn select_all(&self) -> Option<Selection> {
        let screen = self.screen.as_ref()?;
        let rows = screen.rows.len();
        let (start, end) = if screen.alt_screen {
            (LineId::Alt(0), LineId::Alt(rows.saturating_sub(1) as u16))
        } else {
            let live = screen.history_start + screen.history_len;
            let last = (0..rows)
                .rev()
                .find(|&r| !screen.row_text(r).trim().is_empty())
                .unwrap_or(0);
            (
                LineId::Primary(self.scroll.oldest(screen)),
                LineId::Primary(live + last as u64),
            )
        };
        Some(Selection::between(
            Point {
                line: start,
                col: 0,
            },
            Point {
                line: end,
                col: cols(screen),
            },
        ))
    }

    /// The link under copy mode's mark, and where it goes.
    fn link_at_mark(
        &self,
        ctx: &Ctx,
    ) -> Option<(rampant_terminal_model::links::Link, links::Route)> {
        let (screen, copy) = (self.screen.as_ref()?, self.copy.as_ref()?);
        let place = links::Place::of(ctx.sidebar, self.id, self.server.is_some());
        links::at(screen, &self.scroll, copy.mark.line, copy.mark.col, &place)
    }

    /// A key in copy mode. Returns whether copy mode took it; one it
    /// doesn't closes it and goes to the program.
    fn copy_key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let page = self.screen.as_ref().map_or(1, |s| s.rows.len() as i64);
        let k = |name: &str| is(p, name);
        if k("escape") || k("q") {
            self.copy = None;
            self.scroll.follow_live();
        } else if k("up") || k("k") {
            self.move_mark(-1, 0);
        } else if k("down") || k("j") {
            self.move_mark(1, 0);
        } else if k("left") || k("h") {
            self.move_mark(0, -1);
        } else if k("right") || k("l") {
            self.move_mark(0, 1);
        } else if k("0") || k("home") {
            self.move_mark(0, -(u16::MAX as i64));
        } else if k("$") || k("end") {
            self.move_mark(0, u16::MAX as i64);
        } else if k("pageup") || k("shift-pageup") || k("ctrl-b") {
            self.scroll_by(page);
        } else if k("pagedown") || k("shift-pagedown") {
            self.scroll_by(-page);
        } else if k("ctrl-u") {
            self.scroll_by(page / 2);
        } else if k("ctrl-d") {
            self.scroll_by(-page / 2);
        } else if k("g") {
            self.scroll_by(i64::MAX / 2);
        } else if k("shift-g") {
            self.scroll_by(-(i64::MAX / 2));
        } else if k("v") || k("space") {
            if let Some(copy) = &mut self.copy {
                copy.anchor = match copy.anchor {
                    Some(_) => None,
                    None => Some(copy.mark),
                };
            }
        } else if k("o") {
            match self.link_at_mark(ctx) {
                Some((_, route)) => route.open(out),
                None => out.message(Tone::Plain, "No link under the mark"),
            }
        } else if k("y") || k("enter") {
            let selection = self.selection().or_else(|| {
                // Nothing selected: the mark's line.
                let mark = self.copy.as_ref()?.mark;
                let width = self.screen.as_ref().map_or(0, cols);
                Some(Selection::between(
                    Point { col: 0, ..mark },
                    Point { col: width, ..mark },
                ))
            });
            self.copy = None;
            self.scroll.follow_live();
            if let Some(selection) = selection {
                self.copy_text(selection, out);
            }
        } else {
            self.copy = None;
            return false;
        }
        true
    }

    // Find.

    fn find_key(&mut self, key: &Key) -> bool {
        let p = key.pressed;
        let Some(find) = &mut self.find else {
            return false;
        };
        let stepped = if is(p, "escape") {
            self.find = None;
            return true;
        } else if is(p, "enter") || is(p, "up") {
            find.step(true)
        } else if is(p, "shift-enter") || is(p, "down") {
            find.step(false)
        } else if is(p, "backspace") {
            find.query.pop();
            find.ask(self.viewer.as_ref());
            None
        } else if let Some(text) = &p.typed {
            find.query.push_str(text);
            find.ask(self.viewer.as_ref());
            None
        } else {
            return true;
        };
        if let (Some(m), Some(screen)) = (stepped, &self.screen) {
            self.scroll.reveal(screen, m.start_line, m.end_line);
            self.request_rows();
        }
        true
    }

    /// The line over the pane's last row, if one shows.
    fn bar(&self, ctx: &Ctx) -> Option<Line<'static>> {
        let theme = ctx.theme;
        let hint = |s: &str| Span::styled(s.to_owned(), theme.muted());
        if let Some(find) = &self.find {
            return Some(Line::from(vec![
                Span::styled(" Find ", theme.key()),
                Span::styled(format!(" {}", find.query), theme.strong()),
                Span::styled("▏", theme.accent()),
                Span::styled(format!(" {} ", find.summary()), theme.text()),
                hint(" ↵ older  ⇧↵ newer  Esc closes"),
            ]));
        }
        if let Some(copy) = &self.copy {
            let what = if copy.anchor.is_some() {
                "selecting"
            } else {
                "copy mode"
            };
            let mut spans = vec![Span::styled(format!(" {what} "), theme.key())];
            if let Some((_, route)) = self.link_at_mark(ctx) {
                spans.push(Span::styled(
                    format!("  o {}", route.hint()),
                    theme.accent(),
                ));
            }
            spans.push(hint(
                "  arrows move  v selects  y copies  PgUp/PgDn scroll  Esc back",
            ));
            return Some(Line::from(spans));
        }
        if self.gone {
            return Some(Line::from(hint(" This shell was closed.")));
        }
        if let Some(sending) = &self.sending {
            return Some(Line::from(hint(&format!(" {}", sending.shown()))));
        }
        if let Some(notice) = &self.notice {
            return Some(Line::from(Span::styled(format!(" {notice}"), theme.text())));
        }
        match &self.status {
            Status::Exited { status, signal } => {
                let how = match (status, signal) {
                    (_, Some(s)) => format!("by signal {s}"),
                    (Some(s), None) => format!("with status {s}"),
                    (None, None) => String::new(),
                };
                return Some(Line::from(vec![
                    Span::styled(format!(" The shell exited {how}. "), theme.text()),
                    hint("↵ starts a new one"),
                ]));
            }
            Status::Failed(failure) => {
                return Some(Line::from(vec![
                    Span::styled(format!(" Lost the shell: {failure}. "), theme.text()),
                    hint("↵ starts a new one"),
                ]));
            }
            _ => {}
        }
        if let Some(screen) = &self.screen
            && let Position::At(top) = self.scroll.position
        {
            let back = (screen.history_start + screen.history_len).saturating_sub(top);
            return Some(Line::from(hint(&format!(
                " {back} lines back. ⇧PgDn returns"
            ))));
        }
        None
    }

    /// What the pane says before it has a screen.
    fn waiting_text(&self) -> &'static str {
        if self.gone {
            "This shell was closed."
        } else if matches!(self.lifecycle, Some(TerminalLifecycle::Waiting {})) {
            "The shell waits for its worktree's setup. ↵ starts it now."
        } else if let Some(TerminalLifecycle::Failed { .. }) = &self.lifecycle {
            "The shell didn't start. ↵ tries again."
        } else {
            "Connecting to the shell…"
        }
    }
}

fn cols(screen: &Screen) -> usize {
    usize::from(screen.size.0)
}

/// The slot showing `line`, if the view shows it.
fn slot(scroll: &Scrollback, screen: &Screen, line: LineId) -> Option<usize> {
    (0..screen.rows.len()).find(|&r| scroll.line(screen, r) == Some(line))
}

/// The primary line at the view's bottom.
fn bottom_line(scroll: &Scrollback, screen: &Screen) -> u64 {
    let live = screen.history_start + screen.history_len;
    match scroll.position {
        Position::At(top) => top + screen.rows.len() as u64 - 1,
        Position::Live => live + screen.rows.len() as u64 - 1,
    }
}

impl View for TerminalView {
    fn title(&self, ctx: &Ctx) -> String {
        if self.popup {
            return "Popup shell".into();
        }
        (ctx.sidebar.any_shell(self.id))
            .and_then(|s| {
                (s.foreground.as_ref())
                    .or(s.title.as_ref())
                    .or(s.program.as_ref())
            })
            .cloned()
            .or_else(|| (self.screen.as_ref()).map(|s| s.title.clone()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Shell".into())
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, ctx: &Ctx, _: &mut Out) {
        self.attach(ctx);
    }

    fn changed(&mut self, ctx: &Ctx, topics: &[Topic], _: &mut Out) {
        if topics.contains(&Topic::Index {}) {
            self.attach(ctx);
        }
    }

    fn woken(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Some(done) = self.sending.as_ref().and_then(|s| s.done()) {
            self.sending = None;
            match done {
                Ok(typed) => self.send(InputEvent::Paste(typed)),
                Err(why) => self.notice = Some(why),
            }
        }
        self.pump(out);
        self.give_to_chat(ctx, out);
        self.take_handed(ctx, out);
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        if let ActResult::Rejected { reason } = result {
            out.message(Tone::Bad, format!("The shell didn't start: {reason:?}"));
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.pointer.area.set(Some(area).filter(|a| !a.is_empty()));
        if area.is_empty() {
            return;
        }
        if let Some(viewer) = &self.viewer {
            let size = (area.width, area.height);
            if self.sent_size.get() != Some(size) {
                viewer.resize(size.0, size.1, 0, 0).ok();
                self.sent_size.set(Some(size));
            }
            if self.sent_focus.get() != Some(ctx.focused) {
                viewer.set_focus(ctx.focused).ok();
                self.sent_focus.set(Some(ctx.focused));
            }
        }
        let t = &ctx.theme.scheme.terminal;
        let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
        let Some(screen) = &self.screen else {
            buf.set_style(area, ctx.theme.base());
            Paragraph::new(vec![
                Line::default(),
                Line::from(Span::styled(
                    format!("  {}", self.waiting_text()),
                    ctx.theme.muted(),
                )),
            ])
            .wrap(Wrap { trim: false })
            .render(area, buf);
            return;
        };
        let mut marks = Vec::new();
        if let Some(find) = &self.find {
            let top = self.scroll.line(screen, 0);
            let first = match top {
                Some(LineId::Primary(n)) => n,
                _ => 0,
            };
            let accent = ctx.theme.scheme.accent;
            let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
            let current = Rgb {
                r: byte(accent.r),
                g: byte(accent.g),
                b: byte(accent.b),
            };
            marks.extend(find.marks(
                first..first + screen.rows.len() as u64,
                cols(screen),
                rgb(t.selection),
                current,
            ));
        }
        if let Some(copy) = &self.copy {
            marks.push(Mark {
                line: copy.mark.line,
                cols: copy.mark.col..copy.mark.col + 1,
                bg: rgb(t.cursor),
                fg: Some(rgb(t.cursor_text)),
            });
        }
        let selection = self.selection().or_else(|| self.selection.clone());
        Paint {
            screen,
            scroll: &self.scroll,
            palette: Palette {
                scheme: t,
                depth: ctx.theme.depth,
                changed: &screen.palette,
                defaults: screen.default_colors,
            },
            selection: selection.as_ref(),
            selection_bg: rgb(t.selection),
            marks: &marks,
        }
        .render(area, buf);
        if let Some(bar) = self.bar(ctx) {
            let row = Rect {
                y: area.bottom() - 1,
                height: 1,
                ..area
            };
            buf.set_style(row, ctx.theme.bar());
            Paragraph::new(bar).render(row, buf);
        }
    }

    fn cursor(&self, ctx: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let screen = self.screen.as_ref()?;
        if !ctx.focused || self.find.is_some() || self.copy.is_some() || !screen.cursor.visible {
            return None;
        }
        let slot = self
            .scroll
            .screen_slot(screen, usize::from(screen.cursor.row))?;
        let (x, y) = (screen.cursor.col, u16::try_from(slot).ok()?);
        (x < area.width && y < area.height).then_some((area.x + x, area.y + y))
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        if self.find.is_some() {
            return self.find_key(key);
        }
        if self.copy.is_some() && self.copy_key(ctx, key, out) {
            return true;
        }
        let p = key.pressed;
        if let Some(sending) = self.sending.take_if(|_| is(p, "escape")) {
            sending.cancel();
            self.notice = Some("Stopped sending the files".into());
            return true;
        }
        if self.screen.is_some() && (is(p, "shift-pageup") || is(p, "shift-up")) {
            self.open_copy();
            if is(p, "shift-pageup") {
                let page = self.screen.as_ref().map_or(1, |s| s.rows.len() as i64);
                self.scroll_by(page);
            } else {
                self.scroll_by(1);
            }
            self.request_rows();
            return true;
        }
        if self.gone {
            return false;
        }
        let waiting = matches!(
            self.lifecycle,
            Some(TerminalLifecycle::Waiting {} | TerminalLifecycle::Failed { .. })
        ) && self.screen.is_none();
        if self.ended() || waiting {
            if is(p, "enter") {
                self.restart(ctx, out);
                return true;
            }
            // Escape and the TUI's keys work in a pane with no shell.
            return false;
        }
        match keys::encode(key.event) {
            Some(event) => {
                self.selection = None;
                self.send(event);
                true
            }
            None => false,
        }
    }

    fn mouse(&mut self, ctx: &Ctx, event: &crossterm::event::MouseEvent, out: &mut Out) -> bool {
        self.on_mouse(ctx, event, out)
    }

    fn terminal(&self) -> Option<TerminalId> {
        Some(self.id)
    }

    fn paste(&mut self, ctx: &Ctx, text: &str, _: &mut Out) -> bool {
        if self.find.is_some() {
            if let Some(find) = &mut self.find {
                find.query.push_str(text.lines().next().unwrap_or_default());
                find.ask(self.viewer.as_ref());
            }
            return true;
        }
        if text.is_empty() || self.ended() {
            return true;
        }
        if text.len() > MAX_INPUT_TEXT {
            self.notice = Some("Not sent: too much to paste at once".into());
            return true;
        }
        // A server's shell has none of this machine's files: they go
        // there first.
        if self.server.is_some() && self.sending.is_none() {
            self.sending = crate::remote::files::ToTerminal::pasted(ctx, text);
            if self.sending.is_some() {
                return true;
            }
        }
        self.send(InputEvent::Paste(text.to_owned()));
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: rampant_keymap::Cmd, out: &mut Out) -> bool {
        use rampant_keymap::Cmd;
        match cmd {
            Cmd::TogglePopup if self.popup => out.ui(Ui::Close),
            Cmd::SendPrefix if ctx.focused => {
                if let Some(event) = (ctx.keymap.prefix_key.as_deref()).and_then(keys::spelled) {
                    self.send(event);
                }
            }
            Cmd::Find if ctx.focused => {
                self.copy = None;
                self.find.get_or_insert_with(Find::default);
            }
            Cmd::FindNext | Cmd::FindPrev if ctx.focused => {
                let older = cmd == Cmd::FindNext;
                if let (Some(find), Some(screen)) = (&mut self.find, &self.screen)
                    && let Some(m) = find.step(older)
                {
                    self.scroll.reveal(screen, m.start_line, m.end_line);
                    self.request_rows();
                }
            }
            Cmd::TerminalClear if ctx.focused => {
                if let Some(viewer) = &self.viewer
                    && let Err(e) = viewer.clear()
                {
                    self.notice = Some(format!("Not cleared: {e}"));
                }
            }
            Cmd::TerminalAddToChat if ctx.focused => {
                let selection =
                    (self.selection().or_else(|| self.selection.clone())).filter(|s| !s.is_empty());
                match selection {
                    // Its chat would need the text uploaded to the server.
                    Some(_) if self.server.is_some() => out.message(
                        Tone::Plain,
                        "A server's terminal text can't go to a chat from the TUI yet",
                    ),
                    Some(selection) => {
                        self.copy = None;
                        self.to_chat = Some((to_chat::chat_beside(ctx, self.id), None));
                        self.copy_text(selection, out);
                        self.give_to_chat(ctx, out);
                    }
                    None => out.message(Tone::Plain, "No text is selected in the terminal."),
                }
            }
            Cmd::TerminalSelectAll if ctx.focused => {
                if let Some(selection) = self.select_all() {
                    self.copy = None;
                    self.copy_text(selection, out);
                }
            }
            Cmd::CloseTerminal | Cmd::ClosePane if ctx.focused => {
                out.act(Action::CloseTerminal { terminal: self.id });
                out.ui(if self.popup {
                    Ui::Close
                } else {
                    Ui::FocusSidebar
                });
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests;
