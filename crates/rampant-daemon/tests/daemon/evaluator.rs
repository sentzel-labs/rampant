//! Independent evaluators end to end: a real rampantd starting a fresh
//! fake-claude session to judge a worktree's change after the worker's
//! turn, and keeping its verdict in the evidence.
//!
//! fake-claude's `say` turn replies with the rest of the prompt. The
//! evaluator's prompt ends with the task, the worker's first prompt, after
//! rampant's note, so a worker told `say VERDICT: …` makes its evaluator
//! answer with that verdict.

use std::fs;
use std::time::Duration;

use rampant_model::SessionId;
use rampant_protocol::{ActResult, Action, Created, FetchBody, FetchReq, Verdict};
use support::app::App;
use support::wait_until;

use crate::checks::Fixture;
use crate::support;

/// Long enough for an evaluator that shouldn't start to have started.
const SETTLED: Duration = Duration::from_millis(800);

/// The evaluators of the fixture's worktree and their verdicts, oldest
/// first.
fn evaluations(fx: &Fixture) -> Vec<(String, Option<String>, String)> {
    let db = fx.live.env.db();
    let mut stmt = db
        .prepare(
            "SELECT evaluator_session, verdict, reasons FROM evaluations \
             ORDER BY started_ms, id",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn verdicts(fx: &Fixture) -> Vec<Option<String>> {
    evaluations(fx).into_iter().map(|(_, v, _)| v).collect()
}

/// What the fake-claudes read, all of them.
fn received(fx: &Fixture) -> Vec<String> {
    (0..8)
        .filter_map(|n| fs::read_to_string(fx.live.fake.path().join(format!("received-{n}"))).ok())
        .collect()
}

/// The prompts the evaluator sent `session`, in order.
fn fed_back(fx: &Fixture, session: SessionId) -> Vec<String> {
    let db = fx.live.env.db();
    let mut stmt = db
        .prepare(
            "SELECT text FROM prompts WHERE session_id = ?1 AND source LIKE '%Evaluator%' \
             ORDER BY queued_at",
        )
        .unwrap();
    stmt.query_map([session.to_string()], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// After the worker's turn, an evaluator judges the change and its verdict
/// goes into the evidence; the same tree isn't judged again.
#[test]
fn an_evaluator_approves_after_the_workers_turn() {
    let fx = Fixture::new("review: { evaluator: on }\n");
    let mut app = App::new(&fx.live);
    let worker = fx.agent(
        &mut app,
        "say VERDICT: approve\nThe change does what was asked.",
    );
    wait_until("the verdict", || verdicts(&fx) == [Some("approve".into())]);
    let (evaluator, _, reasons) = evaluations(&fx).remove(0);
    assert_eq!(reasons, "The change does what was asked.");
    assert_ne!(evaluator, worker.to_string());
    let (name, parent): (Option<String>, Option<String>) = fx
        .live
        .env
        .db()
        .query_row(
            "SELECT renamed, parent_session FROM sessions WHERE session_id = ?1",
            [&evaluator],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(name.as_deref(), Some("Evaluator"));
    assert_eq!(parent, None);

    let evidence = match app.fetch(FetchReq::Evidence {
        worktree: fx.worktree(),
    }) {
        Ok(FetchBody::Evidence { evidence }) => evidence,
        other => panic!("{other:?}"),
    };
    let evaluation = evidence
        .evaluation
        .as_ref()
        .expect("the evaluation is in the evidence");
    assert_eq!(evaluation.verdict, Some(Verdict::Approve));
    assert_eq!(evaluation.session.to_string(), evaluator);
    assert!(
        evidence
            .to_markdown()
            .contains("APPROVE by an independent evaluator")
    );

    // Another turn on the same files isn't judged again.
    fx.tell(&mut app, worker, "say nothing changed");
    std::thread::sleep(SETTLED);
    assert_eq!(evaluations(&fx).len(), 1);
}

/// A rejection's reasons go to the worker with `review.feedback`.
#[test]
fn a_rejection_is_told_to_the_worker() {
    let fx = Fixture::new("review: { evaluator: on, feedback: true }\n");
    let mut app = App::new(&fx.live);
    let worker = fx.agent(&mut app, "say VERDICT: reject\nThe test asserts nothing.");
    wait_until("the verdict", || verdicts(&fx) == [Some("reject".into())]);
    wait_until("the reasons to reach the worker", || {
        !fed_back(&fx, worker).is_empty()
    });
    let told = &fed_back(&fx, worker)[0];
    assert!(told.contains("rejected it"), "{told}");
    assert!(told.contains("The test asserts nothing."), "{told}");
}

/// An escalation is kept as such, and without `review.feedback` the
/// worker hears nothing.
#[test]
fn an_escalation_is_kept_and_not_told() {
    let fx = Fixture::new("review: { evaluator: on }\n");
    let mut app = App::new(&fx.live);
    let worker = fx.agent(&mut app, "say VERDICT: escalate\nA product call.");
    wait_until("the verdict", || verdicts(&fx) == [Some("escalate".into())]);
    std::thread::sleep(SETTLED);
    assert!(fed_back(&fx, worker).is_empty());
}

/// On demand, an evaluator runs with the evaluator off, and it sees the
/// task, the evidence and the diff but nothing of the worker's
/// conversation after the task.
#[test]
fn an_evaluator_on_demand_sees_no_worker_transcript() {
    let fx = Fixture::new("");
    let mut app = App::new(&fx.live);
    let worker = fx.agent(&mut app, "say VERDICT: reject\nMissing docs.");
    fx.tell(&mut app, worker, "say WORKER-ONLY-REPLY");
    wait_until("the worker's second reply", || {
        received(&fx)
            .iter()
            .any(|r| r.contains("WORKER-ONLY-REPLY"))
    });
    std::thread::sleep(SETTLED);
    assert!(evaluations(&fx).is_empty(), "the evaluator is off");

    let evaluator = match app.act(Action::EvaluateWorktree {
        worktree: fx.worktree(),
    }) {
        ActResult::Done {
            created: Some(Created::Session { session }),
            ..
        } => session,
        other => panic!("{other:?}\n{}", fx.live.log()),
    };
    wait_until("the verdict", || verdicts(&fx) == [Some("reject".into())]);
    let (session, _, reasons) = evaluations(&fx).remove(0);
    assert_eq!(session, evaluator.to_string());
    assert_eq!(reasons, "Missing docs.");

    // The evaluator's process read one prompt: rampant's note with the
    // evidence and diff, then the task; none of the worker's turns.
    let prompts: Vec<String> = received(&fx)
        .into_iter()
        .filter(|r| r.contains("independent evaluator"))
        .collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    let prompt = &prompts[0];
    assert!(prompt.contains("## Evidence for"), "{prompt}");
    assert!(prompt.contains("+x"), "the diff: {prompt}");
    assert!(prompt.contains("say VERDICT: reject"), "the task: {prompt}");
    assert!(!prompt.contains("WORKER-ONLY-REPLY"), "{prompt}");
    let record = fs::read_to_string(fx.live.fake.path().join("record-1")).unwrap();
    assert!(!record.contains("--resume"), "{record}");
}
