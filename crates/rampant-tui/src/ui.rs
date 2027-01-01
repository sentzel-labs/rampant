//! Draws the whole window from the app's state: the sidebar on the left,
//! the banners and the main area (the selected worktree's tab strip and
//! panes, its card without tabs, or the main view by itself), the footer,
//! and over them the undo toast, the overlay and the card of keys.

use std::time::Instant;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use crate::app::{App, Focus};
use crate::views::Ctx;

/// The sidebar's width, at most.
const SIDEBAR: u16 = 34;

pub fn render(app: &App, frame: &mut Frame) {
    let area = frame.area();
    if let Some(cursor) = draw(app, area, frame.buffer_mut()) {
        frame.set_cursor_position(cursor);
    }
}

/// Draws `app` into `buf`; returns where the cursor goes, if a view shows
/// one.
pub fn draw(app: &App, area: Rect, buf: &mut Buffer) -> Option<(u16, u16)> {
    let now = Instant::now();
    let styles = &app.styles;
    buf.set_style(area, styles.base());
    let rows = crate::status::height(app, area.width, area.height);
    let [body, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(rows)]).areas(area);
    let main = if app.sidebar_shown && body.width > 40 {
        let width = SIDEBAR.min(body.width / 3);
        let [side, rule, main] = Layout::horizontal([
            Constraint::Length(width),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(body);
        let focused = app.focus == Focus::Sidebar && app.overlay.is_none();
        crate::sidebar::render(&app.sidebar, styles, focused, side, buf);
        Block::new()
            .borders(Borders::LEFT)
            .border_style(styles.border())
            .render(rule, buf);
        main
    } else {
        body
    };
    let side_keys = crate::changes::side::has_keys(app);
    let focused = app.focus == Focus::Main && app.overlay.is_none() && !side_keys;
    let ctx = Ctx {
        env: &app.env,
        sync: &app.sync,
        sidebar: &app.sidebar.model,
        styles,
        keymap: &app.keymap,
        hosts: &app.hosts,
        focused,
        now,
    };
    let banners = crate::shell::banner::banners(app);
    let main = crate::shell::banner::render(app, &banners, main, buf);
    let (tabs, beside) = crate::changes::side::split(app, main);
    let mut cursor = None;
    if let Some(rect) = beside {
        let ctx = Ctx {
            focused: side_keys && app.overlay.is_none(),
            ..ctx
        };
        cursor = crate::changes::side::render(app, &ctx, rect, tabs.is_some(), buf);
    }
    let [title, pane] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)])
        .areas(tabs.unwrap_or_default());
    match (app.shown_window(), app.selected_worktree()) {
        _ if tabs.is_none() => {}
        (Some((worktree, window)), _) => {
            crate::shell::layout::tab_strip(app, &ctx, &worktree, title, buf);
            cursor = crate::shell::layout::panes(app, &ctx, &window, pane, buf);
        }
        (None, Some(worktree)) if !app.shell.loose => {
            crate::shell::layout::tab_strip(app, &ctx, &worktree, title, buf);
            let recent = app.shell.recent.of(&app.sidebar.model, &worktree);
            let log = app.shell.log.of(&app.sidebar.model, &worktree);
            crate::shell::layout::worktree_card(&ctx, &worktree, recent, log, pane, buf);
        }
        _ => {
            let title_style = if focused {
                styles.strong()
            } else {
                styles.muted()
            };
            Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(app.main.title(&ctx), title_style),
            ]))
            .render(title, buf);
            app.main.render(&ctx, pane, buf);
            cursor = focused.then(|| app.main.cursor(&ctx, pane)).flatten();
        }
    }
    crate::shell::banner::toast(app, main, buf);
    crate::status::render(app, footer, buf);
    if let Some(overlay) = &app.overlay {
        let ctx = Ctx {
            focused: true,
            ..ctx
        };
        let rect = match overlay.overlay_size((body.width, body.height)) {
            Some(inner) => sized(body, inner),
            None => centered(body, 70, 60),
        };
        Clear.render(rect, buf);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(styles.border())
            .style(styles.panel())
            .title(Span::styled(
                format!(" {} ", overlay.title(&ctx)),
                styles.strong(),
            ));
        let inner = block.inner(rect);
        block.render(rect, buf);
        overlay.render(&ctx, inner, buf);
        cursor = overlay.cursor(&ctx, inner);
    }
    if app.prefix.card_open() {
        crate::card::render(app, body, buf);
        cursor = None;
    }
    cursor
}

/// A rectangle in the middle of `area` that holds `inner` cells inside its
/// border, as much of it as `area` has room for.
fn sized(area: Rect, inner: (u16, u16)) -> Rect {
    let width = inner.0.saturating_add(2).min(area.width);
    let height = inner.1.saturating_add(2).min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// A rectangle `w`% wide and `h`% tall in the middle of `area`.
fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let width = area.width * w / 100;
    let height = area.height * h / 100;
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Setup;
    use crate::event::Event;
    use crate::testing::sid;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rampant_view::workspace::Selection;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..h {
            for x in 0..w {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        app.update(Event::Key(KeyEvent::new(code, modifiers)), Instant::now());
    }

    #[test]
    fn before_rampantd_answers_it_says_it_connects() {
        let (app, _) = crate::app::App::new(Setup::default());
        let text = screen(&app, 80, 10);
        assert!(text.contains("No projects"), "{text}");
        assert!(text.contains("Connecting to rampantd…"), "{text}");
        assert!(text.contains("quit"), "{text}");
    }

    #[test]
    fn the_sidebar_lists_projects_and_their_agents() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let text = screen(&app, 90, 12);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("▾ alpha"), "{text}");
        assert!(lines[1].contains("⎇ main"), "{text}");
        assert!(lines[2].contains("○ fix the bug"), "{text}");
        // A spinner for the agent at work.
        let working = lines[3].split('│').next().unwrap();
        assert!(working.contains(" write docs"), "{text}");
        assert!(!working.contains('○'), "{text}");
        assert!(lines[11].contains("● Connected"), "{text}");
        assert!(text.contains("Choose an agent in the sidebar."), "{text}");
    }

    #[test]
    fn enter_shows_the_session_in_the_main_pane() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.opened, Some(crate::sidebar::Item::Session(sid(1))));
        let text = screen(&app, 100, 12);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("fix the bug"), "{text}");
        assert!(text.contains("Claude Code"), "{text}");
        assert!(text.contains("idle"), "{text}");
        // The chat, still loading its transcript.
        assert!(text.contains("loading"), "{text}");
    }

    #[test]
    fn the_armed_prefix_and_its_card_show() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        let text = screen(&app, 120, 40);
        // ⌃F on macOS, Ctrl+F elsewhere.
        let armed = format!("{} …", app.keymap.prefix_label());
        assert!(text.contains(&armed), "{text}");
        press(&mut app, KeyCode::Char('?'), KeyModifiers::SHIFT);
        let text = screen(&app, 120, 40);
        assert!(text.contains("Esc closes"), "{text}");
        assert!(text.contains("split"), "{text}");
    }

    #[test]
    fn a_message_shows_in_the_footer() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        app.messages.show(
            crate::status::Tone::Plain,
            "is not in the TUI yet",
            Instant::now(),
        );
        let text = screen(&app, 120, 10);
        assert!(text.contains("is not in the TUI yet"), "{text}");
    }

    fn split() -> App {
        use crate::testing::layout_rows;
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::session(
            3,
            Some(("p1", "/a")),
            "review",
            rampant_protocol::SessionStatus::Idle {},
        ));
        crate::app::tests::connected_with(rows, layout_rows("p1", "/a", 1, Some(3)))
    }

    #[test]
    fn the_selected_worktree_s_tab_shows_its_split_panes() {
        let app = split();
        let text = screen(&app, 120, 12);
        let lines: Vec<&str> = text.lines().collect();
        // The tab strip, named after its first agent.
        assert!(lines[0].contains("⎇ main │  1 fix the bug"), "{text}");
        // Two panes side by side, each with its header.
        let main = |y: usize| lines[y].split_once('│').unwrap().1;
        assert!(main(1).contains("○ fix the bug"), "{text}");
        assert!(main(1).contains("○ review"), "{text}");
        assert!(main(2).contains('│'), "{text}");
        assert_eq!(app.panes.len(), 2);
        // The sidebar marks the line shown: the selected pane's.
        assert_eq!(app.sidebar.shown, Some(Selection::Agent(sid(3))));
    }

    #[test]
    fn a_zoomed_tab_shows_its_selected_pane_alone() {
        let mut layout = crate::testing::layout_rows("p1", "/a", 1, Some(3));
        if let rampant_protocol::Row::WorktreeLayout(l) = &mut layout[0] {
            l.windows[0].zoomed = true;
        }
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::session(
            3,
            Some(("p1", "/a")),
            "review",
            rampant_protocol::SessionStatus::Idle {},
        ));
        let app = crate::app::tests::connected_with(rows, layout);
        let text = screen(&app, 120, 12);
        let line = text
            .lines()
            .nth(1)
            .unwrap()
            .split_once('│')
            .unwrap()
            .1
            .to_owned();
        assert!(line.contains("review"), "{text}");
        assert!(!line.contains("fix the bug"), "{text}");
        assert_eq!(app.panes.len(), 1);
    }

    #[test]
    fn a_hidden_sidebar_gives_the_main_area_its_width_and_is_stored() {
        let mut app = split();
        let mut out = crate::views::Out::default();
        app.command(rampant_keymap::Cmd::ToggleSidebar, Instant::now(), &mut out);
        assert!(!app.sidebar_shown);
        let effects = app.update(Event::Tick, Instant::now());
        let stored = effects.iter().any(|e| matches!(e,
            crate::app::Effect::Act { action: rampant_protocol::Action::SetDisplayState { display }, .. }
                if display.contains("\"sidebar_hidden\":true")));
        assert!(stored, "{effects:?}");
        let text = screen(&app, 120, 12);
        assert!(
            text.lines().next().unwrap().starts_with(" ⎇ main"),
            "{text}"
        );
    }

    #[test]
    fn showing_tells_rampantd_the_tab_s_worktree_and_panes() {
        let (mut app, _) = crate::app::App::new(Setup::default());
        app.subscribed(
            rampant_protocol::Topic::Index {},
            rampant_client::TopicHandle(1),
        );
        app.subscribed(
            rampant_protocol::Topic::Workspace {},
            rampant_client::TopicHandle(2),
        );
        let mut rows = crate::app::tests::rows();
        rows.push(crate::testing::session(
            3,
            Some(("p1", "/a")),
            "review",
            rampant_protocol::SessionStatus::Idle {},
        ));
        let now = Instant::now();
        let mut effects = Vec::new();
        for event in crate::testing::connect_with(
            rampant_client::TopicHandle(1),
            rampant_client::TopicHandle(2),
            rows,
            &["p1"],
            None,
            crate::testing::layout_rows("p1", "/a", 1, Some(3)),
        ) {
            effects.extend(app.update(Event::Sync(event), now));
        }
        effects.extend(app.flush(now));
        // The last told is what holds.
        effects.reverse();
        let showing = effects.iter().find_map(|e| match e {
            crate::app::Effect::Showing(s) => Some(s.clone()),
            _ => None,
        });
        let showing = showing.expect("told");
        assert_eq!(showing.worktrees.len(), 1);
        assert_eq!(showing.sessions, [sid(1), sid(3)]);
        let focus = effects.iter().find_map(|e| match e {
            crate::app::Effect::StatusFocus(f) => Some(f.clone()),
            _ => None,
        });
        assert_eq!(focus.and_then(|f| f.branch).as_deref(), Some("main"));
        // Focus-in is a hint to refresh.
        assert_eq!(
            app.update(Event::Focus(true), now),
            [crate::app::Effect::Focused]
        );
    }

    #[test]
    fn a_narrow_terminal_drops_the_sidebar() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let text = screen(&app, 40, 8);
        assert!(!text.contains("alpha"), "{text}");
        assert!(text.contains("Rampant"), "{text}");
    }
}
