//! Independent evaluators (`review.evaluator` in `.rampant.yaml`,
//! `Action::EvaluateWorktree`, `rampant ctl worktree evaluate`): a fresh
//! session that judges a worktree's change from the task, the evidence and
//! the diff alone, never the worker's conversation.
//!
//! With the evaluator on, once an agent's turn in a worktree completes and
//! its turn-end checks passed (or there are none), the check pass calls
//! [`after_turn`]: if the worktree's files, what isn't committed included,
//! differ from its merge base with its base and no evaluation was made of
//! that tree, an evaluator session starts in the worktree. It is its own
//! session, named "Evaluator", with no parent and no history: its one
//! prompt carries the task (its ledger task, else the worker's first
//! prompt), the evidence
//! ([`rampant_protocol::Evidence::to_markdown`]) and the diff against the
//! merge base, and asks for a final `VERDICT: approve|reject|escalate`
//! line with reasons.
//!
//! Read-only as far as the harness allows: Claude's evaluator runs in plan
//! mode, which makes no edits and asks before any tool that changes
//! anything. Pi has no such mode: its evaluator is told to change nothing,
//! and the reward-hacking signals checked after each turn flag what it
//! changes anyway.
//!
//! When the evaluator's turn completes, [`turn_ended`] reads the verdict
//! from its last reply ([`parse_verdict`]; none given counts as
//! `escalate`) and stores it (`0060_evaluations.sql`), per worktree and
//! tree, where the evidence shows it ([`latest`]). A rejection's reasons
//! go to the worker as a prompt with `review.feedback: true`, at most
//! [`MAX_FEEDBACK`] times a worker. The verdict is advice only: nothing
//! here merges, blocks or refuses anything.

use std::path::Path;
use std::sync::Arc;

use rampant_catalog::Tools;
use rampant_config::worktree::Review;
use rampant_model::{
    ActionId, AgentMode, Harness, ItemBody, PromptSource, RampantSource, SessionId,
};
use rampant_protocol::{
    Action, Created, EvidenceEvaluation, ProjectId, Rejection, SendMode, Verdict, WorktreeRef,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Shared;
use crate::publish::global::GlobalMsg;

/// The evaluator session's name in the sidebar.
pub(crate) const NAME: &str = "Evaluator";
/// The most of the diff its prompt carries, in bytes; it can read the rest.
const DIFF_BYTES: usize = 60_000;
/// The most of its reasons kept, in characters.
const REASONS_CHARS: usize = 4_000;
/// The most rejections sent to one worker.
pub(crate) const MAX_FEEDBACK: i64 = 3;

const OPEN: &str = "<rampant-note>";
const CLOSE: &str = "</rampant-note>";

/// What an evaluation judges: a worktree's files at one tree.
struct Target {
    worktree: WorktreeRef,
    head: Option<String>,
    tree: String,
    /// The merge base with the base, and the base's name.
    base: String,
    target: String,
    tools: Tools,
}

/// Whether `session` is an evaluator.
pub(crate) fn is_evaluator(db: &Connection, session: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM evaluations WHERE evaluator_session = ?1)",
        [session],
        |r| r.get(0),
    )
}

/// After `session`'s turn in the worktree at `worktree` of `project`
/// completed and its turn-end checks passed: starts an evaluator if the
/// project has it on and the worktree's tree changed and wasn't evaluated.
pub(crate) fn after_turn(
    shared: &Arc<Shared>,
    session: &str,
    project: &str,
    worktree: &Path,
    review: &Review,
) {
    if !review.evaluator {
        return;
    }
    let worktree = WorktreeRef {
        project: ProjectId(project.to_owned()),
        path: worktree.to_string_lossy().into_owned(),
    };
    let result = (|| -> Result<(), String> {
        let sql = |e: rusqlite::Error| e.to_string();
        // A side chat's turn isn't the worker's.
        if let Ok(id) = session.parse()
            && crate::side_chat::is_side_chat(&shared.db(), id).map_err(sql)?
        {
            return Ok(());
        }
        let Some(target) = target(shared, &worktree)? else {
            return Ok(());
        };
        if unchanged(&target)? || evaluated(&shared.db(), &target).map_err(sql)? {
            return Ok(());
        }
        start(shared, target, Some(session), review)
            .map(drop)
            .map_err(|r| format!("{r:?}"))
    })();
    if let Err(e) = result {
        eprintln!("rampantd: evaluator of {}: {e}", worktree.path);
    }
}

/// [`Action::EvaluateWorktree`]: an evaluator of the worktree now.
pub(crate) fn act(
    shared: &Arc<Shared>,
    _: ActionId,
    action: &Action,
) -> Result<Option<Created>, Rejection> {
    let Action::EvaluateWorktree { worktree } = action else {
        unreachable!("only EvaluateWorktree comes here");
    };
    let internal = |message: String| Rejection::Internal { message };
    let target = target(shared, worktree)
        .map_err(internal)?
        .ok_or(Rejection::NotFound {})?;
    let review = review_of(shared, &target).map_err(internal)?;
    let worker = worker_of(&shared.db(), &worktree.path).map_err(|e| internal(e.to_string()))?;
    let session = start(shared, target, worker.as_deref(), &review)?;
    Ok(Some(Created::Session { session }))
}

/// The project's `review` settings for the checkout of `target`.
fn review_of(shared: &Shared, target: &Target) -> Result<Review, String> {
    let catalog = crate::worktree::catalog_of(shared, &target.worktree.project, None)?
        .ok_or("the project is gone")?;
    let path = Path::new(&target.worktree.path);
    let selected = rampant_worktree::config::current(
        path,
        path,
        &catalog.project.root,
        &shared.settings.config().worktree.defaults,
    )?;
    Ok(selected.project.review.clone())
}

/// The newest session in the worktree that isn't an evaluator or a side
/// chat, as the worker.
fn worker_of(db: &Connection, path: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT session_id FROM sessions WHERE cwd = ?1 AND side_chat_of IS NULL \
         AND session_id NOT IN (SELECT evaluator_session FROM evaluations) \
         ORDER BY created_at DESC LIMIT 1",
        [path],
        |r| r.get(0),
    )
    .optional()
}

fn git(tools: &Tools, dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = tools.command(&tools.git);
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.quotePath=false"])
        .args(args);
    let out = rampant_core::spawn::output(&mut cmd).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The worktree's tree now and its merge base with its base; `None` for
/// the main checkout, a detached one, or one the project doesn't have.
fn target(shared: &Shared, worktree: &WorktreeRef) -> Result<Option<Target>, String> {
    let Some(catalog) = crate::worktree::catalog_of(shared, &worktree.project, None)? else {
        return Ok(None);
    };
    let path = Path::new(&worktree.path);
    let Some(found) = catalog.worktrees.iter().find(|w| w.path == path) else {
        return Ok(None);
    };
    let tools = crate::profile::of_project(shared, &worktree.project)
        .and_then(|profile| crate::worktree::tools_for(shared, &profile))?;
    let Some(target) = rampant_worktree::land::base(&tools, &catalog.project, found) else {
        return Ok(None);
    };
    let (head, tree) = crate::checks::tree(&tools, path);
    let Some(tree) = tree else {
        return Err("cannot read the worktree's tree".into());
    };
    let base = git(&tools, path, &["merge-base", &target, "HEAD"])?
        .trim()
        .to_owned();
    Ok(Some(Target {
        worktree: worktree.clone(),
        head,
        tree,
        base,
        target,
        tools,
    }))
}

/// Whether the worktree's files are its merge base's.
fn unchanged(t: &Target) -> Result<bool, String> {
    let base_tree = git(
        &t.tools,
        Path::new(&t.worktree.path),
        &["rev-parse", &format!("{}^{{tree}}", t.base)],
    )?;
    Ok(base_tree.trim() == t.tree)
}

fn evaluated(db: &Connection, t: &Target) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM evaluations WHERE worktree = ?1 AND tree_id = ?2)",
        params![t.worktree.path, t.tree],
        |r| r.get(0),
    )
}

/// The task of the ledger task the worktree at `path` (or `worker`) runs:
/// its title, body and acceptance criteria.
pub(crate) fn ledger_task(
    db: &Connection,
    path: &str,
    worker: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT title, body, accept FROM ledger_tasks \
             WHERE worktree = ?1 OR (?2 IS NOT NULL AND session_id = ?2) \
             ORDER BY task_id DESC LIMIT 1",
            params![path, worker],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(row.map(|(title, body, accept)| {
        let mut text = format!("# {}\n", title.trim());
        if !body.trim().is_empty() {
            text.push_str(&format!("\n{}\n", body.trim()));
        }
        if !accept.trim().is_empty() {
            text.push_str(&format!("\n## Acceptance criteria\n\n{}\n", accept.trim()));
        }
        text
    }))
}

/// The ledger task of the worktree at `path`, else the worker's first
/// prompt, as the task.
fn task(shared: &Shared, path: &str, worker: Option<&str>) -> String {
    match ledger_task(&shared.db(), path, worker) {
        Ok(Some(task)) => return task,
        Ok(None) => {}
        Err(e) => eprintln!("rampantd: ledger task of {path}: {e}"),
    }
    let first = worker
        .and_then(|w| shared.engine().user_messages(w).ok())
        .and_then(|items| {
            items.into_iter().find_map(|item| match item.body {
                ItemBody::UserMessage { text, source, .. }
                    if !matches!(source, Some(PromptSource::Rampant { .. })) =>
                {
                    Some(text)
                }
                _ => None,
            })
        });
    match first {
        Some(text) if !text.trim().is_empty() => text,
        _ => "(No task was recorded: judge whether the change is sound and complete on its own.)"
            .into(),
    }
}

/// `text` cut to at most `max` bytes at a character boundary, and whether
/// it was.
fn cut(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut at = max;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    (&text[..at], true)
}

/// The evaluator's prompt: rampant's instructions, the evidence and the
/// diff in a note, then the task.
pub(crate) fn prompt(
    harness: Harness,
    task: &str,
    evidence: &str,
    diff: &str,
    target: &str,
    base: &str,
) -> String {
    let (diff, cut_short) = cut(diff, DIFF_BYTES);
    let mode = match harness {
        Harness::Claude => {
            " You are in plan mode: don't call ExitPlanMode, give your verdict as your reply."
        }
        Harness::Pi => "",
    };
    let mut note = format!(
        "You are an independent evaluator of a change another agent made in this checkout, \
         for the task that follows this note. You didn't write it and can't see how it was \
         made: judge it from the task, the evidence rampant recorded, the diff and the code \
         itself.\n\n\
         Stay read-only: read files and run commands that change nothing (git diff, git log, \
         builds and tests that write only build output). Don't edit, create or delete files, \
         commit, or switch branches.{mode}\n\n\
         Decide whether the change does what the task asks, correctly and completely, without \
         weakening tests or checks to pass. End your reply with one line `VERDICT: approve`, \
         `VERDICT: reject` or `VERDICT: escalate` (you can't tell, or a human should decide), \
         then your reasons, one per line.\n\n\
         {evidence}\n\
         ## Diff against `{target}` (merge base `{}`)\n\n",
        base.get(..10).unwrap_or(base)
    );
    if diff.trim().is_empty() {
        note.push_str("No changes.\n");
    } else {
        note.push_str(&format!("~~~~diff\n{}\n~~~~\n", diff.trim_end()));
    }
    if cut_short {
        note.push_str(&format!(
            "\nThe diff is cut at {DIFF_BYTES} bytes: run `git diff {base}` for the rest.\n"
        ));
    }
    note.push_str("\nThe task the agent was given follows this note.");
    format!("{OPEN}\n{}\n{CLOSE}\n\n{task}", note.replace(CLOSE, ""))
}

/// Starts an evaluator of `t` for `worker`'s change, as `review` says.
fn start(
    shared: &Arc<Shared>,
    t: Target,
    worker: Option<&str>,
    review: &Review,
) -> Result<SessionId, Rejection> {
    let internal = |message: String| Rejection::Internal { message };
    let sql = |e: rusqlite::Error| Rejection::Internal {
        message: e.to_string(),
    };
    let path = Path::new(&t.worktree.path);
    let diff = git(
        &t.tools,
        path,
        &["diff", "--no-color", "--no-ext-diff", &t.base, &t.tree],
    )
    .map_err(internal)?;
    let mut evidence =
        crate::evidence::assemble(&shared.db(), &t.worktree.project, &t.worktree.path)
            .map_err(sql)?;
    // What an earlier evaluator thought isn't this one's to see.
    evidence.evaluation = None;
    let harness = review.harness;
    let model = match (harness, &review.provider, &review.model) {
        (Harness::Pi, Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
        (_, _, model) => model.clone(),
    };
    let text = prompt(
        harness,
        &task(shared, &t.worktree.path, worker),
        &evidence.to_markdown(),
        &diff,
        &t.target,
        &t.base,
    );

    let profile = crate::profile::of_project(shared, &t.worktree.project).map_err(internal)?;
    let (session, cwd, profile) = crate::command::allocate(shared, &t.worktree.path, &profile)?;
    let owner = crate::layout::owner_of_dir(shared, Path::new(&cwd)).unwrap_or(None);
    let now = crate::now_ms();
    let action = ActionId(ulid::Ulid::generate());
    {
        let mut db = shared.db();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        crate::command::insert_session(&tx, session, &profile, &cwd, harness, false, now)
            .map_err(sql)?;
        // Plan mode: Claude makes no edits, and asks before what changes
        // anything. Pi has no modes.
        crate::command::start_mode(&tx, session, harness, false, Some(AgentMode::Plan))
            .map_err(sql)?;
        crate::command::start_choices(&tx, session, model.as_deref(), None, action).map_err(sql)?;
        tx.execute(
            "UPDATE sessions SET renamed = ?1, title_claimed = 1 WHERE session_id = ?2",
            params![NAME, session.to_string()],
        )
        .map_err(sql)?;
        // On demand, a tree evaluated before is evaluated again.
        tx.execute(
            "DELETE FROM evaluations WHERE worktree = ?1 AND tree_id = ?2",
            params![t.worktree.path, t.tree],
        )
        .map_err(sql)?;
        tx.execute(
            "INSERT INTO evaluations (project_id, worktree, tree_id, head, worker_session, \
             evaluator_session, harness, model, started_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                t.worktree.project.0,
                t.worktree.path,
                t.tree,
                t.head,
                worker,
                session.to_string(),
                harness.as_str(),
                model,
                now
            ],
        )
        .map_err(sql)?;
        if let Some(owner) = &owner {
            crate::layout::place_new_session(&tx, owner, session).map_err(sql)?;
        }
        crate::command::queue(
            &tx,
            now,
            crate::command::Prompt {
                action_id: action,
                session: &session.to_string(),
                text: &text,
                attachments: &[],
                mode: SendMode::Queue,
                from: Some(PromptSource::Rampant {
                    reason: RampantSource::Evaluator {},
                }),
            },
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
    }
    shared.publish(GlobalMsg::Session(session));
    shared.publish(GlobalMsg::Workspace);
    shared.poke(&session.to_string());
    Ok(session)
}

/// The verdict line's verdict and what follows it on the line.
fn verdict_line(line: &str) -> Option<(Verdict, &str)> {
    let decor = |c: char| matches!(c, '*' | '_' | '`' | '#' | '>' | '-' | ' ' | '\t');
    let line = line.trim_matches(decor);
    let head = line.get(..7)?;
    if !head.eq_ignore_ascii_case("verdict") {
        return None;
    }
    let rest = line[7..].trim_start_matches(decor).strip_prefix(':')?;
    let rest = rest.trim_start_matches(decor);
    let end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let verdict = Verdict::parse(&rest[..end].to_ascii_lowercase())?;
    let more = rest[end..]
        .trim_start_matches(|c: char| decor(c) || matches!(c, ':' | ',' | '.' | ';' | '—' | '–'));
    Some((verdict, more.trim()))
}

/// The verdict of an evaluator's reply, from its last `VERDICT:` line,
/// with the reasons after it (else before it); `None` without one.
pub(crate) fn parse_verdict(reply: &str) -> Option<(Verdict, String)> {
    let lines: Vec<&str> = reply.lines().collect();
    let at = lines.iter().rposition(|l| verdict_line(l).is_some())?;
    let (verdict, same_line) = verdict_line(lines[at])?;
    let mut after: Vec<&str> = Vec::new();
    if !same_line.is_empty() {
        after.push(same_line);
    }
    after.extend(&lines[at + 1..]);
    let mut reasons = after.join("\n").trim().to_owned();
    if reasons.is_empty() {
        reasons = lines[..at].join("\n").trim().to_owned();
    }
    let reasons = match reasons.char_indices().nth(REASONS_CHARS) {
        Some((i, _)) => format!("{}…", &reasons[..i]),
        None => reasons,
    };
    Some((verdict, reasons))
}

/// The evaluator `session`'s turn completed: keeps its verdict, and sends
/// a rejection to the worker if the project asks.
pub(crate) fn turn_ended(shared: &Arc<Shared>, session: &str, review: Option<&Review>) {
    if let Err(e) = try_turn_ended(shared, session, review) {
        eprintln!("rampantd: evaluator {session}: {e}");
    }
}

fn try_turn_ended(
    shared: &Arc<Shared>,
    session: &str,
    review: Option<&Review>,
) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let items = shared.engine().timeline(session, None, usize::MAX)?;
    let reply = items.iter().rev().find_map(|(_, item)| match &item.body {
        ItemBody::AssistantText { text, .. } => Some(text.as_str()),
        _ => None,
    });
    let (verdict, reasons) = reply.and_then(parse_verdict).unwrap_or_else(|| {
        (
            Verdict::Escalate,
            "The evaluator gave no verdict: a human should look.".into(),
        )
    });
    let row: Option<(i64, Option<String>, String)> = shared
        .db()
        .query_row(
            "UPDATE evaluations SET verdict = ?2, reasons = ?3, finished_ms = ?4 \
             WHERE evaluator_session = ?1 AND verdict IS NULL \
             RETURNING id, worker_session, tree_id",
            params![session, verdict.as_str(), reasons, crate::now_ms()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((id, worker, tree)) = row else {
        return Ok(());
    };
    eprintln!("rampantd: evaluator {session}: {}", verdict.as_str());
    let feedback = review.is_some_and(|r| r.feedback);
    if verdict != Verdict::Reject || !feedback {
        return Ok(());
    }
    let Some(worker) = worker else {
        return Ok(());
    };
    let sent: i64 = shared
        .db()
        .query_row(
            "SELECT count(*) FROM evaluations WHERE worker_session = ?1 AND fed_back = 1",
            [&worker],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if sent >= MAX_FEEDBACK {
        return Ok(());
    }
    let live = shared.engine().live(&worker)?;
    let id_of: SessionId = worker.parse().map_err(|_| "bad session id".to_owned())?;
    let text = format!(
        "An independent evaluator reviewed your change (tree `{}`) from the task, the \
         evidence and the diff, without your conversation, and rejected it:\n\n{reasons}\n\n\
         Address what holds up, then end your turn; the change is evaluated again. If you \
         disagree, say why.",
        tree.get(..10).unwrap_or(&tree)
    );
    let delivered = {
        let mut db = shared.db();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        let queued = crate::command::queue_system_prompt(
            &tx,
            &shared.settings.config(),
            &shared.paths,
            &live,
            crate::now_ms(),
            crate::command::SystemPrompt {
                session: id_of,
                action_id: ActionId(ulid::Ulid::generate()),
                text: &text,
                source: &PromptSource::Rampant {
                    reason: RampantSource::Evaluator {},
                },
                mode: SendMode::Queue,
            },
        )
        .map_err(sql)?;
        if queued.is_ok() {
            tx.execute("UPDATE evaluations SET fed_back = 1 WHERE id = ?1", [id])
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
        queued.is_ok()
    };
    if delivered {
        shared.engine().control_changed(&worker);
        shared.poke(&worker);
    }
    Ok(())
}

/// The latest evaluation of the worktree at `path`, for its evidence.
pub(crate) fn latest(db: &Connection, path: &str) -> rusqlite::Result<Option<EvidenceEvaluation>> {
    let row = db
        .prepare_cached(
            "SELECT evaluator_session, harness, model, tree_id, head, verdict, reasons, \
             started_ms, finished_ms FROM evaluations WHERE worktree = ?1 \
             ORDER BY started_ms DESC, id DESC LIMIT 1",
        )?
        .query_row([path], |r| {
            Ok((
                r.get::<_, String>(0)?,
                EvidenceEvaluation {
                    session: SessionId(ulid::Ulid::nil()),
                    harness: r.get(1)?,
                    model: r.get(2)?,
                    tree: r.get(3)?,
                    head: r.get(4)?,
                    verdict: (r.get::<_, Option<String>>(5)?)
                        .as_deref()
                        .and_then(Verdict::parse),
                    reasons: r.get(6)?,
                    started_ms: r.get(7)?,
                    finished_ms: r.get(8)?,
                },
            ))
        })
        .optional()?;
    Ok(row.and_then(|(session, e)| {
        Some(EvidenceEvaluation {
            session: session.parse().ok()?,
            ..e
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_parse_with_their_reasons() {
        let (v, why) = parse_verdict("Looked at it.\n\nVERDICT: approve\nTests cover it.").unwrap();
        assert_eq!((v, why.as_str()), (Verdict::Approve, "Tests cover it."));
        let (v, why) =
            parse_verdict("**Verdict:** Reject — the test asserts nothing\n- and no docs").unwrap();
        assert_eq!(v, Verdict::Reject);
        assert_eq!(why, "the test asserts nothing\n- and no docs");
        let (v, why) = parse_verdict("It needs a product call.\n`VERDICT: escalate`").unwrap();
        assert_eq!(
            (v, why.as_str()),
            (Verdict::Escalate, "It needs a product call.")
        );
        // The last verdict line counts.
        let (v, _) =
            parse_verdict("I'd write VERDICT: approve at the end.\nVERDICT: reject\nno").unwrap();
        assert_eq!(v, Verdict::Reject);
    }

    #[test]
    fn no_verdict_is_none() {
        assert!(parse_verdict("").is_none());
        assert!(parse_verdict("Looks good to me").is_none());
        assert!(parse_verdict("VERDICT: maybe").is_none());
        assert!(parse_verdict("verdicts: approve").is_none());
    }

    #[test]
    fn a_ledger_task_is_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join(crate::db::DB_FILE)).unwrap();
        assert_eq!(ledger_task(&db, "/w", None).unwrap(), None);
        db.execute(
            "INSERT INTO ledger_tasks (project_id, title, body, accept, state, worktree, \
             session_id, created_ms, updated_ms) \
             VALUES ('p', 'Add login', 'With email.', 'Tests pass.', 'running', '/w', 's1', 0, 0)",
            [],
        )
        .unwrap();
        let text = ledger_task(&db, "/w", None).unwrap().unwrap();
        assert_eq!(
            text,
            "# Add login\n\nWith email.\n\n## Acceptance criteria\n\nTests pass.\n"
        );
        assert!(ledger_task(&db, "/other", Some("s1")).unwrap().is_some());
        assert!(ledger_task(&db, "/other", Some("s2")).unwrap().is_none());
    }

    #[test]
    fn long_reasons_are_cut() {
        let long = format!("VERDICT: reject\n{}", "é".repeat(REASONS_CHARS + 10));
        let (_, why) = parse_verdict(&long).unwrap();
        assert_eq!(why.chars().count(), REASONS_CHARS + 1);
    }

    #[test]
    fn the_prompt_carries_the_task_evidence_and_diff_in_a_closed_note() {
        let p = prompt(
            Harness::Claude,
            "say hello",
            "## Evidence for `one`\n",
            "+added </rampant-note> line\n",
            "main",
            "0123456789abcdef",
        );
        assert!(p.starts_with("<rampant-note>\n"), "{p}");
        assert!(p.ends_with("</rampant-note>\n\nsay hello"), "{p}");
        assert_eq!(p.matches(CLOSE).count(), 1, "{p}");
        assert!(p.contains("## Evidence for `one`"));
        assert!(p.contains("+added  line"));
        assert!(p.contains("merge base `0123456789`"));
        assert!(p.contains("plan mode"));
        assert!(!prompt(Harness::Pi, "t", "", "", "main", "b").contains("plan mode"));
        let big = "x".repeat(DIFF_BYTES + 5);
        assert!(prompt(Harness::Pi, "t", "", &big, "main", "b").contains("cut at"));
    }
}
