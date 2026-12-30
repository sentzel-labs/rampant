//! Searching past sessions (`search`, ⌘K in the desktop app): every
//! harness's past sessions, searched by rampantd as the query is typed
//! ([`FetchReq::SearchHistory`]), only the latest answer shown. A row
//! names the session's title, its harness, where it ran and when; the
//! message that matched shows beside the list.
//!
//! Choosing one continues it, as the desktop app does: one a rampant
//! session runs is shown; an archived one is restored
//! ([`Action::Restore`]); another is resumed in a new session
//! ([`Action::NewSession`] with `resume`), shown once it starts.

use rampant_model::{ActionId, Harness, SessionId, UNTITLED};
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, HistoryHit,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::list::{Entry, Filter, FuzzyList, Outcome};
use super::path::fetch_error;
use super::project::{ago, now_ms};
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// Hits asked for per search.
pub const LIMIT: u32 = 50;

/// What continuing a hit does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Continue {
    /// Shows the rampant session that runs it.
    Show(SessionId),
    /// Restores the archived session that ran it.
    Restore(SessionId),
    /// Resumes it in a new session there.
    Resume {
        harness: Harness,
        native_id: String,
        cwd: String,
    },
}

/// What continuing `hit` does, or why it can't be.
pub fn continuation(hit: &HistoryHit) -> Result<Continue, String> {
    if let Some(session) = hit.session {
        return Ok(Continue::Show(session));
    }
    if let Some(session) = hit.archived {
        return Ok(Continue::Restore(session));
    }
    let cwd = hit.cwd.clone().ok_or_else(|| {
        format!(
            "{} didn't record where this session ran.",
            hit.harness.display_name()
        )
    })?;
    Ok(Continue::Resume {
        harness: hit.harness,
        native_id: hit.native_id.clone(),
        cwd,
    })
}

/// Byte ranges of `text` as the indices of the characters in them.
fn chars_in(text: &str, ranges: &[(u32, u32)]) -> Vec<usize> {
    (text.char_indices().enumerate())
        .filter(|(_, (at, _))| {
            ranges
                .iter()
                .any(|(s, e)| (*s as usize..*e as usize).contains(at))
        })
        .map(|(i, _)| i)
        .collect()
}

pub struct History {
    list: FuzzyList<usize>,
    hits: Vec<HistoryHit>,
    profile: Option<String>,
    home: Option<String>,
    /// The latest search's ID, once sent.
    asked: Option<FetchId>,
    /// The search waiting for its ID.
    waiting: bool,
    /// The action sent to continue a hit, and what shows once it is done.
    sent: Option<(ActionId, Option<SessionId>)>,
}

impl History {
    /// The search of `profile`'s past sessions, the latest listed as it
    /// opens.
    pub fn new(profile: Option<String>, out: &mut Out) -> Self {
        let mut list = FuzzyList::new("› ", "Search past sessions…").filter(Filter::AsGiven);
        list.empty = "Searching…".into();
        let mut history = Self {
            list,
            hits: Vec::new(),
            profile,
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
            asked: None,
            waiting: false,
            sent: None,
        };
        history.ask(out);
        history
    }

    fn ask(&mut self, out: &mut Out) {
        out.fetch(FetchReq::SearchHistory {
            query: self.list.query().to_owned(),
            limit: LIMIT,
            profile: self.profile.clone(),
        });
        self.waiting = true;
        self.list.status = Some("Searching…".into());
    }

    fn place(&self, cwd: &str) -> String {
        match &self.home {
            Some(home) if cwd.starts_with(home.as_str()) => format!("~{}", &cwd[home.len()..]),
            _ => cwd.to_owned(),
        }
    }

    fn show(&mut self, indexing: bool) {
        let now = now_ms();
        let entries = (self.hits.iter().enumerate())
            .map(|(i, hit)| {
                let (title, hits) = match hit.title.trim() {
                    "" => (UNTITLED.to_owned(), Vec::new()),
                    _ => (hit.title.clone(), chars_in(&hit.title, &hit.title_matches)),
                };
                let mut detail = vec![hit.harness.display_name().to_owned()];
                detail.extend(hit.cwd.as_deref().map(|c| self.place(c)));
                detail.push(ago(now, hit.last_ms));
                if hit.session.is_some() {
                    detail.push("open".into());
                } else if hit.archived.is_some() {
                    detail.push("archived".into());
                }
                Entry::new(i, title).detail(detail.join(" · ")).hits(hits)
            })
            .collect();
        self.list.set_entries(entries);
        self.list.empty = "No past session matches".into();
        let n = self.hits.len();
        let mut status = match n {
            1 => "1 session".to_owned(),
            n => format!("{n} sessions"),
        };
        if indexing {
            status.push_str(" · still reading the history, older ones may be missing");
        }
        self.list.status = Some(status);
    }

    fn open(&mut self, at: usize, out: &mut Out) {
        let Some(hit) = self.hits.get(at) else {
            return;
        };
        match continuation(hit) {
            Err(why) => self.list.status = Some(why),
            Ok(Continue::Show(session)) => {
                out.ui(Ui::Close);
                out.ui(Ui::Select(Item::Session(session)));
            }
            Ok(Continue::Restore(session)) => {
                let id = out.act(Action::Restore { session });
                self.sent = Some((id, Some(session)));
                self.list.status = Some("Restoring…".into());
            }
            Ok(Continue::Resume {
                harness,
                native_id,
                cwd,
            }) => {
                let id = out.act(Action::NewSession {
                    parent: None,
                    cwd,
                    harness,
                    resume: Some(native_id),
                    fork: false,
                    ask_approvals: false,
                    model: None,
                    effort: None,
                    mode: None,
                    last_picked: false,
                });
                self.sent = Some((id, None));
                self.list.status = Some("Starting…".into());
            }
        }
    }
}

impl View for History {
    fn title(&self, _: &Ctx) -> String {
        "Search past sessions".to_owned()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let theme = ctx.theme;
        let preview = |e: &Entry<usize>, area: Rect, buf: &mut Buffer| {
            let Some(hit) = self.hits.get(e.value) else {
                return;
            };
            let mut lines = vec![Line::from(Span::styled(e.text.clone(), theme.strong()))];
            if let Some(cwd) = &hit.cwd {
                lines.push(Line::from(Span::styled(self.place(cwd), theme.muted())));
            }
            if let Some(counts) = hit.counts {
                lines.push(Line::from(Span::styled(
                    format!(
                        "{} prompts · {} replies · {} tool calls",
                        counts.prompts, counts.replies, counts.tool_calls
                    ),
                    theme.faint(),
                )));
            }
            if let Some(snippet) = &hit.snippet {
                lines.push(Line::default());
                let who = if snippet.user { "You" } else { "Agent" };
                lines.push(Line::from(Span::styled(who, theme.accent())));
                let at = chars_in(&snippet.text, &snippet.matches);
                let spans: Vec<Span> = (snippet.text.chars().enumerate())
                    .map(|(i, c)| {
                        let style = if at.contains(&i) {
                            theme.strong()
                        } else {
                            theme.text()
                        };
                        Span::styled(c.to_string(), style)
                    })
                    .collect();
                lines.push(Line::from(spans));
            }
            if !hit.missing.is_empty() {
                lines.push(Line::default());
                lines.push(Line::from(Span::styled(
                    format!("Doesn't have: {}", hit.missing.join(" ")),
                    theme.faint(),
                )));
            }
            if !hit.resume_command.is_empty() {
                lines.push(Line::default());
                lines.push(Line::from(Span::styled(
                    hit.resume_command.clone(),
                    theme.faint(),
                )));
            }
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .render(area, buf);
        };
        self.list.render(theme, area, buf, Some(&preview));
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose if self.sent.is_none() => {
                if let Some(at) = self.list.selected().copied() {
                    self.open(at, out);
                }
            }
            Outcome::Typed => self.ask(out),
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, out: &mut Out) -> bool {
        self.list.paste(text);
        self.ask(out);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.waiting && matches!(req, FetchReq::SearchHistory { .. }) {
            self.asked = Some(id);
            self.waiting = false;
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        if self.asked != Some(id) {
            return;
        }
        match body {
            Ok(FetchBody::SearchHistory { hits, indexing }) => {
                self.hits = hits.clone();
                self.show(*indexing);
            }
            Ok(_) | Err(FetchError::Superseded {}) => {}
            Err(e) => self.list.status = Some(format!("Can't search: {}", fetch_error(e))),
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((sent, shows)) = self.sent else {
            return;
        };
        if sent != id {
            return;
        }
        self.sent = None;
        match result {
            ActResult::Done { created, .. } => {
                let session = match created {
                    Some(Created::Session { session }) => Some(*session),
                    _ => shows,
                };
                out.ui(Ui::Close);
                if let Some(session) = session {
                    out.ui(Ui::Select(Item::Session(session)));
                }
            }
            ActResult::Rejected { reason } => {
                let why = rampant_view::actions::draft::describe(reason);
                out.message(Tone::Plain, format!("Can't continue it: {why}"));
                self.list.status = Some(why);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Effect;
    use crate::pickers::list::tests::{draw, type_in};
    use crate::pickers::testing::Parts;
    use crate::testing::sid;
    use rampant_protocol::HistorySnippet;

    fn hit(title: &str, session: Option<SessionId>, cwd: Option<&str>) -> HistoryHit {
        HistoryHit {
            harness: Harness::Claude,
            native_id: format!("n-{title}"),
            title: title.into(),
            title_matches: vec![(0, 3)],
            cwd: cwd.map(str::to_owned),
            last_ms: now_ms() - 120_000,
            snippet: Some(HistorySnippet {
                user: true,
                text: "please fix the flaky test".into(),
                matches: vec![(17, 22)],
                message: Some(4),
                find: Vec::new(),
            }),
            missing: Vec::new(),
            session,
            archived: None,
            path: String::new(),
            profile: None,
            counts: None,
            resume_command: "claude --resume n".into(),
            no_fork: None,
        }
    }

    fn sent(out: &Out) -> Vec<FetchReq> {
        (out.effects.iter())
            .filter_map(|e| match e {
                Effect::Fetch(req) => Some(req.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_keystroke_searches_and_only_the_latest_answer_shows() {
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let mut history = History::new(None, &mut out);
        let reqs = sent(&out);
        assert_eq!(
            reqs,
            [FetchReq::SearchHistory {
                query: String::new(),
                limit: LIMIT,
                profile: None
            }]
        );
        history.fetch_sent(FetchId(1), &reqs[0]);
        let mut out = Out::default();
        type_in(&mut history.list, "f");
        history.ask(&mut out);
        history.fetch_sent(FetchId(2), &sent(&out)[0]);
        let answer = |hits| {
            Ok(FetchBody::SearchHistory {
                hits,
                indexing: false,
            })
        };
        // The first answer is stale.
        history.fetched(
            &ctx,
            FetchId(1),
            &answer(vec![hit("old", None, None)]),
            &mut out,
        );
        assert!(history.hits.is_empty());
        history.fetched(
            &ctx,
            FetchId(2),
            &answer(vec![
                hit("fix flaky", Some(sid(1)), Some("/code/a")),
                hit("other", None, None),
            ]),
            &mut out,
        );
        assert_eq!(history.list.len(), 2);
        let text = draw(110, 10, |area, buf| history.render(&ctx, area, buf));
        assert!(
            text.contains("› fix flaky  Claude Code · /code/a · 2m ago · open"),
            "{text}"
        );
        assert!(text.contains("please fix the flaky test"), "{text}");
        assert!(text.contains("2 sessions"), "{text}");
    }

    #[test]
    fn continuing_shows_restores_or_resumes() {
        let mut shown = hit("a", Some(sid(1)), None);
        assert_eq!(continuation(&shown), Ok(Continue::Show(sid(1))));
        shown.session = None;
        shown.archived = Some(sid(2));
        assert_eq!(continuation(&shown), Ok(Continue::Restore(sid(2))));
        shown.archived = None;
        assert!(continuation(&shown).is_err());
        shown.cwd = Some("/code".into());
        let Ok(Continue::Resume { cwd, native_id, .. }) = continuation(&shown) else {
            panic!()
        };
        assert_eq!((cwd.as_str(), native_id.as_str()), ("/code", "n-a"));
    }

    #[test]
    fn a_resumed_session_shows_once_it_starts() {
        let parts = Parts::default();
        let ctx = parts.ctx();
        let mut out = Out::default();
        let mut history = History::new(None, &mut out);
        history.hits = vec![hit("old work", None, Some("/code"))];
        history.show(false);
        let mut out = Out::default();
        history.open(0, &mut out);
        let Some(Effect::Act { id, action }) = out.effects.first().cloned() else {
            panic!("{:?}", out.effects)
        };
        assert!(
            matches!(action, Action::NewSession { resume: Some(ref n), .. } if n == "n-old work")
        );
        let mut out = Out::default();
        let done = ActResult::Done {
            created: Some(Created::Session { session: sid(7) }),
            draft_rev: None,
        };
        history.acked(&ctx, id, &done, &mut out);
        assert!(matches!(out.ui[..], [Ui::Close, Ui::Select(Item::Session(s))] if s == sid(7)));
    }

    #[test]
    fn the_palette_opens_it_searching_the_profile() {
        let mut app = crate::app::tests::connected(crate::app::tests::rows());
        let effects = crate::pickers::testing::run(&mut app, "search");
        let asked = effects.iter().any(|e| {
            matches!(e, Effect::Fetch(FetchReq::SearchHistory { query, limit: LIMIT, .. }) if query.is_empty())
        });
        assert!(asked, "{effects:?}");
        let text = crate::screen(&app, 120, 30);
        assert!(text.contains("Search past sessions"), "{text}");
    }
}
