//! A worktree operation's progress, as the desktop app's setup header
//! shows it: what step runs or where it stopped ([`status`], [`detail`]),
//! a bar of its steps, the log under the current one, and the buttons its
//! state offers ([`buttons`]): cancel, skip, retry, continue anyway,
//! dismiss, stay or remove.

use rampant_model::ActionId;
use rampant_protocol::{
    Action, Key as RowKey, Row, SetupStage, WorktreeOpKind, WorktreeOpRow, WorktreeOpState,
    WorktreeStage,
};
use rampant_view::sidebar::model::still_to_move;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::sheet::{self, Button, Kind};
use crate::views::{Ctx, Key, Out, Ui, View};

/// How long a step runs before its detail shows.
const QUIET_MS: i64 = 500;

/// How long a fetch waits on its remote before it is called slow.
const SLOW_MS: i64 = 5000;

/// How many lines of the log show under the current step.
const LOG_LINES: usize = 10;

/// The operation `op`, as the `Index` lists it.
pub fn row<'a>(ctx: &Ctx<'a>, op: ActionId) -> Option<&'a WorktreeOpRow> {
    match ctx.sync.index()?.get(&RowKey::WorktreeOp { id: op })? {
        Row::WorktreeOp(row) => Some(row),
        _ => None,
    }
}

/// Where the operation takes its session: the branch, else the folder.
fn moves_to(op: &WorktreeOpRow) -> String {
    op.branch
        .clone()
        .unwrap_or_else(|| rampant_view::paths::basename(&op.path).to_owned())
}

/// The step running, by its label.
fn step(op: &WorktreeOpRow) -> Option<&str> {
    op.steps.get(op.step as usize).map(String::as_str)
}

/// What the operation is doing or where it stopped, in a few words.
pub fn status(op: &WorktreeOpRow) -> String {
    let moving = still_to_move(op);
    match &op.state {
        WorktreeOpState::Running {} => match &op.stage {
            Some(SetupStage::Fetch { remote }) if remote.is_empty() => "Fetching".into(),
            Some(SetupStage::Fetch { remote }) => format!("Fetching from {remote}"),
            Some(SetupStage::Checkout {}) => "Checking out files".into(),
            Some(SetupStage::Hook {}) => format!("Running {}", step(op).unwrap_or("a hook")),
            Some(SetupStage::Move {}) => "Moving the session".into(),
            Some(SetupStage::Setup {}) => step(op).unwrap_or("Setting up").to_owned(),
            None => "Setting up".into(),
        },
        WorktreeOpState::Waiting {} => "Moves when this turn ends".into(),
        WorktreeOpState::Stopping {} => "Stopping…".into(),
        WorktreeOpState::Interrupted {} if moving => "Move interrupted".into(),
        WorktreeOpState::Interrupted {} => "Setup interrupted".into(),
        WorktreeOpState::Failed { failure } if failure.stage == WorktreeStage::Stopped => {
            match moving {
                true => "Move stopped".into(),
                false => "Setup stopped".into(),
            }
        }
        WorktreeOpState::Failed { .. } if moving => match op.kind {
            WorktreeOpKind::Move => format!("Couldn't move to {}", moves_to(op)),
            _ => format!("Couldn't create {}", moves_to(op)),
        },
        WorktreeOpState::Failed { .. } => match &op.stage {
            Some(SetupStage::Fetch { remote }) if remote.is_empty() => "Couldn't fetch".into(),
            Some(SetupStage::Fetch { remote }) => format!("Couldn't fetch from {remote}"),
            Some(SetupStage::Checkout {}) => "Couldn't check out the files".into(),
            Some(_) => format!("{} failed", step(op).unwrap_or("Setup")),
            None => "Setup failed".into(),
        },
    }
}

/// What more there is to say of it now, `now_ms`: the failure, the fetch's
/// or checkout's progress, the log's last line.
pub fn detail(op: &WorktreeOpRow, now_ms: i64) -> String {
    let ran = now_ms - op.step_started_ms;
    if let WorktreeOpState::Failed { failure } = &op.state
        && (failure.stage == WorktreeStage::Create || still_to_move(op))
    {
        return failure.message.clone();
    }
    let running = op.state == WorktreeOpState::Running {};
    if running && ran < QUIET_MS {
        return String::new();
    }
    match (&op.stage, &op.progress) {
        (Some(SetupStage::Fetch { .. }), Some(p)) => match p.bytes {
            Some(bytes) => format!("{}% · {}", p.percent(), rampant_core::fmt::bytes(bytes)),
            None => format!("{}%", p.percent()),
        },
        (Some(SetupStage::Fetch { remote }), None) if running => match ran >= SLOW_MS {
            true if remote.is_empty() => "The remote is slow to answer".into(),
            true => format!("{remote} is slow to answer"),
            false => "connecting".into(),
        },
        (Some(SetupStage::Checkout {}), Some(p)) => format!(
            "{} of {}",
            rampant_view::fmt::thousands(p.done),
            rampant_view::fmt::thousands(p.total)
        ),
        _ => op.log.last().cloned().unwrap_or_default(),
    }
}

/// What a button of the progress does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Stops it, or forgets it once stopped, undoing what it made.
    Undo,
    Skip,
    Retry,
    Continue,
    Dismiss,
}

/// The buttons the operation's state offers, by key.
pub fn buttons(op: &WorktreeOpRow) -> Vec<(Button, Press)> {
    let moving = still_to_move(op);
    let undoes = op.placed || moving;
    let stopped = op.stopped();
    let b = sheet::button;
    match &op.state {
        WorktreeOpState::Waiting {} => vec![(b("x", "Cancel"), Press::Undo)],
        WorktreeOpState::Running {} if undoes => vec![(b("x", "Cancel"), Press::Undo)],
        WorktreeOpState::Running {}
            if matches!(op.stage, Some(SetupStage::Hook {} | SetupStage::Setup {})) =>
        {
            vec![(b("s", "Skip"), Press::Skip)]
        }
        _ if stopped && undoes => {
            let moved = op.moves.as_ref().is_some_and(|m| m.moved);
            let undo = match (&op.moves, moved) {
                (Some(m), false) => format!("Stay in {}", m.from),
                _ => "Remove".to_owned(),
            };
            vec![
                (b("x", &undo), Press::Undo),
                (b("r", "Try again"), Press::Retry),
            ]
        }
        _ if stopped => {
            let mut keys = Vec::new();
            if op.can_continue {
                keys.push((b("c", "Continue anyway"), Press::Continue));
            } else if op.session.is_none() {
                keys.push((b("x", "Dismiss"), Press::Dismiss));
            }
            keys.push((b("r", "Retry"), Press::Retry));
            keys
        }
        _ => Vec::new(),
    }
}

/// The action a press sends.
pub fn action(op: &WorktreeOpRow, press: Press) -> Option<Action> {
    let (id, attempt) = (op.id, op.attempt);
    Some(match press {
        Press::Undo => return undo_action(op),
        Press::Skip => Action::SkipWorktreeStep { op: id, attempt },
        Press::Retry => Action::RetryWorktreeOp { op: id, attempt },
        Press::Continue => Action::ContinueWorktreeOp { op: id, attempt },
        Press::Dismiss => Action::DismissWorktreeOp { op: id, attempt },
    })
}

/// What undoes the operation: a stop while it runs, forgetting it once it
/// stopped; nothing while it stops.
fn undo_action(op: &WorktreeOpRow) -> Option<Action> {
    let (id, attempt) = (op.id, op.attempt);
    match op.state {
        WorktreeOpState::Waiting {} | WorktreeOpState::Running {} => {
            Some(Action::StopWorktreeOp { op: id, attempt })
        }
        WorktreeOpState::Stopping {} => None,
        _ => Some(Action::DismissWorktreeOp { op: id, attempt }),
    }
}

/// Stops or forgets `op`, undoing what it made.
pub fn undo(op: &WorktreeOpRow, out: &mut Out) {
    if let Some(action) = undo_action(op) {
        out.act(action);
    }
}

/// The steps as a bar: done, the current one, those to come.
fn bar(op: &WorktreeOpRow) -> String {
    let stopped = op.stopped();
    (0..op.steps.len())
        .map(|i| match (i.cmp(&(op.step as usize)), stopped) {
            (std::cmp::Ordering::Less, _) => '━',
            (std::cmp::Ordering::Equal, true) => '✗',
            (std::cmp::Ordering::Equal, false) => '╸',
            (std::cmp::Ordering::Greater, _) => '─',
        })
        .collect()
}

/// The lines that show an operation: its status and detail, its steps
/// with their marks, and under the current one its failure and log.
pub fn lines(op: &WorktreeOpRow, now_ms: i64) -> Vec<(Kind, String)> {
    let stopped = op.stopped();
    let tone = match (&op.state, stopped) {
        (WorktreeOpState::Failed { failure }, _) if failure.stage != WorktreeStage::Stopped => {
            Kind::Bad
        }
        (_, true) => Kind::Wait,
        _ => Kind::Strong,
    };
    let mut lines = vec![(tone, status(op))];
    let detail = detail(op, now_ms);
    if !detail.is_empty() {
        lines.push((Kind::Muted, detail));
    }
    if !op.steps.is_empty() {
        lines.push((Kind::Faint, bar(op)));
    }
    lines.push((Kind::Text, String::new()));
    for (i, label) in op.steps.iter().enumerate() {
        let current = i == op.step as usize;
        let mark = match (i.cmp(&(op.step as usize)), stopped) {
            (std::cmp::Ordering::Less, _) => "✓",
            (std::cmp::Ordering::Equal, true) => match &op.state {
                WorktreeOpState::Failed { failure } if failure.stage != WorktreeStage::Stopped => {
                    "✗"
                }
                _ => "⚠",
            },
            (std::cmp::Ordering::Equal, false) => "…",
            (std::cmp::Ordering::Greater, _) => "○",
        };
        let kind = match current {
            true => Kind::Text,
            false => Kind::Muted,
        };
        lines.push((kind, format!("{mark} {label}")));
        if current {
            if let WorktreeOpState::Failed { failure } = &op.state {
                lines.push((Kind::Bad, format!("    {}", failure.message)));
            }
            let start = op.log.len().saturating_sub(LOG_LINES);
            if op.log_truncated || start > 0 {
                lines.push((Kind::Faint, "    …".into()));
            }
            for line in &op.log[start..] {
                lines.push((Kind::Faint, format!("    {line}")));
            }
        }
    }
    if let Some(warning) = &op.warning {
        lines.push((
            Kind::Wait,
            format!("⚠ {}", rampant_view::fmt::capitalised(warning)),
        ));
    }
    lines
}

/// The progress of operation `op` over everything, with its buttons; Esc
/// closes it while it goes on.
pub struct Progress {
    op: ActionId,
    /// What rampantd said of a press it refused.
    error: Option<String>,
    sent: Option<ActionId>,
}

impl Progress {
    pub fn new(op: ActionId) -> Self {
        Self {
            op,
            error: None,
            sent: None,
        }
    }
}

impl View for Progress {
    fn title(&self, ctx: &Ctx) -> String {
        match row(ctx, self.op) {
            Some(op) => format!("Setting up {}", moves_to(op)),
            None => "Setup".into(),
        }
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let Some(op) = row(ctx, self.op) else {
            let lines = [(Kind::Muted, "It ended.".to_owned())];
            return sheet::draw(
                ctx.theme,
                &lines,
                &[sheet::button("Esc", "Close")],
                area,
                buf,
            );
        };
        let mut lines = lines(op, rampant_view::sidebar::now_ms());
        if let Some(error) = &self.error {
            lines.push((Kind::Bad, error.clone()));
        }
        let mut keys: Vec<Button> = buttons(op).into_iter().map(|(b, _)| b).collect();
        keys.push(sheet::button("Esc", "Hide"));
        sheet::draw(ctx.theme, &lines, &keys, area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let Some(op) = row(ctx, self.op) else {
            return false;
        };
        let pressed = (buttons(op).into_iter())
            .find(|(b, _)| crate::keys::is(key.pressed, &b.key))
            .map(|(_, p)| p);
        let Some(press) = pressed else {
            return false;
        };
        if !ctx.sync.state().can_act() {
            self.error = Some("rampantd isn't connected.".into());
            return true;
        }
        if let Some(action) = action(op, press) {
            self.error = None;
            self.sent = Some(out.act(action));
        }
        true
    }

    fn acked(
        &mut self,
        _: &Ctx,
        id: ActionId,
        result: &rampant_protocol::ActResult,
        out: &mut Out,
    ) {
        if self.sent != Some(id) {
            return;
        }
        self.sent = None;
        if let rampant_protocol::ActResult::Rejected { reason } = result {
            use rampant_protocol::Rejection;
            let why = match reason {
                Rejection::AlreadyResolved { .. } | Rejection::NotFound { .. } => {
                    "setup already ended".to_owned()
                }
                Rejection::WorktreeFailed(_) => return,
                other => rampant_view::actions::draft::describe(other),
            };
            self.error = Some(crate::launch::sentence(&why));
        }
        let _ = (out, Ui::Close);
    }
}
