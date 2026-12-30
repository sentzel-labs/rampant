//! A former checkout's card (Enter on its sidebar line): what happened to
//! the worktree its conversations were left in, where it was, and the way
//! back ([`rampant_view::sidebar::former`]), as the desktop app's card in
//! the composer's place offers: restore it from its snapshot at once,
//! recreate it from its branch or archive the sessions there after a
//! question, or copy its path.

use rampant_protocol::WorktreeRef;
use rampant_view::sidebar::former::{self, Recovery};

use super::Do;
use crate::attention::sheet::{Act, Entry, Sheet, Source};
use crate::shell::Pick;
use crate::views::{Ctx, View};

pub struct Former {
    pub worktree: WorktreeRef,
}

pub fn open(worktree: WorktreeRef) -> Box<dyn View> {
    Box::new(Sheet::new(Former { worktree }))
}

/// What picking `option` has the shell do.
fn pick(option: &Recovery, name: &str) -> Pick {
    match option.clone() {
        Recovery::Recreate(worktree, branch) => {
            Pick::Work(Box::new(Do::Recreate { worktree, branch }))
        }
        Recovery::Restore(worktree, snapshot) => Pick::Work(Box::new(Do::Restore {
            project: worktree.project.clone(),
            snapshot,
            name: name.to_owned(),
            former: Some(worktree),
        })),
        Recovery::Archive(_, ids) => Pick::Archive(ids),
    }
}

impl Source for Former {
    fn title(&self, ctx: &Ctx) -> String {
        match former::find(ctx.sidebar, &self.worktree) {
            Some(f) => former::notice_copy(f, &[], None).title.to_owned(),
            None => "Former checkout".to_owned(),
        }
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let theme = ctx.theme;
        let Some(f) = former::find(ctx.sidebar, &self.worktree) else {
            return vec![Entry::text(
                "The project lists this checkout again.",
                theme.muted(),
            )];
        };
        let can_act = ctx.sync.state().can_act();
        let options = former::options(ctx.sidebar, &self.worktree, f, can_act);
        let copy = former::notice_copy(f, &options, None);
        let name = (f.branch.clone()).unwrap_or_else(|| basename(&f.path));
        let mut out = vec![
            Entry::text(copy.title, theme.strong()),
            Entry::text(rampant_view::paths::tilde(&f.path), theme.muted()),
        ];
        for line in crate::attention::wrap(&copy.detail, crate::attention::WIDTH) {
            out.push(Entry::text(line, theme.text()));
        }
        out.push(Entry::blank());
        // Bringing the checkout back is the way on, so it comes first.
        for option in &options {
            let act = match option.asks_first() {
                false => Act::Pick(pick(option, &name)),
                true => {
                    let question = former::notice_copy(f, &options, Some(option)).detail;
                    let mut entries: Vec<Entry> =
                        (crate::attention::wrap(&question, crate::attention::WIDTH).into_iter())
                            .map(|l| Entry::text(l, theme.text()))
                            .collect();
                    entries.push(Entry::blank());
                    entries.push(
                        Entry::text(option.confirm_label(), theme.accent())
                            .act(Act::Pick(pick(option, &name))),
                    );
                    Act::Choose(copy.title.to_owned(), entries)
                }
            };
            out.push(Entry::text(option.label(f), theme.accent()).act(act));
        }
        out.push(Entry::text("Copy path", theme.text()).act(Act::Copy {
            text: f.path.clone(),
            what: "the path".to_owned(),
        }));
        out
    }
}

fn basename(path: &str) -> String {
    (path.trim_end_matches('/').rsplit('/').next())
        .unwrap_or(path)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};
    use rampant_protocol::{Action, FormerCheckout, ProjectId, Row, SessionStatus};

    use crate::app::Focus;
    use crate::testing::{project, session, sid, worktree};
    use crate::worktree::tests::Harness;

    /// Project alpha, whose worktree `/gone` on `topic` was removed with
    /// a snapshot, or whose folder went missing; sessions 1 and 2 were
    /// left in it.
    fn left(removed: bool) -> Harness {
        let mut rows = vec![
            project("p1", "alpha"),
            worktree("p1", "/alpha", Some("main"), true),
            session(1, None, "one", SessionStatus::Idle {}),
            session(2, None, "two", SessionStatus::Idle {}),
        ];
        for row in &mut rows {
            match row {
                Row::Project(p) => p.former.push(FormerCheckout {
                    path: "/gone".into(),
                    branch: Some("topic".into()),
                    available: false,
                    removed,
                    can_recreate: !removed,
                    snapshot: removed.then(|| "refs/rampant/removed/topic-1".into()),
                    sessions: vec![sid(1), sid(2)],
                }),
                Row::Session(s) => {
                    s.cwd = "/gone".into();
                    s.project = Some(ProjectId("p1".into()));
                }
                _ => {}
            }
        }
        let mut h = Harness::of(rows);
        h.app.focus = Focus::Sidebar;
        let at = (h.app.sidebar.rows().iter())
            .position(|r| matches!(r.key, crate::sidebar::RowKey::Former(_)))
            .expect("a former checkout's line");
        h.app.sidebar.first();
        for _ in 0..at {
            h.key(KeyCode::Down, KeyModifiers::NONE);
        }
        assert!(matches!(
            h.app.sidebar.cursor(),
            Some(crate::sidebar::RowKey::Former(_))
        ));
        h
    }

    #[test]
    fn enter_on_a_removed_checkout_restores_it_at_once() {
        let mut h = left(true);
        h.enter();
        let screen = h.screen();
        for want in [
            "Worktree removed",
            "Restore it to send a follow-up.",
            "Restore worktree",
            "Archive both…",
            "Copy path",
        ] {
            assert!(screen.contains(want), "{want}:\n{screen}");
        }
        h.enter();
        let (_, action) = h.sent(|a| matches!(a, Action::RestoreWorktree { .. }));
        assert_eq!(
            action,
            Action::RestoreWorktree {
                project: ProjectId("p1".into()),
                snapshot: "refs/rampant/removed/topic-1".into(),
            }
        );
    }

    #[test]
    fn recreating_a_missing_checkout_asks_first() {
        let mut h = left(false);
        h.enter();
        assert!(h.screen().contains("Recreate it from its branch"));
        h.enter();
        let screen = h.screen();
        assert!(
            screen.contains("Check out topic here again? Only committed files will be available."),
            "{screen}"
        );
        assert!(h.acts.is_empty());
        h.enter();
        let (id, action) = h.sent(|a| matches!(a, Action::RecreateWorktree { .. }));
        assert!(matches!(
            action,
            Action::RecreateWorktree { branch, worktree } if branch == "topic" && worktree.path == "/gone"
        ));
        h.ack(id, crate::worktree::tests::done(None));
        assert_eq!(h.message().as_deref(), Some("Checkout recreated"));
    }

    #[test]
    fn a_checkout_brought_back_sends_the_prompt_first_in_its_queue() {
        use rampant_client::{Event, TopicHandle};
        use rampant_protocol::{ServerMsg, SubId, Topic, TopicSnapshot};
        let mut h = left(false);
        // Session 2's chat is open, a prompt queued in it.
        let topic = Topic::Live { session: sid(2) };
        let handle = TopicHandle(50);
        h.app.sync.hold(topic.clone());
        h.app.sync.subscribed(topic, handle);
        let sub = SubId(50);
        h.app.sync.apply(Event::Resubscribed { handle, sub });
        let mut live = crate::chat::tests::live();
        live.queued = vec![rampant_protocol::QueuedPrompt {
            action: "01JEB6Q8Z3M4N5P6Q7R8S9T307"
                .parse::<rampant_model::ActionId>()
                .unwrap(),
            text: "go on".into(),
            attachments: Vec::new(),
            mode: rampant_protocol::SendMode::Queue,
            queued_ms: 0,
            source: None,
            editable: true,
        }];
        h.app.sync.apply(Event::Topic {
            handle,
            msg: ServerMsg::Snapshot {
                sub,
                seq: 0,
                body: TopicSnapshot::Live {
                    live: Box::new(live),
                },
            },
        });
        h.enter();
        h.enter();
        h.enter();
        let (id, _) = h.sent(|a| matches!(a, Action::RecreateWorktree { .. }));
        assert!(h.acts.is_empty());
        h.ack(id, crate::worktree::tests::done(None));
        let (_, send) = h.sent(|a| matches!(a, Action::SendQueuedNow { .. }));
        assert_eq!(
            send,
            Action::SendQueuedNow {
                session: sid(2),
                prompt: "01JEB6Q8Z3M4N5P6Q7R8S9T307"
                    .parse::<rampant_model::ActionId>()
                    .unwrap(),
            }
        );
    }

    #[test]
    fn archiving_the_sessions_left_asks_first() {
        let mut h = left(true);
        h.enter();
        h.key(KeyCode::Down, KeyModifiers::NONE);
        h.enter();
        assert!(
            h.screen()
                .contains("Archive 2 sessions from this checkout?")
        );
        h.enter();
        let archived = (h.acts.iter())
            .filter(|(_, a)| matches!(a, Action::Archive { .. }))
            .count();
        assert_eq!(archived, 2);
    }
}
