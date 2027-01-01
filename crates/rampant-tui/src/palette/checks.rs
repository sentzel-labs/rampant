//! "Checks…" from the palette: the chats whose check rounds reached the
//! cap, to retry or dismiss, and each project's quarantined tests, to
//! release. Sending a chat that needs you a prompt retries it too, with
//! that prompt as the note.

use std::collections::HashMap;

use rampant_model::SessionId;
use rampant_protocol::{
    Action, AttentionReason, FetchBody, FetchError, FetchId, FetchReq, ProjectId,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::pickers::list::{Entry, FuzzyList, Outcome};
use crate::views::{Ctx, Key, Out, Ui, View};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Retry(SessionId),
    Dismiss(SessionId),
    Release {
        project: ProjectId,
        check: String,
        test: String,
    },
}

/// The rows of the chats that need you for their checks.
fn stuck(ctx: &Ctx) -> Vec<Entry<Choice>> {
    let mut out = Vec::new();
    for agent in ctx.sidebar.agents() {
        let Some(AttentionReason::ChecksNeedYou { check, rounds }) =
            agent.effective.as_ref().map(|e| &e.reason)
        else {
            continue;
        };
        let detail = format!("{check} failed {rounds} rounds in a row");
        out.push(
            Entry::new(
                Choice::Retry(agent.id),
                format!("Retry checks · {}", agent.title),
            )
            .detail(detail.clone())
            .group("Needs you"),
        );
        out.push(
            Entry::new(
                Choice::Dismiss(agent.id),
                format!("Dismiss · {}", agent.title),
            )
            .detail(detail)
            .group("Needs you"),
        );
    }
    out
}

pub struct Checks {
    list: FuzzyList<Choice>,
    /// The quarantine fetches asked, then sent, with the project's name.
    asked: Vec<(FetchReq, ProjectId, String)>,
    sent: HashMap<FetchId, (ProjectId, String)>,
    quarantined: Vec<Entry<Choice>>,
}

impl Checks {
    pub fn new() -> Self {
        let mut list = FuzzyList::new("› ", "Find a chat or test…");
        list.empty = "No chat needs you for its checks, and no test is quarantined".into();
        Self {
            list,
            asked: Vec::new(),
            sent: HashMap::new(),
            quarantined: Vec::new(),
        }
    }

    fn fill(&mut self, ctx: &Ctx) {
        let mut entries = stuck(ctx);
        entries.extend(self.quarantined.iter().cloned());
        self.list.set_entries(entries);
    }
}

impl Default for Checks {
    fn default() -> Self {
        Self::new()
    }
}

impl View for Checks {
    fn title(&self, _: &Ctx) -> String {
        "Checks".to_owned()
    }

    fn opened(&mut self, ctx: &Ctx, out: &mut Out) {
        for p in &ctx.sidebar.projects {
            let req = FetchReq::Quarantine {
                project: p.id.clone(),
            };
            self.asked.push((req.clone(), p.id.clone(), p.name.clone()));
            out.fetch(req);
        }
        self.fill(ctx);
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        self.list.render(ctx.styles, area, buf, None);
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        Some(self.list.cursor(area))
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        match self.list.key(key.pressed) {
            Outcome::Cancel => out.ui(Ui::Close),
            Outcome::Chose => match self.list.selected().cloned() {
                Some(Choice::Retry(session)) => {
                    out.act(Action::RetryChecks {
                        session,
                        note: None,
                    });
                    out.ui(Ui::Close);
                }
                Some(Choice::Dismiss(session)) => {
                    out.act(Action::DismissChecks { session });
                    out.ui(Ui::Close);
                }
                Some(choice @ Choice::Release { .. }) => {
                    let Choice::Release {
                        project,
                        check,
                        test,
                    } = choice.clone()
                    else {
                        unreachable!()
                    };
                    out.act(Action::ReleaseQuarantine {
                        project,
                        check,
                        test: test.clone(),
                    });
                    out.message(crate::status::Tone::Plain, format!("Released {test}"));
                    self.quarantined.retain(|e| e.value != choice);
                    self.fill(ctx);
                }
                None => {}
            },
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
        if let Some(at) = self.asked.iter().position(|(r, ..)| r == req) {
            let (_, project, name) = self.asked.remove(at);
            self.sent.insert(id, (project, name));
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        _: &mut Out,
    ) {
        let Some((project, name)) = self.sent.remove(&id) else {
            return;
        };
        if let Ok(FetchBody::Quarantine { tests }) = body {
            self.quarantined.extend(tests.iter().map(|t| {
                Entry::new(
                    Choice::Release {
                        project: project.clone(),
                        check: t.check.clone(),
                        test: t.test.clone(),
                    },
                    t.test.clone(),
                )
                .detail(format!("{} · release from quarantine", t.check))
                .group(format!("Quarantined in {name}"))
            }));
            self.fill(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use rampant_keymap::Cmd;
    use rampant_protocol::{
        AttentionRank, AttentionReason, EffectiveAttention, FetchBody, FetchReq, ProjectId,
        QuarantinedTest, Row, SessionStatus,
    };

    use super::*;
    use crate::testing::{project, session, sid, worktree};
    use crate::worktree::tests::Harness;

    fn stuck_session() -> Row {
        let mut row = session(1, Some(("p1", "/a")), "fixer", SessionStatus::Idle {});
        if let Row::Session(s) = &mut row {
            s.effective_attention = Some(EffectiveAttention {
                rank: AttentionRank::NeedsYou,
                reason: AttentionReason::ChecksNeedYou {
                    check: "lint".into(),
                    rounds: 3,
                },
                cause_id: "checks".into(),
                cause_ms: 1,
            });
        }
        row
    }

    fn open(h: &mut Harness) {
        h.command(Cmd::CommandPalette);
        let _ = h.asked(|r| matches!(r, FetchReq::Watches { .. }));
        h.typed("checks");
        h.enter();
        h.reply(
            |r| matches!(r, FetchReq::Quarantine { .. }),
            FetchBody::Quarantine {
                tests: vec![QuarantinedTest {
                    check: "test".into(),
                    test: "t::flaky".into(),
                    since_ms: 0,
                }],
            },
        );
    }

    #[test]
    fn a_chat_that_needs_you_is_retried_from_the_palette() {
        let mut h = Harness::of(vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
            stuck_session(),
        ]);
        open(&mut h);
        let screen = h.screen();
        assert!(screen.contains("Retry checks · fixer"), "{screen}");
        assert!(screen.contains("lint failed 3 rounds"), "{screen}");
        assert!(screen.contains("t::flaky"), "{screen}");
        h.typed("retry");
        h.enter();
        let (_, action) = h.sent(|a| matches!(a, Action::RetryChecks { .. }));
        assert_eq!(
            action,
            Action::RetryChecks {
                session: sid(1),
                note: None
            }
        );
    }

    #[test]
    fn a_quarantined_test_is_released_from_the_palette() {
        let mut h = Harness::of(vec![
            project("p1", "alpha"),
            worktree("p1", "/a", Some("main"), true),
        ]);
        open(&mut h);
        h.typed("flaky");
        h.enter();
        let (_, action) = h.sent(|a| matches!(a, Action::ReleaseQuarantine { .. }));
        assert_eq!(
            action,
            Action::ReleaseQuarantine {
                project: ProjectId("p1".into()),
                check: "test".into(),
                test: "t::flaky".into(),
            }
        );
        assert_eq!(h.message().as_deref(), Some("Released t::flaky"));
        assert!(!h.screen().contains("release from quarantine"));
    }
}
