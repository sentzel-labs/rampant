//! The banners over the main area, a row each: the connection lost or
//! refused, a newer rampantd waiting for a restart, the config file's
//! problems (until dismissed), crash reports unseen at startup; and the toast that undoes the last snooze
//! or archive, at the bottom right.

use rampant_client::ConnState;
use rampant_client::sync::state::refusal_text;
use rampant_model::config::Severity;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

use crate::app::App;
use crate::status::Tone;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    pub tone: Tone,
    pub text: String,
    /// The key that acts on it, and what it does.
    pub key: Option<(&'static str, &'static str)>,
}

/// The banners `app` shows now, the most pressing first.
pub fn banners(app: &App) -> Vec<Banner> {
    let state = app.sync.state();
    let mut out = Vec::new();
    let banner = |tone, text: String, key| Banner { tone, text, key };
    // Apart from the connection's, which a crashing rampantd can hold.
    out.extend(app.shell.crash.as_ref().map(super::crash::Notice::banner));
    match state.conn() {
        ConnState::Incompatible(reason) => {
            out.push(banner(Tone::Bad, refusal_text(reason), None));
        }
        _ if state.lost() && !state.connected() => out.push(banner(
            Tone::Busy,
            "The connection to rampantd was lost; reconnecting…".to_owned(),
            Some(("R", "retry")),
        )),
        _ => {}
    }
    if let Some(build) = state.newer_installed().filter(|_| state.connected()) {
        let short: String = build.chars().take(12).collect();
        out.push(banner(
            Tone::Busy,
            format!("A newer rampantd ({short}) is running; restart the TUI to update it."),
            None,
        ));
    }
    if let Some(config) = app.sync.workspace().and_then(|w| w.config.as_ref())
        && app.shell.config_banner(&config.diagnostics)
    {
        let file = std::path::Path::new(&config.path).file_name().map_or_else(
            || "config.yaml".into(),
            |n| n.to_string_lossy().into_owned(),
        );
        let errors = config
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
        let whole = config
            .diagnostics
            .iter()
            .any(|d| d.line.is_none() && d.file.is_none());
        let (tone, text) = match (whole && errors, errors) {
            (true, _) => (
                Tone::Bad,
                format!("Rampant can't read {file}, so the settings it read before stay in force."),
            ),
            (false, true) => (
                Tone::Bad,
                format!("Some settings in {file} are wrong and keep their previous values."),
            ),
            (false, false) => (
                Tone::Busy,
                format!("Some settings in {file} may not apply as meant."),
            ),
        };
        let first = config.diagnostics.first().map(|d| d.render(&file));
        let text = match first {
            Some(first) => format!("{text} {first}"),
            None => text,
        };
        out.push(banner(tone, text, Some(("D", "dismiss"))));
    }
    out.extend(app.shell.instructions.banner());
    out
}

/// Draws `banners` a row each from the top of `area`; returns the room
/// left under them.
pub fn render(app: &App, banners: &[Banner], area: Rect, buf: &mut Buffer) -> Rect {
    let styles = &app.styles;
    let n = (banners.len() as u16).min(area.height.saturating_sub(1));
    for (i, b) in banners.iter().take(usize::from(n)).enumerate() {
        let row = Rect {
            y: area.y + i as u16,
            height: 1,
            ..area
        };
        buf.set_style(row, styles.bar());
        let dot = match b.tone {
            Tone::Bad => "✗",
            _ => "!",
        };
        let mut spans = vec![
            Span::styled(format!(" {dot} "), b.tone.style(styles)),
            Span::styled(b.text.clone(), styles.text()),
        ];
        if let Some((key, what)) = b.key {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(format!(" {key} "), styles.key()));
            spans.push(Span::styled(format!(" {what}"), styles.muted()));
        }
        Paragraph::new(Line::from(spans)).render(row, buf);
    }
    Rect {
        y: area.y + n,
        height: area.height - n,
        ..area
    }
}

/// The undo toast in the bottom right of `area`, while one is offered.
pub fn toast(app: &App, area: Rect, buf: &mut Buffer) {
    let styles = &app.styles;
    let Some((text, label, undoing)) = super::toast::shown(app) else {
        return;
    };
    let action = if undoing { "Undoing…" } else { label };
    let line = Line::from(vec![
        Span::styled(format!(" {text}  "), styles.text()),
        Span::styled(" u ", styles.key()),
        Span::styled(format!(" {action} "), styles.accent()),
    ]);
    let width = (line.width() as u16 + 2).min(area.width);
    if area.height < 3 || width < 10 {
        return;
    }
    let rect = Rect {
        x: area.right() - width,
        y: area.bottom() - 3,
        width,
        height: 3,
    };
    Clear.render(rect, buf);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(styles.border())
        .style(styles.panel());
    let inner = block.inner(rect);
    block.render(rect, buf);
    Paragraph::new(line).render(inner, buf);
}
