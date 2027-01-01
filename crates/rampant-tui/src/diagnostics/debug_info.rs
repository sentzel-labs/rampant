//! A session's debug info (`copy-debug-info`): what rampantd knows of it for a bug report, as
//! `rampant ctl session info` prints it, copied once rampantd answers and
//! shown until dismissed. Also the session's link (`copy-session-link`).

use rampant_model::SessionId;
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::Effect;
use crate::keys::is;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The link of the whole `session`, in the scheme of `channel`'s links.
pub fn session_link(channel: Option<&str>, session: SessionId) -> String {
    let scheme = match channel {
        Some(channel) => rampant_model::link::scheme_for_channel(channel),
        None => rampant_model::link::STABLE_SCHEME.to_owned(),
    };
    rampant_model::link::session_link(
        &scheme,
        rampant_model::SessionMention {
            session,
            turn: None,
        },
    )
}

pub struct DebugInfo {
    session: SessionId,
    asked: Option<FetchId>,
    text: Option<Result<String, String>>,
    scroll: usize,
}

impl DebugInfo {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            asked: None,
            text: None,
            scroll: 0,
        }
    }
}

impl View for DebugInfo {
    fn title(&self, _: &Ctx) -> String {
        "Debug info".to_owned()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        if !ctx.sync.state().connected() {
            self.text = Some(Err("rampantd isn't connected.".to_owned()));
            return;
        }
        out.fetch(FetchReq::SessionInfo {
            session: self.session,
        });
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if matches!(req, FetchReq::SessionInfo { session } if *session == self.session) {
            self.asked = Some(id);
        }
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        self.text = Some(match body {
            Ok(FetchBody::SessionInfo { info }) => {
                let text = info.to_lines();
                out.effect(Effect::Copy(text.clone()));
                out.message(Tone::Good, "Copied debug info");
                Ok(text)
            }
            Ok(_) => Err("rampantd answered something else.".to_owned()),
            Err(e) => Err(format!("Can't copy debug info: {e:?}")),
        });
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let styles = ctx.styles;
        let lines: Vec<Line> = match &self.text {
            None => vec![Line::from(Span::styled(
                " Asking rampantd…",
                styles.muted(),
            ))],
            Some(Err(why)) => vec![Line::from(Span::styled(
                format!(" {why}"),
                Tone::Bad.style(styles),
            ))],
            Some(Ok(text)) => std::iter::once(Line::from(Span::styled(
                " Copied to the clipboard:",
                styles.muted(),
            )))
            .chain(
                text.lines()
                    .map(|l| Line::from(Span::styled(format!(" {l}"), styles.text()))),
            )
            .collect(),
        };
        Paragraph::new(lines.into_iter().skip(self.scroll).collect::<Vec<_>>()).render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "up") || is(p, "k") {
            self.scroll = self.scroll.saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.scroll += 1;
        } else if is(p, "escape") || is(p, "enter") || is(p, "q") {
            out.ui(Ui::Close);
        }
        true
    }
}
