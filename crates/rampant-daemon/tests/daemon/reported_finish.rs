//! Which finishes draw attention: a turn whose report goes to the agent
//! that prompted it doesn't, and anything that agent may not act on does.

use crate::support;

use std::fs;
use std::time::Duration;

use rampant_client::TopicHandle;
use rampant_model::SessionId;
use rampant_protocol::{
    ActResult, Action, AttentionReason, Created, Harness, SendMode, SessionStatus, SessionSummary,
    Topic,
};
use support::app::App;
use support::live::Live;

/// Long enough for an alert that shouldn't come to have come.
const SETTLED: Duration = Duration::from_millis(700);

/// A lead and what follows it.
pub(crate) struct Crew {
    pub(crate) live: Live,
    pub(crate) app: App,
    index: TopicHandle,
    pub(crate) lead: SessionId,
    cwd: tempfile::TempDir,
}

fn finished(row: &SessionSummary) -> bool {
    reason(row) == Some(&AttentionReason::TurnCompleted {})
}

/// It finished, and shows so, but nothing asks for the user.
fn quietly(row: &SessionSummary) -> bool {
    row.status == SessionStatus::Idle {}
        && row.completed
        && row.unseen
        && row.effective_attention.is_none()
}

fn reason(row: &SessionSummary) -> Option<&AttentionReason> {
    row.effective_attention.as_ref().map(|a| &a.reason)
}

impl Crew {
    pub(crate) fn new() -> Self {
        let live = Live::new(&["### respond"; 6]);
        let mut app = App::new(&live);
        let index = app.subscribe(Topic::Index {});
        let cwd = tempfile::tempdir().unwrap();
        let mut crew = Self {
            lead: "01JEB6Q8Z3M4N5P6Q7R8S9T0V1".parse().unwrap(),
            live,
            app,
            index,
            cwd,
        };
        crew.lead = crew.agent(None);
        crew
    }

    fn agent(&mut self, parent: Option<SessionId>) -> SessionId {
        match self.app.act(Action::NewSession {
            parent,
            harness: Harness::Claude,
            cwd: self.cwd.path().to_str().unwrap().to_owned(),
            resume: None,
            fork: false,
            ask_approvals: true,
            model: None,
            effort: None,
            mode: None,
            last_picked: false,
        }) {
            ActResult::Done {
                created: Some(Created::Session { session }),
                ..
            } => session,
            other => panic!("{other:?}\n{}", self.live.log()),
        }
    }

    pub(crate) fn worker(&mut self) -> SessionId {
        self.agent(Some(self.lead))
    }

    /// Sends `text` to `to`, from an agent or from the user.
    pub(crate) fn tell(&mut self, to: SessionId, text: &str, from: Option<SessionId>) {
        self.tell_as(to, text, from, false);
    }

    fn tell_as(&mut self, to: SessionId, text: &str, from: Option<SessionId>, no_report: bool) {
        self.act(Action::Send {
            attachments: Vec::new(),
            session: to,
            text: text.into(),
            mode: SendMode::Steer,
            consumes_draft_rev: None,
            from,
            no_report,
        });
    }

    #[track_caller]
    pub(crate) fn act(&mut self, action: Action) {
        let result = self.app.act(action);
        assert!(
            matches!(result, ActResult::Done { .. }),
            "{result:?}\n{}",
            self.live.log()
        );
    }

    #[track_caller]
    pub(crate) fn row(
        &mut self,
        of: SessionId,
        what: &str,
        cond: impl Fn(&SessionSummary) -> bool,
    ) {
        let index = self.index;
        let came = (self.app).holds_within(support::TIMEOUT, |app| {
            app.summary(index, of).is_some_and(|s| cond(&s))
        });
        assert!(
            came,
            "timed out waiting for {what}: {:#?}\n{}",
            self.app.summary(index, of),
            self.live.log()
        );
    }

    /// What the database says became of `of`'s finish.
    fn state(&self, of: SessionId) -> Option<String> {
        self.live
            .env
            .db()
            .query_row(
                "SELECT state FROM reported_finishes WHERE session_id = ?1",
                [of.to_string()],
                |r| r.get(0),
            )
            .ok()
    }

    #[track_caller]
    fn becomes(&mut self, of: SessionId, state: &str) {
        support::wait_until(&format!("the finish to be {state}"), || {
            self.state(of).as_deref() == Some(state)
        });
    }

    /// Applies what rampantd says for a while.
    fn settle(&mut self) {
        self.app.holds_within(SETTLED, |_| false);
    }

    /// How often `of` raised an alert.
    fn alerts(&self, of: SessionId) -> usize {
        self.app.raised.iter().filter(|s| **s == of).count()
    }

    /// Restarts rampantd, running `down` meanwhile, and connects again.
    pub(crate) fn restart(&mut self, down: impl FnOnce(&Live)) {
        self.live.kill9();
        down(&self.live);
        self.live.start();
        self.app = App::new(&self.live);
        self.index = self.app.subscribe(Topic::Index {});
    }

    fn archive(&mut self, session: SessionId) {
        self.act(Action::Archive {
            session,
            force: true,
        });
    }
}

fn lose_cache(live: &Live) {
    let dir = &live.env.paths.data_dir;
    for name in ["cache.sqlite", "cache.sqlite-wal", "cache.sqlite-shm"] {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// The report of a worker's turn reaches its lead, so the finish shows but
/// asks for nobody; the turn the report starts is the lead's own finish,
/// which alerts. It stays quiet over a restart and without the cache.
#[test]
fn a_finish_reported_to_the_lead_is_quiet_and_the_lead_s_own_alerts() {
    let mut crew = Crew::new();
    let (lead, worker) = (crew.lead, crew.worker());
    crew.tell(worker, "done build", Some(lead));
    crew.row(lead, "the lead's own finish", finished);
    crew.becomes(worker, "taken");
    crew.row(worker, "the worker's quiet finish", quietly);
    crew.settle();
    assert_eq!((crew.alerts(worker), crew.alerts(lead)), (0, 1));

    crew.restart(lose_cache);
    crew.row(lead, "the lead's finish, still unread", finished);
    crew.row(worker, "the finish, still quiet", quietly);
    crew.settle();
    crew.row(worker, "the finish, quiet once settled", quietly);
    assert_eq!((crew.alerts(worker), crew.alerts(lead)), (0, 0));
}

/// What a worker needs of the user alerts as for any agent.
#[test]
fn a_worker_s_approval_question_and_failure_alert() {
    let mut crew = Crew::new();
    let lead = crew.lead;
    type Wanted = fn(&AttentionReason) -> bool;
    let asks: [(&str, Wanted); 3] = [
        ("approval", |r| {
            matches!(r, AttentionReason::Approval { .. })
        }),
        ("question", |r| matches!(r, AttentionReason::Question {})),
        ("fail", |r| matches!(r, AttentionReason::TurnFailed { .. })),
    ];
    let workers: Vec<_> = asks
        .iter()
        .map(|(prompt, _)| {
            let worker = crew.worker();
            crew.tell(worker, prompt, Some(lead));
            worker
        })
        .collect();
    for (&worker, (prompt, wanted)) in workers.iter().zip(asks) {
        crew.row(worker, prompt, |s| reason(s).is_some_and(wanted));
    }
    crew.settle();
    for (&worker, (prompt, _)) in workers.iter().zip(asks) {
        assert_eq!(crew.alerts(worker), 1, "{prompt}");
    }
}

/// A turn nobody is told of alerts: the user's own, one of an agent that
/// asked for no report, and one whose prompt names no sender, as the first
/// of an agent started with `--detach`.
#[test]
fn a_worker_s_finish_that_is_reported_to_nobody_alerts() {
    let mut crew = Crew::new();
    let (lead, worker) = (crew.lead, crew.worker());
    crew.tell(worker, "done one", Some(lead));
    crew.becomes(worker, "taken");
    crew.tell(worker, "done two", None);
    crew.row(worker, "the finish of the user's turn", finished);
    crew.tell_as(worker, "done three", Some(lead), true);
    crew.app.wait("an alert for each of them", |app| {
        app.raised.iter().filter(|s| **s == worker).count() == 2
    });
    crew.row(worker, "the unreported finish", finished);
}

/// rampantd goes away with the report queued: the next one follows it.
#[test]
fn a_report_on_its_way_is_followed_after_a_restart() {
    let mut crew = Crew::new();
    let (lead, worker) = (crew.lead, crew.worker());
    crew.tell(lead, "work", None);
    let id = lead.to_string();
    support::wait_until("the lead's turn to run", || {
        matches!(
            crew.live.live_state(&id).turn,
            rampant_model::TurnState::Running { .. }
        )
    });
    crew.tell(worker, "done build", Some(lead));
    crew.becomes(worker, "sent");
    crew.restart(|_| {});
    crew.row(worker, "the quiet finish", quietly);
    crew.settle();
    assert_eq!(crew.state(worker).as_deref(), Some("sent"));
    // Lost later on, it is unread, but what arose before this rampantd
    // started raises no alert.
    crew.archive(lead);
    crew.row(worker, "the finish nobody hears of", finished);
    crew.settle();
    assert_eq!(crew.alerts(worker), 0);
}
