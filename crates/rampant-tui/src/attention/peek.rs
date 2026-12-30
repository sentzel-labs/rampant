//! An agent's peek, as the desktop app shows it resting on a sidebar line:
//! its last prompt, the start of its last reply, and what holds it up,
//! from rampantd's `Peek` (`p` on the line).

use rampant_model::SessionId;
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, PeekPreview};
use rampant_view::sidebar::{StatusGlyph, agent_status};

use super::sheet::{Act, Entry, Sheet, Source};
use super::wrap;
use crate::sidebar::Item;
use crate::views::{Ctx, Out, View};

pub struct Peek {
    pub session: SessionId,
    asked: Option<FetchId>,
    /// What came: the preview, or why none did.
    came: Option<Result<Option<PeekPreview>, String>>,
}

pub fn open(session: SessionId) -> Box<dyn View> {
    Box::new(Sheet::new(Peek {
        session,
        asked: None,
        came: None,
    }))
}

fn req(session: SessionId) -> FetchReq {
    FetchReq::Peek {
        session,
        tail: 0,
        preview: true,
        before: None,
    }
}

impl Source for Peek {
    fn title(&self, ctx: &Ctx) -> String {
        (ctx.sidebar.agent(self.session)).map_or_else(|| "Agent".to_owned(), |a| a.title.clone())
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        out.fetch(req(self.session));
    }

    fn fetch_sent(&mut self, id: FetchId, req_sent: &FetchReq) {
        if self.asked.is_none() && *req_sent == req(self.session) {
            self.asked = Some(id);
        }
    }

    fn fetched(&mut self, id: FetchId, body: &Result<FetchBody, FetchError>) {
        if self.asked != Some(id) {
            return;
        }
        self.came = Some(match body {
            Ok(FetchBody::Peek { preview, .. }) => Ok(preview.clone()),
            Ok(_) => Err("rampantd answered something else".to_owned()),
            Err(e) => Err(format!("{e:?}")),
        });
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let theme = ctx.theme;
        let mut out = Vec::new();
        let row = ctx.sidebar.agent(self.session);
        if let Some(row) = row {
            let (glyph, _) = agent_status(Some(row));
            let state = match glyph {
                StatusGlyph::Running => "working",
                _ if row.needs_you => "needs you",
                _ if row.unseen => "finished, unread",
                _ if row.snoozed() => "snoozed",
                _ => "idle",
            };
            let mut line = format!("{} · {state}", row.harness.short_name());
            if let Some((project, _, at)) = ctx.sidebar.place(row) {
                line.push_str(&format!(" · {project} · {at}"));
            }
            out.push(Entry::text(line, theme.muted()));
        }
        let preview = match &self.came {
            None => {
                out.push(Entry::text("Reading…", theme.faint()));
                None
            }
            Some(Err(why)) => {
                out.push(Entry::text(
                    format!("Couldn't read it: {why}"),
                    theme.fg(theme.scheme.fail),
                ));
                None
            }
            Some(Ok(preview)) => preview.as_ref(),
        };
        // What holds it up: the open request, else why it failed.
        let holds = (preview.and_then(|p| p.reason.clone()))
            .or_else(|| row.and_then(|r| r.open_request.clone()));
        if let Some(holds) = holds.filter(|h| !h.trim().is_empty()) {
            out.push(Entry::blank());
            out.push(Entry::heading("Waiting on", ctx));
            for line in wrap(&holds, super::WIDTH) {
                out.push(Entry::text(line, theme.fg(theme.scheme.wait)));
            }
        }
        for (heading, excerpt) in [
            ("Last prompt", preview.and_then(|p| p.prompt.as_ref())),
            ("Last reply", preview.and_then(|p| p.assistant.as_ref())),
        ] {
            let Some(excerpt) = excerpt else {
                continue;
            };
            out.push(Entry::blank());
            out.push(Entry::heading(heading, ctx));
            let mut lines = wrap(&excerpt.text, super::WIDTH);
            if excerpt.truncated {
                lines.push("…".to_owned());
            }
            for line in lines {
                out.push(Entry::text(line, theme.text()));
            }
        }
        if matches!(
            &self.came,
            Some(Ok(None))
                | Some(Ok(Some(PeekPreview {
                    prompt: None,
                    assistant: None,
                    ..
                })))
        ) {
            out.push(Entry::blank());
            out.push(Entry::text("Nothing said yet.", theme.faint()));
        }
        out.push(Entry::blank());
        out.push(
            Entry::text("Open the agent", theme.accent())
                .act(Act::Open(Item::Session(self.session))),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sid;
    use rampant_protocol::Excerpt;

    #[test]
    fn the_peek_says_the_prompt_reply_and_what_holds_it_up() {
        let app = crate::app::tests::connected(crate::app::tests::rows());
        let ctx = app.ctx(true, std::time::Instant::now());
        let mut peek = Peek {
            session: sid(1),
            asked: None,
            came: None,
        };
        let mut out = Out::default();
        peek.opened(&ctx, &mut out);
        assert_eq!(out.effects, [crate::app::Effect::Fetch(req(sid(1)))]);
        let text =
            |peek: &Peek| -> Vec<String> { peek.entries(&ctx).iter().map(Entry::plain).collect() };
        assert!(text(&peek).contains(&"Reading…".to_owned()));
        peek.fetch_sent(FetchId(4), &req(sid(1)));
        let excerpt = |text: &str| Excerpt {
            text: text.into(),
            truncated: false,
            at_ms: 0,
            source: None,
        };
        peek.fetched(
            FetchId(4),
            &Ok(FetchBody::Peek {
                rows: Vec::new(),
                preview: Some(PeekPreview {
                    prompt: Some(excerpt("fix the bug please")),
                    assistant: Some(excerpt("Fixed it.")),
                    reason: Some("approve Bash(rm -rf target)".into()),
                }),
            }),
        );
        let lines = text(&peek);
        for want in [
            "Waiting on",
            "approve Bash(rm -rf target)",
            "Last prompt",
            "fix the bug please",
            "Last reply",
            "Fixed it.",
            "Open the agent",
        ] {
            assert!(lines.iter().any(|l| l == want), "{want}: {lines:?}");
        }
    }
}
