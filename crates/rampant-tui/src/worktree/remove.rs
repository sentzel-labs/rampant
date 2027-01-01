//! Removing a worktree: it looks
//! at what exists only there (`InspectWorktree`) and removes it straight
//! away when nothing would be lost; otherwise it shows what goes, what
//! runs and what can't be kept, and removes on Enter. It can merge the
//! branch first, delete the branch too (`b`), stop processes Rampant
//! didn't start (`s`, ⇧Enter to stop and remove), unlock a checkout that
//! never finished (`u`), check again (`r`), and after a failed removal
//! retry it or remove anyway.

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, ProcessStart, Rejection,
    RemovalPolicy, RemovedBranch, WorktreeAgentState, WorktreeFailure, WorktreeInspection,
    WorktreeRef, WorktreeStage,
};
use rampant_view::actions::draft::describe;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::sheet::{self, Button, Kind};
use super::{fetch_error, setup};
use crate::keys::is;
use crate::shell::Pick;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

use rampant_core::fmt::plural;

/// How many paths of each kind the sheet names.
const PATHS: usize = 6;

/// Whether `i` can be removed as it is: it was inspected to be, and isn't
/// locked but by a checkout that never finished.
pub fn removable(i: &WorktreeInspection) -> bool {
    i.token.is_some() && !is_locked(i)
}

pub fn is_locked(i: &WorktreeInspection) -> bool {
    i.locked.is_some() && !i.unlocks()
}

/// Whether a snapshot can't keep some of it.
pub fn unkept(i: &WorktreeInspection) -> bool {
    !i.conflicted.is_empty() || !i.submodules.is_empty() || !i.nested.is_empty()
}

/// The ignored files that go, when they are all that goes.
fn only_ignored(i: &WorktreeInspection, delete_branch: bool) -> Option<String> {
    let impact = i.impact(delete_branch);
    if impact.risky() || unkept(i) {
        return None;
    }
    let rampant_protocol::NotableIgnored { example, count } = impact.ignored?;
    Some(match count {
        1 => example,
        n => format!("{example} and {} more", n - 1),
    })
}

fn ignored_clause(ignored: &[String]) -> String {
    match rampant_protocol::notable_ignored(ignored) {
        None => String::new(),
        Some(rampant_protocol::NotableIgnored { example, count: 1 }) => {
            format!("; the ignored {example} isn't")
        }
        Some(rampant_protocol::NotableIgnored { example, .. }) => {
            format!("; ignored files like {example} aren't")
        }
    }
}

/// Whether nothing needs a look before a removal: what the first check
/// removes without the sheet.
pub fn straight_away(i: &WorktreeInspection, delete_branch: bool) -> bool {
    let impact = i.impact(delete_branch);
    removable(i)
        && !i.main
        && !i.interrupted
        && !impact.needs_confirmation()
        && i.processes.is_empty()
        && !i.processes_incomplete
        && (i.holds.iter()).all(|h| {
            matches!(
                h,
                rampant_protocol::Hold::RecentActivity { .. }
                    | rampant_protocol::Hold::IgnoredFiles { .. }
            )
        })
}

/// Whether the branch goes too unless the user says otherwise.
pub fn deletes_branch(i: &WorktreeInspection) -> bool {
    let impact = i.impact(true);
    i.branch.is_some() && removable(i) && !impact.risky() && impact.ignored.is_none()
}

/// Whether what a merge left needs no new look before removing.
fn clear_after_merge(
    before: &WorktreeInspection,
    after: &WorktreeInspection,
    delete_branch: bool,
) -> bool {
    let shown = |p: &rampant_protocol::WorktreeProcess| {
        (before.processes.iter()).any(|b| b.pid == p.pid && b.start_us == p.start_us)
    };
    removable(after)
        && !after.impact(delete_branch).risky()
        && after.processes.iter().all(shown)
        && running(after, &|_| None)
            .iter()
            .all(|r| running(before, &|_| None).contains(r))
}

/// What runs there and stops: agents, their tasks, terminals' commands.
fn running(
    i: &WorktreeInspection,
    title: &dyn Fn(rampant_model::SessionId) -> Option<String>,
) -> Vec<(String, String)> {
    let impact = i.impact(false);
    let mut rows = Vec::new();
    for a in &impact.agents {
        let name = title(a.session).unwrap_or_else(|| "agent".into());
        let mut what = match a.state {
            WorktreeAgentState::Working {} => "agent, mid-turn".to_owned(),
            WorktreeAgentState::Waiting {} => "agent, waiting for you".to_owned(),
            WorktreeAgentState::Idle {} => "agent".to_owned(),
        };
        if a.dropped_prompts > 0 {
            let n = plural(
                a.dropped_prompts as usize,
                "queued prompt",
                "queued prompts",
            );
            what.push_str(&format!(" · {n} dropped"));
        }
        if a.interrupted() {
            rows.push((name, what));
        }
        for task in &a.tasks {
            rows.push((task.clone(), "started by an agent".to_owned()));
        }
    }
    for cmds in &impact.terminals {
        rows.push((cmds.join(", "), "in a shell".to_owned()));
    }
    rows
}

/// A failure's heading.
fn failure_heading(f: &WorktreeFailure) -> &'static str {
    match f.stage {
        WorktreeStage::Settle => "Its agents and terminals didn't stop",
        WorktreeStage::Hook | WorktreeStage::Timeout => {
            "A pre-remove hook failed. Removing anyway skips it and may leave external resources behind."
        }
        WorktreeStage::Stopped => "The removal was stopped",
        WorktreeStage::Interrupted => "rampantd stopped during the removal",
        WorktreeStage::Snapshot => "Keeping a snapshot of it failed",
        _ => "Removing the worktree failed",
    }
}

fn hook_failed(f: &WorktreeFailure) -> bool {
    matches!(f.stage, WorktreeStage::Hook | WorktreeStage::Timeout)
}

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    /// Looking at what is there; `again` after the first time.
    Checking {
        again: bool,
    },
    Review,
    Merging(ActionId),
    /// The removal `op`, whose result comes as `ack`.
    Removing {
        op: ActionId,
        ack: ActionId,
    },
    Failed {
        failure: WorktreeFailure,
        op: ActionId,
        attempt: ActionId,
    },
    Unavailable(String),
}

pub struct Remove {
    pub worktree: WorktreeRef,
    name: String,
    merge: bool,
    pub delete_branch: bool,
    stage: Stage,
    inspection: Option<Box<WorktreeInspection>>,
    /// The inspection before the merge, which what is there after it is
    /// held to.
    before_merge: Option<Box<WorktreeInspection>>,
    /// What changed since the user looked, as rampantd said.
    changed: Vec<String>,
    asking: Option<FetchReq>,
    asked: Option<FetchId>,
    first: bool,
    stops: Vec<ActionId>,
    remove_after_stop: bool,
    unlocking: Option<ActionId>,
    error: Option<String>,
    /// What the merge before the removal did.
    merged: Option<String>,
    /// Its merge goes ahead though the worktree is flagged.
    allow_flagged: bool,
}

impl Remove {
    pub fn new(worktree: WorktreeRef, name: String, merge: bool, out: &mut Out) -> Self {
        let mut sheet = Self {
            worktree,
            name,
            merge,
            delete_branch: false,
            stage: Stage::Checking { again: false },
            inspection: None,
            before_merge: None,
            changed: Vec::new(),
            asking: None,
            asked: None,
            first: true,
            stops: Vec::new(),
            remove_after_stop: false,
            unlocking: None,
            error: None,
            merged: None,
            allow_flagged: false,
        };
        sheet.inspect(out);
        sheet
    }

    /// Its merge goes ahead though the worktree has reward-hacking
    /// signals: the user saw them.
    pub fn allow_flagged(mut self) -> Self {
        self.allow_flagged = true;
        self
    }

    fn inspect(&mut self, out: &mut Out) {
        let req = FetchReq::InspectWorktree {
            worktree: self.worktree.clone(),
        };
        self.asking = Some(req.clone());
        self.asked = None;
        if !matches!(self.stage, Stage::Checking { .. }) {
            self.stage = Stage::Checking { again: !self.first };
        }
        out.fetch(req);
    }

    fn merging_first(&self) -> bool {
        self.merge && self.merged.is_none()
    }

    /// The inspection when the sheet shows it.
    fn shown(&self) -> Option<&WorktreeInspection> {
        self.inspection.as_deref()
    }

    /// Removes, or merges first.
    fn confirm(&mut self, ctx: &Ctx, out: &mut Out) {
        if !ctx.sync.state().can_act() {
            self.error = Some("rampantd isn't connected.".into());
            return;
        }
        let Some(i) = self.inspection.clone() else {
            return;
        };
        if !removable(&i) || !self.stops.is_empty() {
            return;
        }
        self.error = None;
        if self.merging_first() {
            let id = out.act(Action::MergeWorktree {
                wait: false,
                worktree: self.worktree.clone(),
                into: None,
                rebase: None,
                no_verify: false,
                from: None,
                remove: true,
                rebase_busy: false,
                allow_flagged: self.allow_flagged,
            });
            self.before_merge = Some(i);
            self.stage = Stage::Merging(id);
            return;
        }
        let id = out.act(Action::RemoveWorktree {
            worktree: self.worktree.clone(),
            token: i.token.clone().unwrap_or_default(),
            delete_branch: self.delete_branch,
            policy: RemovalPolicy::Manual {
                allow_processes: !i.processes.is_empty(),
            },
        });
        self.stage = Stage::Removing { op: id, ack: id };
    }

    /// Stops the processes Rampant didn't start, then looks again, and
    /// with `remove` removes.
    fn stop(&mut self, out: &mut Out, remove: bool) {
        let Some(i) = &self.inspection else { return };
        let processes: Vec<_> = (i.processes.iter()).filter(|p| !p.kept).collect();
        if processes.is_empty() || !self.stops.is_empty() {
            return;
        }
        for p in processes {
            let id = out.act(Action::StopProcesses {
                worktree: self.worktree.clone(),
                processes: vec![ProcessStart {
                    pid: p.pid,
                    start_us: p.start_us,
                }],
            });
            self.stops.push(id);
        }
        self.remove_after_stop = remove;
    }

    fn inspected(&mut self, ctx: &Ctx, i: Box<WorktreeInspection>, out: &mut Out) {
        let first = std::mem::replace(&mut self.first, false);
        if first {
            self.delete_branch = deletes_branch(&i);
            if !self.merge && straight_away(&i, self.delete_branch) {
                self.inspection = Some(i);
                return self.confirm(ctx, out);
            }
        }
        self.inspection = Some(i);
        self.stage = Stage::Review;
        let after_merge = self.merged.is_some() && self.before_merge.is_some();
        if after_merge {
            let before = self.before_merge.take().expect("checked");
            let after = self.inspection.as_deref().expect("set");
            if clear_after_merge(&before, after, self.delete_branch) {
                return self.confirm(ctx, out);
            }
        }
        if std::mem::take(&mut self.remove_after_stop) {
            self.confirm(ctx, out);
        }
    }

    fn review_lines(&self, ctx: &Ctx, i: &WorktreeInspection) -> Vec<(Kind, String)> {
        let mut lines = Vec::new();
        let into = i
            .merge
            .as_ref()
            .and_then(|m| m.base_ref.clone())
            .unwrap_or_else(|| "its base".into());
        let lead = match self.merging_first() {
            true => {
                format!("Its branch is merged into {into}, then the worktree directory is deleted.")
            }
            false => "The worktree directory is deleted.".into(),
        };
        let branch = match (i.branch.is_some(), self.delete_branch) {
            (true, true) => " The branch is deleted too.",
            (true, false) => " The branch is kept.",
            (false, _) => "",
        };
        let ignored = match only_ignored(i, self.delete_branch) {
            Some(_) => String::new(),
            None => ignored_clause(&i.ignored),
        };
        lines.push((
            Kind::Muted,
            format!(
                "{lead}{branch} Its changes and commits are kept for 30 days in Recently removed{ignored}."
            ),
        ));
        if let Some(merged) = &self.merged {
            lines.push((Kind::Good, merged.clone()));
        }
        lines.push((Kind::Text, String::new()));
        if !self.changed.is_empty() {
            lines.push((
                Kind::Wait,
                format!(
                    "It changed since you looked ({}). This is what is there now.",
                    self.changed.join("; ")
                ),
            ));
        }
        if i.interrupted {
            let changed = match i.changed.is_empty() && i.untracked.is_empty() {
                true => "nothing in it was changed",
                false => "only what is listed was changed",
            };
            let lock = match i.unlocks() {
                true => " Removing it also takes off the lock git left on it.",
                false => "",
            };
            lines.push((
                Kind::Wait,
                format!(
                    "This checkout never finished; {changed}. Files git didn't write aren't counted as changes.{lock}"
                ),
            ));
        }
        if is_locked(i) {
            let why = i.locked.as_deref().filter(|r| !r.is_empty());
            let why = why.map(|r| format!(" ({r})")).unwrap_or_default();
            lines.push((
                Kind::Bad,
                format!("It is locked{why}, so it can't be removed until it is unlocked."),
            ));
        }
        if !i.conflicted.is_empty() {
            lines.push((
                Kind::Bad,
                "Merge conflicts: resolve them first, as a snapshot can't keep them".into(),
            ));
            push_paths(&mut lines, "U", "conflicted", &i.conflicted);
        }
        if !i.submodules.is_empty() {
            lines.push((
                Kind::Bad,
                format!(
                    "Changes in {} can't be kept by a snapshot, so it can't be removed until they are committed or discarded.",
                    i.submodules.join(", ")
                ),
            ));
        }
        if !i.nested.is_empty() {
            lines.push((
                Kind::Bad,
                format!(
                    "Git repositories {} aren't tracked, so a snapshot can't keep their files; move them out or add them as submodules first.",
                    i.nested.join(", ")
                ),
            ));
        }
        if let Some(m) = &i.merge
            && m.merged_differs()
            && let Some(pr) = m.pr.as_ref().map(|p| p.number)
        {
            lines.push((Kind::Wait, format!("HEAD differs from merged PR #{pr}.")));
        }
        let loses_branch = self.delete_branch && !self.merging_first();
        let impact = i.impact(loses_branch);
        if !unkept(i) || impact.risky() {
            if let Some(only) = only_ignored(i, loses_branch) {
                lines.push((Kind::Wait, "Only ignored files will be lost".into()));
                lines.push((Kind::Muted, format!("! {only}  not in the snapshot")));
            } else if !impact.risky() {
                let kept = match self.merging_first() && i.unpushed_count > 0 {
                    true => format!("its commits go into {into}"),
                    false => i.commits_kept(),
                };
                lines.push((
                    Kind::Good,
                    format!("Nothing to lose: no local changes, and {kept}."),
                ));
            } else {
                let mut parts = Vec::new();
                if impact.changed > 0 {
                    parts.push(format!("{} uncommitted", impact.changed));
                }
                if impact.untracked > 0 {
                    parts.push(format!("{} untracked", impact.untracked));
                }
                if impact.set_aside > 0 {
                    parts.push(format!("{} set aside by a rebase", impact.set_aside));
                }
                if impact.commits_lost > 0 {
                    parts.push(plural(
                        impact.commits_lost as usize,
                        "unpushed commit",
                        "unpushed commits",
                    ));
                }
                lines.push((Kind::Wait, parts.join(" · ")));
                push_paths(&mut lines, "M", "uncommitted", &i.changed);
                push_paths(&mut lines, "?", "untracked", &i.untracked);
                push_paths(&mut lines, "~", "not in the snapshot", &i.set_aside);
                if impact.commits_lost > 0 {
                    let on = match &i.branch {
                        Some(b) => format!("only on {b}"),
                        None => "on no branch".into(),
                    };
                    let oids: Vec<String> = (i.unpushed.iter())
                        .map(|c| c.oid.chars().take(7).collect())
                        .collect();
                    let n = plural(impact.commits_lost as usize, "commit", "commits");
                    lines.push((Kind::Muted, format!("↑ {n} {on}  {}", oids.join(", "))));
                }
                if let Some(published) = i.commits_published() {
                    lines.push((Kind::Muted, format!("↑ {published}")));
                }
            }
        }
        if self.merging_first() && !i.changed.is_empty() {
            lines.push((
                Kind::Bad,
                "Merging needs its changes committed: commit or discard them first.".into(),
            ));
        }
        let title = |id| ctx.sidebar.agent(id).map(|a| a.title.clone());
        let running = running(i, &title);
        if !running.is_empty() {
            let n = impact.stops();
            lines.push((
                Kind::Wait,
                format!(
                    "Running here: {} will be stopped",
                    plural(n, "process", "processes")
                ),
            ));
            for (what, how) in running {
                lines.push((Kind::Muted, format!("  {what}  {how}")));
            }
        }
        if !i.processes.is_empty() {
            let heading = match i.processes.len() {
                1 => "This keeps running in a deleted directory",
                _ => "These keep running in a deleted directory",
            };
            lines.push((Kind::Wait, heading.into()));
            for p in &i.processes {
                let mut detail = format!("pid {}", p.pid);
                if p.children > 0 {
                    let n = plural(p.children as usize, "child", "children");
                    detail.push_str(&format!(" +{n}"));
                }
                let rel = p.cwd.strip_prefix(&i.path).unwrap_or(&p.cwd);
                let rel = rel.trim_start_matches('/');
                if !rel.is_empty() {
                    detail.push_str(&format!(" · {rel}"));
                }
                if !self.stops.is_empty() && !p.kept {
                    detail = "stopping…".into();
                }
                lines.push((Kind::Muted, format!("  ▶ {}  {detail}", p.name)));
            }
        }
        if i.processes_incomplete {
            lines.push((
                Kind::Wait,
                "Some processes couldn't be looked at, so others may run here too.".into(),
            ));
        }
        let archived = i.agents.len();
        if archived > 0 {
            let n = plural(archived, "live agent", "live agents");
            lines.push((
                Kind::Muted,
                format!("{n} in this worktree will be archived. Transcripts stay in History."),
            ));
        }
        if !i.terminals.is_empty() {
            let n = plural(i.terminals.len(), "open terminal", "open terminals");
            lines.push((Kind::Muted, format!("{n} in this worktree will be closed.")));
        }
        if i.branch.is_some() {
            let tick = if self.delete_branch { "[x]" } else { "[ ]" };
            lines.push((Kind::Text, format!("{tick} Also delete the branch  (b)")));
        }
        lines
    }

    fn review_buttons(&self, i: &WorktreeInspection) -> Vec<Button> {
        let mut keys = Vec::new();
        let impact = i.impact(self.delete_branch);
        let stoppable = i.processes.iter().any(|p| !p.kept);
        let blocked = !removable(i) || !self.stops.is_empty();
        if stoppable {
            let label = match (self.stops.is_empty(), i.processes.len()) {
                (false, _) => "Stopping…",
                (true, 1) => "Stop it",
                _ => "Stop these",
            };
            keys.push(sheet::button("s", label));
        }
        if is_locked(i) {
            let label = match self.unlocking {
                Some(_) => "Unlocking…",
                None => "Unlock",
            };
            keys.push(sheet::button("u", label));
        } else if !removable(i) {
            keys.push(sheet::button("r", "Check again"));
        }
        let n = impact.stops();
        let label = match (self.merging_first(), n) {
            (false, 0) => "Remove".to_owned(),
            (false, n) => format!("Stop {n} and remove"),
            (true, 0) => "Merge and remove".to_owned(),
            (true, n) => format!("Merge, stop {n} and remove"),
        };
        if !blocked {
            if stoppable {
                keys.push(sheet::button("Shift-Enter", "Stop and remove"));
            }
            keys.push(sheet::danger("Enter", label));
        }
        keys.push(sheet::button("t", "Open terminal"));
        keys.push(sheet::button("Esc", "Cancel"));
        keys
    }
}

fn push_paths(lines: &mut Vec<(Kind, String)>, mark: &str, what: &str, paths: &[String]) {
    for p in paths.iter().take(PATHS) {
        lines.push((Kind::Muted, format!("  {mark} {p}  {what}")));
    }
    if paths.len() > PATHS {
        lines.push((Kind::Faint, format!("  and {} more", paths.len() - PATHS)));
    }
}

impl View for Remove {
    fn title(&self, _: &Ctx) -> String {
        match self.merge {
            true => format!("Merge and remove worktree · {}", self.name),
            false => format!("Remove worktree · {}", self.name),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let mut lines = vec![(Kind::Text, String::new())];
        let mut keys = Vec::new();
        match &self.stage {
            Stage::Checking { .. } => {
                lines.push((
                    Kind::Muted,
                    "Checking for work that exists only here…".into(),
                ));
                keys.push(sheet::button("Esc", "Cancel"));
            }
            Stage::Merging(_) => {
                let into = (self.shown())
                    .and_then(|i| i.merge.as_ref())
                    .and_then(|m| m.base_ref.clone())
                    .unwrap_or_else(|| "its base".into());
                lines.push((Kind::Muted, format!("Merging into {into}…")));
                keys.push(sheet::button("Esc", "Hide details"));
            }
            Stage::Removing { op, .. } => {
                let text = match setup::row(ctx, *op) {
                    Some(row) => match row.steps.get(row.step as usize) {
                        Some(label) => {
                            format!("Step {} of {}: {label}", row.step + 1, row.steps.len())
                        }
                        None => "Finishing…".into(),
                    },
                    None => "Removing…".into(),
                };
                lines.push((Kind::Muted, text));
                keys.push(sheet::button("Esc", "Hide details"));
            }
            Stage::Unavailable(why) => {
                lines.push((Kind::Bad, why.clone()));
                keys.push(sheet::button("r", "Check again"));
                keys.push(sheet::button("Esc", "Cancel"));
            }
            Stage::Failed { failure, .. } => {
                lines.push((Kind::Bad, failure_heading(failure).into()));
                if !failure.message.is_empty() {
                    lines.push((Kind::Muted, failure.message.clone()));
                }
                for line in failure
                    .output
                    .lines()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                {
                    lines.push((Kind::Faint, format!("  {line}")));
                }
                if hook_failed(failure) {
                    keys.push(sheet::danger("a", "Remove anyway"));
                    keys.push(sheet::button("r", "Retry"));
                } else {
                    keys.push(sheet::button("r", "Check again"));
                }
                keys.push(sheet::button("Esc", "Cancel"));
            }
            Stage::Review => {
                if let Some(i) = self.shown() {
                    lines.extend(self.review_lines(ctx, i));
                    keys = self.review_buttons(i);
                }
            }
        }
        if let Some(error) = &self.error {
            lines.push((Kind::Bad, error.clone()));
        }
        sheet::draw(ctx.styles, &lines, &keys, area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        match self.stage.clone() {
            Stage::Review => {
                if is(p, "enter") {
                    self.confirm(ctx, out);
                } else if is(p, "shift-enter") {
                    self.stop(out, true);
                } else if is(p, "b") {
                    if self.shown().is_some_and(|i| i.branch.is_some()) {
                        self.delete_branch = !self.delete_branch;
                    }
                } else if is(p, "s") {
                    self.stop(out, false);
                } else if is(p, "u") {
                    if self.shown().is_some_and(is_locked) && self.unlocking.is_none() {
                        let id = out.act(Action::UnlockWorktree {
                            worktree: self.worktree.clone(),
                        });
                        self.unlocking = Some(id);
                    }
                } else if is(p, "r") {
                    self.changed.clear();
                    self.inspect(out);
                } else if is(p, "t") {
                    out.ui(Ui::Close);
                    out.ui(Ui::Shell(Pick::NewShell(self.worktree.clone())));
                } else {
                    return false;
                }
            }
            Stage::Failed {
                failure,
                op,
                attempt,
            } => {
                if is(p, "a") && hook_failed(&failure) {
                    let id = out.act(Action::RemoveAnyway { op, attempt });
                    self.stage = Stage::Removing { op, ack: id };
                } else if is(p, "r") && hook_failed(&failure) {
                    let id = out.act(Action::RetryWorktreeOp { op, attempt });
                    self.stage = Stage::Removing { op, ack: id };
                } else if is(p, "r") {
                    self.dismiss(ctx, op, attempt, out);
                    self.inspect(out);
                } else {
                    return false;
                }
            }
            Stage::Unavailable(_) if is(p, "r") => self.inspect(out),
            _ => return false,
        }
        true
    }

    fn closed(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Stage::Failed { op, attempt, .. } = self.stage {
            self.dismiss(ctx, op, attempt, out);
        }
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.asking.as_ref() == Some(req) {
            self.asking = None;
            self.asked = Some(id);
        }
    }

    fn fetched(
        &mut self,
        ctx: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match body {
            Ok(FetchBody::InspectWorktree { inspection }) => {
                self.inspected(ctx, inspection.clone(), out)
            }
            Ok(_) => self.stage = Stage::Unavailable("rampantd answered something else.".into()),
            Err(e) => {
                self.stage =
                    Stage::Unavailable(format!("It can't be inspected: {}", fetch_error(e)))
            }
        }
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if let Some(at) = self.stops.iter().position(|s| *s == id) {
            self.stops.remove(at);
            if let ActResult::Rejected { reason } = result {
                self.error = Some(format!("Not stopped: {}", describe(reason)));
                self.remove_after_stop = false;
            }
            if self.stops.is_empty() {
                self.inspect(out);
            }
            return;
        }
        if self.unlocking == Some(id) {
            self.unlocking = None;
            match result {
                ActResult::Done { .. } => self.inspect(out),
                ActResult::Rejected { reason } => {
                    self.error = Some(format!("Not unlocked: {}", describe(reason)))
                }
            }
            return;
        }
        match self.stage.clone() {
            Stage::Merging(m) if m == id => match result {
                ActResult::Done { created, .. } => {
                    self.merged = Some(match created {
                        Some(Created::Merged {
                            branch,
                            into,
                            moved: false,
                            ..
                        }) => format!("{into} has every commit of {branch} already."),
                        Some(Created::Merged {
                            branch,
                            into,
                            commits,
                            rebased,
                            ..
                        }) => super::rebase::merged_text(branch, into, *commits, *rebased),
                        _ => "Merged.".into(),
                    });
                    self.inspect(out);
                }
                ActResult::Rejected { reason } => {
                    self.before_merge = None;
                    self.stage = Stage::Review;
                    self.error = Some(match reason {
                        Rejection::MergeConflict { into, conflicts } => {
                            super::rebase::conflicted(&self.name, into, conflicts)
                        }
                        other => format!(
                            "Couldn't merge {}: {}. Nothing was removed.",
                            self.name,
                            describe(other).trim_end_matches('.')
                        ),
                    });
                }
            },
            Stage::Removing { op, ack } if ack == id => match result {
                ActResult::Done { created, .. } => {
                    let merged = match self.merged {
                        Some(_) => "Merged and r",
                        None => "R",
                    };
                    let text = match created {
                        Some(Created::Removed {
                            branch: RemovedBranch::NotDeleted { name, reason },
                            ..
                        }) => format!(
                            "{merged}emoved {}, but its branch {name} wasn't deleted: {reason}. Restore it from Recently removed in its project's menu.",
                            self.name
                        ),
                        // Its toast restores it.
                        Some(Created::Removed { snapshot, .. }) => {
                            let offer = crate::shell::toast::Offer::Restore {
                                project: self.worktree.project.clone(),
                                snapshot: snapshot.clone(),
                                name: self.name.clone(),
                            };
                            let text = format!("{merged}emoved {}", self.name);
                            out.ui(Ui::Toast(text, offer));
                            String::new()
                        }
                        _ => format!(
                            "{merged}emoved {}. Recently removed in its project's menu restores it.",
                            self.name
                        ),
                    };
                    if !text.is_empty() {
                        out.message(Tone::Good, text);
                    }
                    self.stage = Stage::Review;
                    out.ui(Ui::Close);
                }
                ActResult::Rejected {
                    reason:
                        Rejection::WorktreeChanged {
                            changes,
                            inspection,
                            ..
                        },
                } => {
                    self.changed = changes.clone();
                    match inspection {
                        Some(i) => {
                            self.inspection = Some(i.clone());
                            self.stage = Stage::Review;
                        }
                        None => self.inspect(out),
                    }
                }
                ActResult::Rejected {
                    reason: Rejection::WorktreeFailed(failure),
                } => {
                    self.stage = Stage::Failed {
                        failure: failure.clone(),
                        op,
                        attempt: setup::row(ctx, op).map_or(ack, |r| r.attempt),
                    }
                }
                ActResult::Rejected { reason } => {
                    self.stage = Stage::Unavailable(format!("Not removed: {}", describe(reason)))
                }
            },
            _ => {}
        }
    }
}

impl Remove {
    /// Forgets a failed removal, unless someone retried it since.
    fn dismiss(&self, ctx: &Ctx, op: ActionId, attempt: ActionId, out: &mut Out) {
        if setup::row(ctx, op).is_some_and(|r| r.attempt == attempt) {
            out.act(Action::DismissWorktreeOp { op, attempt });
        }
    }
}
