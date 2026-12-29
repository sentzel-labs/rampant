//! Draws the whole window from the app's state: the sidebar on the left,
//! the main pane's view, the footer, and over them the overlay and the
//! card of keys.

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
    let theme = &app.theme;
    buf.set_style(area, theme.base());
    let [body, footer] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let main = if app.sidebar_shown && body.width > 40 {
        let width = SIDEBAR.min(body.width / 3);
        let [side, rule, main] = Layout::horizontal([
            Constraint::Length(width),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(body);
        let focused = app.focus == Focus::Sidebar && app.overlay.is_none();
        crate::sidebar::render(&app.sidebar, theme, focused, side, buf);
        Block::new()
            .borders(Borders::LEFT)
            .border_style(theme.border())
            .render(rule, buf);
        main
    } else {
        body
    };
    let focused = app.focus == Focus::Main && app.overlay.is_none();
    let ctx = Ctx {
        sync: &app.sync,
        sidebar: &app.sidebar.model,
        theme,
        keymap: &app.keymap,
        focused,
        now,
    };
    let [title, pane] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(main);
    let title_style = if focused {
        theme.strong()
    } else {
        theme.muted()
    };
    Paragraph::new(Line::from(vec![
        Span::raw(" "),
        Span::styled(app.main.title(&ctx), title_style),
    ]))
    .render(title, buf);
    app.main.render(&ctx, pane, buf);
    let mut cursor = focused.then(|| app.main.cursor(&ctx, pane)).flatten();
    crate::status::render(app, footer, buf);
    if let Some(overlay) = &app.overlay {
        let ctx = Ctx {
            focused: true,
            ..ctx
        };
        let rect = centered(body, 70, 60);
        Clear.render(rect, buf);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(theme.border())
            .style(theme.panel())
            .title(Span::styled(
                format!(" {} ", overlay.title(&ctx)),
                theme.strong(),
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
        assert!(lines[1].contains("○ fix the bug  claude"), "{text}");
        assert!(lines[2].contains("● write docs  claude"), "{text}");
        assert!(lines[11].contains("● Connected"), "{text}");
        assert!(text.contains("Choose an agent in the sidebar."), "{text}");
    }

    #[test]
    fn enter_shows_the_session_in_the_main_pane() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.opened, Some(crate::sidebar::Item::Session(sid(1))));
        let text = screen(&app, 100, 12);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("fix the bug"), "{text}");
        assert!(text.contains("Claude Code"), "{text}");
        assert!(text.contains("idle"), "{text}");
        assert!(text.contains("The chat comes to the TUI later."), "{text}");
    }

    #[test]
    fn the_armed_prefix_and_its_card_show() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        let text = screen(&app, 120, 40);
        assert!(text.contains("⌃F …"), "{text}");
        press(&mut app, KeyCode::Char('?'), KeyModifiers::SHIFT);
        let text = screen(&app, 120, 40);
        assert!(text.contains("Esc closes"), "{text}");
        assert!(text.contains("split"), "{text}");
    }

    #[test]
    fn a_message_shows_in_the_footer() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
        let text = screen(&app, 120, 10);
        assert!(
            text.contains("new-shell-tab is not in the TUI yet"),
            "{text}"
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
