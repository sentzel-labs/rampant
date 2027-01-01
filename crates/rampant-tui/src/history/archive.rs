//! An archived session's transcript in the main pane, to read: where a
//! link to the session, History's "Read the transcript" and the archived
//! sessions' list lead. It draws the chat's transcript ([`Timeline`]) with
//! no dock and no composer, so nothing in it sends the session a message;
//! ⌃R restores the session, which then shows as any other.

use std::collections::HashMap;

use rampant_keymap::Cmd;
use rampant_model::link::Link;
use rampant_model::{ActionId, SessionId, SessionMention};
use rampant_protocol::{ActResult, Action, Topic};
use rampant_view::actions::prompts::Prompts;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::app::Effect;
use crate::chat::Data;
use crate::chat::dock::asked::AsyncState;
use crate::chat::timeline::{Taken, Timeline};
use crate::keys::is;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

pub struct ArchiveView {
    session: SessionId,
    pub timeline: Timeline,
    asked: HashMap<String, AsyncState>,
    prompts: Prompts,
    restoring: Option<ActionId>,
}

impl ArchiveView {
    pub fn new(session: SessionId) -> Self {
        let mut timeline = Timeline::new(session);
        timeline.offers = false;
        Self {
            session,
            timeline,
            asked: HashMap::new(),
            prompts: Prompts::default(),
            restoring: None,
        }
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    fn data<'a>(&'a self, ctx: &Ctx<'a>) -> Data<'a> {
        Data::of(ctx, self.session, &self.asked, &self.prompts)
    }

    fn header(&self, ctx: &Ctx) -> Line<'static> {
        let styles = ctx.styles;
        let agent = ctx.sidebar.agent(self.session);
        let name = rampant_view::sidebar::model::agent_name(agent);
        let mut spans = vec![Span::styled(format!(" {name}"), styles.strong())];
        if let Some(agent) = agent {
            spans.push(Span::styled(
                format!("  {}", agent.harness.display_name()),
                styles.muted(),
            ));
        }
        let state = match agent.is_some_and(|a| a.archived()) {
            true => "  Archived · read-only · ⌃R restores",
            false => "  Restored",
        };
        spans.push(Span::styled(state, styles.faint()));
        Line::from(spans)
    }
}

/// What opening `url` asks of the UI when it is a link to a session of
/// this channel: an archived one's transcript, read-only, or the session
/// itself. `None` for any other link.
pub fn session_link(ctx: &Ctx, url: &str) -> Option<Result<Vec<Ui>, String>> {
    let scheme = match ctx.env.paths.as_ref() {
        Some(paths) => rampant_model::link::scheme_for_channel(&paths.channel.to_string()),
        None => rampant_model::link::STABLE_SCHEME.to_owned(),
    };
    let Ok(Link::Session(mention)) = Link::parse(&scheme, url) else {
        return None;
    };
    Some(show(ctx, mention))
}

/// Shows the session `mention` names: a live one as its sidebar line
/// would, an archived one read-only.
pub fn show(ctx: &Ctx, mention: SessionMention) -> Result<Vec<Ui>, String> {
    let Some(agent) = ctx.sidebar.agent(mention.session) else {
        return Err("That session wasn't found.".to_owned());
    };
    Ok(match agent.archived() {
        false => vec![Ui::Select(Item::Session(mention.session))],
        true => vec![
            Ui::Open(Box::new(ArchiveView::new(mention.session))),
            Ui::FocusMain,
        ],
    })
}

impl View for ArchiveView {
    fn title(&self, ctx: &Ctx) -> String {
        rampant_view::sidebar::model::agent_name(ctx.sidebar.agent(self.session))
    }

    fn topics(&self) -> Vec<Topic> {
        vec![Timeline::topic(self.session)]
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        self.timeline.project(&data, out);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        buf.set_line(area.x, area.y, &self.header(ctx), area.width);
        let body = Rect {
            y: area.y + 1,
            height: area.height - 1,
            ..area
        };
        let data = self.data(ctx);
        self.timeline
            .render(&data, ctx.styles, ctx.focused, body, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if is(p, "ctrl-r") {
            if self.restoring.is_none() {
                let session = self.session;
                self.restoring = Some(out.act(Action::Restore { session }));
            }
            return true;
        }
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        match self.timeline.key(&data, ctx.styles, key, out) {
            Some(Taken::Done) => {}
            Some(Taken::Output(item)) => {
                let pager =
                    crate::chat::timeline::pager::Pager::new(self.session, item, "Output".into());
                out.ui(Ui::Overlay(Box::new(pager)));
            }
            Some(Taken::Quote(_)) => {
                out.message(Tone::Plain, "Restore the session (⌃R) to reply to it");
            }
            Some(Taken::Link(url)) => {
                let at = crate::chat::links::Place::of(self.session, &data);
                drop(data);
                crate::chat::links::open(ctx, &at, url, out);
            }
            Some(Taken::Prompts) => {
                out.message(
                    Tone::Plain,
                    "Restore the session (⌃R) to go through its prompts",
                );
            }
            Some(Taken::Hints) => {
                self.timeline.take_hints(&data, ctx.styles);
                if !self.timeline.hinting() {
                    out.message(Tone::Plain, "No links in view");
                }
            }
            Some(Taken::Image(item)) => {
                let image = crate::chat::tool_image::ToolImage::new(self.session, item, 0);
                out.ui(Ui::Overlay(Box::new(image)));
            }
            // A past session's notices offer nothing.
            Some(Taken::Retry(..)) => {}
            Some(Taken::Agent(task)) => {
                let pane = crate::chat::agents::pane::AgentPane::new(self.session, task);
                out.ui(Ui::Overlay(Box::new(pane)));
            }
            None if is(p, "escape") || is(p, "q") => out.ui(Ui::FocusSidebar),
            None => return false,
        }
        true
    }

    fn command(&mut self, ctx: &Ctx, cmd: Cmd, out: &mut Out) -> bool {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        match cmd {
            Cmd::Find => {
                if self.timeline.find.is_none() {
                    self.timeline.find = Some(crate::chat::timeline::find::Find::default());
                }
                true
            }
            Cmd::StepMessage { forward } => {
                self.timeline.step_prompt(&data, ctx.styles, forward, out);
                true
            }
            _ => false,
        }
    }

    fn changed(&mut self, ctx: &Ctx, _: &[Topic], out: &mut Out) {
        let data = Data::of(ctx, self.session, &self.asked, &self.prompts);
        self.timeline.project(&data, out);
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.restoring.take_if(|sent| *sent == id).is_none() {
            return;
        }
        match result {
            ActResult::Done { .. } => out.ui(Ui::Select(Item::Session(self.session))),
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Bad, format!("Can't restore it: {why}"));
            }
        }
    }
}

/// Opens a link the transcript holds: a session's in the TUI, a web page
/// in the browser, anything else copied.
pub fn open_link(ctx: &Ctx, url: String, out: &mut Out) {
    match session_link(ctx, &url) {
        Some(Ok(uis)) => uis.into_iter().for_each(|ui| out.ui(ui)),
        Some(Err(why)) => out.message(Tone::Plain, why),
        None if url.starts_with("http://") || url.starts_with("https://") => {
            out.effect(Effect::OpenUrl(url))
        }
        // Another scheme's, as `mailto:`, goes to its app.
        None if has_scheme(&url) => out.effect(Effect::OpenUrl(url)),
        None => {
            out.effect(Effect::Copy(url));
            out.message(Tone::Plain, "Copied the link");
        }
    }
}

/// Whether `url` starts with a scheme other than a file's.
fn has_scheme(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && (scheme.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && !scheme.eq_ignore_ascii_case("file")
}
