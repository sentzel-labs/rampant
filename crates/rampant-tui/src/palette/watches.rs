//! "Watches…" from the palette, as the desktop app's palette lists them:
//! the profile's watches, paused ones too, each with how it is doing and
//! the chat it checks for, to open that chat.

use rampant_model::SessionId;
use rampant_protocol::{FetchBody, FetchError, FetchId, FetchReq, WatchScope, WatchSummary};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::sidebar::Item;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The fetch of the watches of the profile shown.
pub fn request(ctx: &Ctx) -> FetchReq {
    let profile = (ctx.sync.workspace().and_then(|w| w.profile.clone()))
        .unwrap_or_else(|| rampant_config::IMPLICIT_PROFILE.into());
    FetchReq::Watches {
        scope: WatchScope::Profile { profile },
    }
}

/// How many of `watches` are paused.
pub fn paused(watches: &[WatchSummary]) -> usize {
    (watches.iter())
        .filter(|w| matches!(w.state, rampant_protocol::WatchState::Paused { .. }))
        .count()
}

/// The list's rows of `watches`, paused ones under their own heading.
pub fn entries(ctx: &Ctx, watches: &[WatchSummary]) -> Vec<Entry<SessionId>> {
    let now = rampant_view::sidebar::now_ms();
    let clock = |at: i64| rampant_view::fmt::clock(at, now);
    (watches.iter())
        .map(|w| {
            let (brief, detail, warns) = rampant_view::chat::watch_state::summary(w, clock);
            let parent = (ctx.sidebar.agent(w.session))
                .map_or_else(|| "a chat not shown".to_owned(), |a| a.title.clone());
            let group = match (&w.state, warns) {
                (rampant_protocol::WatchState::Paused { .. }, true) => "Paused, to look at",
                (rampant_protocol::WatchState::Paused { .. }, false) => "Paused",
                _ => "Watching",
            };
            Entry::new(w.session, w.title.clone())
                .detail(format!("{brief} · opens {parent}"))
                .keywords(detail)
                .group(group)
        })
        .collect()
}

pub struct Watches {
    list: FuzzyList<SessionId>,
    asked: Option<FetchReq>,
    sent: Option<FetchId>,
}

impl Watches {
    pub fn new() -> Self {
        let mut list = FuzzyList::new("› ", "Find a watch…");
        list.empty = "Loading watches…".into();
        Self {
            list,
            asked: None,
            sent: None,
        }
    }
}

impl Default for Watches {
    fn default() -> Self {
        Self::new()
    }
}

impl View for Watches {
    fn title(&self, _: &Ctx) -> String {
        "Watches".to_owned()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        let req = request(ctx);
        self.asked = Some(req.clone());
        out.fetch(req);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.theme, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => {
                if let Some(session) = self.list.selected().copied() {
                    out.ui(Ui::Close);
                    out.ui(Ui::Select(Item::Session(session)));
                    out.ui(Ui::FocusMain);
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        self.list.paste(text);
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.asked.as_ref() == Some(req) {
            self.asked = None;
            self.sent = Some(id);
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        _: &mut Out,
    ) {
        if self.sent != Some(id) {
            return;
        }
        self.sent = None;
        match body {
            Ok(FetchBody::Watches { watches }) => {
                self.list.empty = "No watches check for this profile's chats".into();
                self.list.set_entries(entries(ctx, watches));
            }
            Ok(_) => self.list.empty = "rampantd answered with something else".into(),
            Err(e) => self.list.empty = format!("Couldn't list the watches: {e:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use rampant_keymap::Cmd;
    use rampant_protocol::{
        FetchBody, FetchReq, Harness as Agent, Repeat, SessionStatus, WatchId, WatchLifetime,
        WatchPause, WatchState, WatchSummary, WatchTrigger,
    };

    use crate::testing::{project, session, sid, worktree};
    use crate::worktree::tests::Harness;

    fn watch(n: u8, state: WatchState) -> WatchSummary {
        WatchSummary {
            id: WatchId(format!("w{n}")),
            session: sid(n),
            profile: "default".into(),
            title: format!("Crash reports {n}"),
            state,
            trigger: WatchTrigger::New {},
            lifetime: WatchLifetime::Ongoing {},
            repeat: Repeat::Every { every_ms: 900_000 },
            model: Some(rampant_protocol::WatchModel {
                harness: Agent::Claude,
                model: "haiku".into(),
            }),
            created_ms: 0,
            next_ms: None,
            last_attempt_ms: None,
            last_ok_ms: None,
            attempts: 0,
            failures: 0,
            max_runs: None,
            expires_ms: None,
            findings: 0,
            baselined: false,
        }
    }

    fn answer() -> FetchBody {
        let paused = WatchState::Paused {
            reason: WatchPause::User {},
            since_ms: 0,
        };
        FetchBody::Watches {
            watches: vec![watch(1, WatchState::Active {}), watch(2, paused)],
        }
    }

    #[test]
    fn the_palette_lists_the_watches_and_opens_the_chat_one_checks_for() {
        let mut h = Harness::of(vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
            session(1, Some(("p1", "/a")), "triage", SessionStatus::Idle {}),
            session(2, Some(("p1", "/a")), "deploys", SessionStatus::Idle {}),
        ]);
        h.command(Cmd::CommandPalette);
        h.reply(|r| matches!(r, FetchReq::Watches { .. }), answer());
        h.typed("watches");
        let screen = h.screen();
        assert!(screen.contains("Watches…"), "{screen}");
        assert!(screen.contains("1 paused"), "{screen}");
        h.enter();
        h.reply(|r| matches!(r, FetchReq::Watches { .. }), answer());
        let screen = h.screen();
        assert!(screen.contains("Crash reports 1"), "{screen}");
        assert!(screen.contains("opens deploys"), "{screen}");
        h.typed("reports 1");
        h.enter();
        assert!(h.app.overlay.is_none());
        assert_eq!(h.app.here(), Some(crate::sidebar::Item::Session(sid(1))));
    }
}
