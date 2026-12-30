//! Cleaning up worktrees, as the desktop app's sheet does: rampantd's
//! candidates grouped by why they can go ("PR merged" first), those whose
//! pull request merged ticked, each checked (`InspectWorktree`, two at a
//! time) and measured (`WorktreeSize`), then the ticked ones removed four
//! at a time. Space ticks a row, `b` deletes its branch or keeps it,
//! Enter on a folded group's heading unfolds it, Enter elsewhere removes.

use std::collections::HashMap;

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, CleanupCandidate, CleanupReason, FetchBody, FetchError, FetchId, FetchReq,
    Hold, ProjectId, Rejection, RemovalPolicy, RemovedBranch, WorktreeFailure, WorktreeInspection,
    WorktreeRef, WorktreeSize, WorktreeStage,
};
use rampant_view::actions::draft::describe;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::fetch_error;
use super::remove::removable;
use super::sheet::{self, Kind};
use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

use rampant_core::fmt::{bytes, plural};

/// How many checks and measures are asked at once.
pub const FETCHING_AT_ONCE: usize = 2;

/// How many removals run at once.
pub const REMOVING_AT_ONCE: usize = 4;

/// Which worktrees the sheet lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Project(ProjectId),
    /// The worktrees chosen together in the sidebar, each selected.
    Picked(Vec<rampant_protocol::WorktreeRef>),
}

/// The groups, in the order the sheet lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    PrMerged,
    NothingBeyondBase,
    PrClosed,
    RemoteGone,
    Idle,
    Held,
    Other,
}

impl Group {
    pub fn heading(self) -> &'static str {
        match self {
            Self::PrMerged => "PR merged",
            Self::NothingBeyondBase => "Nothing beyond base",
            Self::PrClosed => "PR closed",
            Self::RemoteGone => "Remote branch gone",
            Self::Idle => "Idle",
            Self::Held => "Held",
            Self::Other => "Other worktrees",
        }
    }

    fn folds(self) -> bool {
        matches!(self, Self::Held | Self::Other)
    }
}

/// How a row's removal went.
#[derive(Clone, Debug, PartialEq)]
enum Status {
    Idle,
    Queued,
    Removing(ActionId),
    Removed { kept: Option<String> },
    Changed(Vec<String>),
    Failed(String),
}

/// Whether removing is refused whatever the policy.
fn refused(hold: &Hold) -> bool {
    matches!(
        hold,
        Hold::Conflicts { .. } | Hold::NoCommit {} | Hold::Locked { .. } | Hold::Operation { .. }
    )
}

pub fn failed_words(failure: &WorktreeFailure) -> String {
    let message = &failure.message;
    match (failure.stage, failure.exit_code) {
        (WorktreeStage::Hook, Some(code)) => {
            format!("The cleanup hook failed with exit code {code}: {message}")
        }
        (WorktreeStage::Hook, None) => format!("The cleanup hook failed: {message}"),
        _ => message.clone(),
    }
}

pub struct Row {
    pub candidate: CleanupCandidate,
    pub selected: bool,
    pub delete_branch: bool,
    inspection: Option<Result<Box<WorktreeInspection>, String>>,
    size: Option<WorktreeSize>,
    /// The user ticked or unticked it.
    touched: bool,
    status: Status,
}

impl Row {
    fn new(candidate: CleanupCandidate) -> Self {
        Self {
            selected: candidate.preselect(),
            delete_branch: candidate.merge.as_ref().is_some_and(|m| m.merged_at_head()),
            candidate,
            inspection: None,
            size: None,
            touched: false,
            status: Status::Idle,
        }
    }

    fn holds(&self) -> Vec<Hold> {
        match &self.inspection {
            Some(Ok(i)) => i.holds.clone(),
            _ => self.candidate.holds.clone().unwrap_or_default(),
        }
    }

    pub fn held(&self) -> bool {
        self.holds().iter().any(Hold::is_hard)
    }

    fn removable(&self) -> bool {
        match &self.inspection {
            Some(Ok(i)) => removable(i) && !self.holds().iter().any(refused),
            _ => false,
        }
    }

    fn selectable(&self) -> bool {
        self.status == Status::Idle
            && match &self.inspection {
                Some(Ok(_)) => self.removable(),
                Some(Err(_)) => false,
                None => self.candidate.holds.is_some() && !self.held(),
            }
    }

    fn policy(&self) -> RemovalPolicy {
        match (&self.inspection, self.held()) {
            (Some(Ok(i)), true) => RemovalPolicy::Manual {
                allow_processes: !i.processes.is_empty(),
            },
            _ => RemovalPolicy::Cleanup {},
        }
    }

    pub fn group(&self) -> Group {
        if self.held() {
            return Group::Held;
        }
        match self.candidate.reasons.first() {
            Some(CleanupReason::PrMerged) => Group::PrMerged,
            Some(CleanupReason::NothingBeyondBase) => Group::NothingBeyondBase,
            Some(CleanupReason::PrClosed) => Group::PrClosed,
            Some(CleanupReason::RemoteGone) => Group::RemoteGone,
            Some(CleanupReason::Idle) => Group::Idle,
            None => Group::Other,
        }
    }

    fn name(&self) -> String {
        self.candidate.branch.clone().unwrap_or_else(|| {
            rampant_view::paths::basename(&self.candidate.worktree.path).to_owned()
        })
    }

    fn status_words(&self) -> String {
        match &self.status {
            Status::Idle if self.selected => String::new(),
            Status::Idle => "Not removed".into(),
            Status::Queued => "Waiting its turn".into(),
            Status::Removing(_) => "Removing…".into(),
            Status::Removed { kept: None } => "Removed".into(),
            Status::Removed { kept: Some(_) } => "Removed, branch kept".into(),
            Status::Changed(_) => "Changed, not removed".into(),
            Status::Failed(_) => "Failed".into(),
        }
    }

    /// What its second line says: why it can't go or what goes with it.
    fn note(&self) -> Option<String> {
        match &self.status {
            Status::Changed(changes) => {
                return Some(format!("Changed since you looked: {}", changes.join(", ")));
            }
            Status::Failed(why) => return Some(why.clone()),
            Status::Removed { kept: Some(why) } => return Some(format!("Branch kept: {why}")),
            _ => {}
        }
        if let Some(Err(why)) = &self.inspection {
            return Some(format!("couldn't be checked: {why}"));
        }
        let mut alerts: Vec<String> = Vec::new();
        for hold in self.holds() {
            let label = hold.label();
            let alert = match &hold {
                Hold::RecentActivity { .. } => continue,
                Hold::Locked { .. } => format!("{label}; unlock it first"),
                Hold::Operation { .. } => format!("{label}; wait for it to end"),
                Hold::NoCommit {} => format!("{label}, so it couldn't be restored"),
                Hold::Conflicts { .. } => format!("{label} a snapshot can't keep"),
                Hold::SetAside { .. } => format!("{label}, not in the snapshot"),
                Hold::AgentBusy { agents: 1 } => "stops an agent at work".into(),
                Hold::AgentBusy { agents } => format!("stops {agents} agents at work"),
                Hold::Queued { .. } => format!("drops {label}"),
                Hold::ScanIncomplete { .. } => format!("{label} and may keep running"),
                _ => label,
            };
            alerts.push(rampant_view::fmt::capitalised(&alert));
        }
        let mut rest = Vec::new();
        if self.candidate.agents > 0 {
            rest.push(format!(
                "archives {}",
                plural(self.candidate.agents as usize, "agent", "agents")
            ));
        }
        if self.candidate.terminals > 0 {
            rest.push(format!(
                "closes {}",
                plural(self.candidate.terminals as usize, "terminal", "terminals")
            ));
        }
        if !rest.is_empty() {
            alerts.push(rampant_view::fmt::capitalised(&rest.join(", ")));
        }
        (!alerts.is_empty()).then(|| alerts.join(" · "))
    }
}

/// A line of the list: a group's heading or a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Heading(Group),
    Row(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    List,
    Inspect(usize),
    Size(usize),
}

pub struct Cleanup {
    scope: Scope,
    pub rows: Vec<Row>,
    listed: Option<Result<(), String>>,
    failed: Vec<(ProjectId, String)>,
    unfolded: Vec<Group>,
    cursor: usize,
    asking: Vec<(FetchReq, Ask)>,
    asked: HashMap<FetchId, Ask>,
    /// The removals are on their way or done.
    ran: bool,
    error: Option<String>,
}

impl Cleanup {
    pub fn new(scope: Scope, out: &mut Out) -> Self {
        let project = match &scope {
            Scope::All | Scope::Picked(_) => None,
            Scope::Project(p) => Some(p.clone()),
        };
        let mut sheet = Self {
            scope,
            rows: Vec::new(),
            listed: None,
            failed: Vec::new(),
            unfolded: Vec::new(),
            cursor: 0,
            asking: Vec::new(),
            asked: HashMap::new(),
            ran: false,
            error: None,
        };
        sheet.ask(FetchReq::CleanupCandidates { project }, Ask::List, out);
        sheet
    }

    fn ask(&mut self, req: FetchReq, ask: Ask, out: &mut Out) {
        self.asking.push((req.clone(), ask));
        out.fetch(req);
    }

    fn lines(&self) -> Vec<Line> {
        let mut groups: Vec<Group> = self.rows.iter().map(Row::group).collect();
        groups.sort();
        groups.dedup();
        let mut lines = Vec::new();
        for g in groups {
            lines.push(Line::Heading(g));
            if g.folds() && !self.unfolded.contains(&g) {
                continue;
            }
            for (i, r) in self.rows.iter().enumerate() {
                if r.group() == g && (!self.ran || r.status != Status::Idle || r.selected) {
                    lines.push(Line::Row(i));
                }
            }
        }
        lines
    }

    fn open(&self, row: &Row) -> bool {
        let g = row.group();
        !g.folds() || self.unfolded.contains(&g)
    }

    fn in_flight(&self) -> usize {
        self.asking.len()
            + (self.asked.values())
                .filter(|a| !matches!(a, Ask::List))
                .count()
    }

    /// Asks the next checks and measures, two at a time: the selected
    /// rows first, held rows last.
    fn check(&mut self, out: &mut Out) {
        if self.ran {
            return;
        }
        while self.in_flight() < FETCHING_AT_ONCE {
            let waiting = |a: &Ask| {
                (self.asking.iter().map(|(_, x)| x))
                    .chain(self.asked.values())
                    .any(|x| x == a)
            };
            let mut order: Vec<usize> = (0..self.rows.len())
                .filter(|i| self.open(&self.rows[*i]))
                .collect();
            order.sort_by_key(|i| (!self.rows[*i].selected, self.rows[*i].held()));
            let next = order
                .iter()
                .find(|i| self.rows[**i].inspection.is_none() && !waiting(&Ask::Inspect(**i)))
                .map(|i| Ask::Inspect(*i))
                .or_else(|| {
                    order
                        .iter()
                        .find(|i| self.rows[**i].size.is_none() && !waiting(&Ask::Size(**i)))
                        .map(|i| Ask::Size(*i))
                });
            let Some(next) = next else { return };
            let req = match next {
                Ask::Inspect(i) => FetchReq::InspectWorktree {
                    worktree: self.rows[i].candidate.worktree.clone(),
                },
                Ask::Size(i) => FetchReq::WorktreeSize {
                    worktree: self.rows[i].candidate.worktree.clone(),
                    fresh: false,
                },
                Ask::List => return,
            };
            self.ask(req, next, out);
        }
    }

    fn selected(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|i| self.rows[*i].selected)
            .collect()
    }

    /// Whether every ticked row can go now.
    fn ready(&self) -> bool {
        let selected = self.selected();
        !selected.is_empty() && selected.iter().all(|i| self.rows[*i].removable())
    }

    fn running(&self) -> bool {
        (self.rows.iter()).any(|r| matches!(r.status, Status::Queued | Status::Removing(_)))
    }

    /// Starts the queued removals, four at a time.
    fn advance(&mut self, out: &mut Out) {
        let mut running = (self.rows.iter())
            .filter(|r| matches!(r.status, Status::Removing(_)))
            .count();
        for r in &mut self.rows {
            if running >= REMOVING_AT_ONCE {
                break;
            }
            if r.status != Status::Queued {
                continue;
            }
            let Some(Ok(i)) = &r.inspection else {
                r.status = Status::Failed("it wasn't checked".into());
                continue;
            };
            let Some(token) = i.token.clone() else {
                r.status = Status::Failed("it wasn't checked".into());
                continue;
            };
            let id = out.act(Action::RemoveWorktree {
                worktree: r.candidate.worktree.clone(),
                token,
                delete_branch: r.delete_branch,
                policy: r.policy(),
            });
            r.status = Status::Removing(id);
            running += 1;
        }
    }

    fn summary(&self) -> String {
        let removed: Vec<&Row> = (self.rows.iter())
            .filter(|r| matches!(r.status, Status::Removed { .. }))
            .collect();
        let mut parts = vec![format!(
            "Removed {}",
            plural(removed.len(), "worktree", "worktrees")
        )];
        let freed: u64 = removed
            .iter()
            .filter_map(|r| r.size.as_ref())
            .map(|s| s.bytes)
            .sum();
        if freed > 0 {
            parts.push(format!("freed about {}", bytes(freed)));
        }
        let kept = (removed.iter())
            .filter(|r| matches!(r.status, Status::Removed { kept: Some(_) }))
            .count();
        if kept > 0 {
            parts.push(format!("{} kept", plural(kept, "branch", "branches")));
        }
        let changed = (self.rows.iter())
            .filter(|r| matches!(r.status, Status::Changed(_)))
            .count();
        if changed > 0 {
            parts.push(format!("{changed} changed since you looked"));
        }
        let failed = (self.rows.iter())
            .filter(|r| matches!(r.status, Status::Failed(_)))
            .count();
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        parts.join(" · ")
    }

    fn header(&self) -> String {
        match &self.listed {
            None => return "Listing worktrees…".into(),
            Some(Err(why)) => return format!("Worktrees can't be listed: {why}"),
            Some(Ok(())) if self.rows.is_empty() => {
                return "No worktrees besides the main ones.".into();
            }
            _ => {}
        }
        if self.running() {
            let left = (self.rows.iter())
                .filter(|r| matches!(r.status, Status::Queued | Status::Removing(_)))
                .count();
            let n = (self.rows.iter())
                .filter(|r| r.status != Status::Idle)
                .count();
            return format!(
                "Removing {}: {left} to go",
                plural(n, "worktree", "worktrees")
            );
        }
        if self.ran {
            return self.summary();
        }
        let selected = self.selected();
        let mut parts = vec![format!(
            "{}, {} selected",
            plural(self.rows.len(), "candidate", "candidates"),
            selected.len()
        )];
        let measuring = selected.iter().any(|i| self.rows[*i].size.is_none());
        let freed: u64 = (selected.iter())
            .filter_map(|i| self.rows[*i].size.as_ref())
            .map(|s| s.bytes)
            .sum();
        if measuring && !selected.is_empty() {
            parts.push("measuring size…".into());
        } else if freed > 0 {
            parts.push(format!("frees about {}", bytes(freed)));
        }
        let deleting: Vec<&Row> = (selected.iter())
            .map(|i| &self.rows[*i])
            .filter(|r| r.delete_branch && r.candidate.branch.is_some())
            .collect();
        let unmerged = (deleting.iter())
            .filter(|r| {
                !r.candidate
                    .merge
                    .as_ref()
                    .is_some_and(|m| m.merged_at_head())
            })
            .count();
        parts.push(match (deleting.len(), unmerged) {
            (0, _) => "keeps every branch".into(),
            (1, 1) => "deletes 1 branch, not merged".into(),
            (n, 0) => format!("deletes {}", plural(n, "branch", "branches")),
            (n, m) => format!(
                "deletes {}, {m} not merged",
                plural(n, "branch", "branches")
            ),
        });
        parts.join(" · ")
    }

    fn remove_label(&self) -> String {
        let selected = self.selected();
        if self.running() {
            return "Removing…".into();
        }
        let unchecked = (selected.iter())
            .filter(|i| self.rows[**i].inspection.is_none())
            .count();
        match (selected.len(), unchecked) {
            (0, _) => "Remove".into(),
            (_, n) if n > 0 => format!("Checking {}…", plural(n, "worktree", "worktrees")),
            (n, _) => format!("Remove {}", plural(n, "worktree", "worktrees")),
        }
    }
}

impl View for Cleanup {
    fn title(&self, _: &Ctx) -> String {
        "Clean up worktrees".into()
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let now_ms = rampant_view::sidebar::now_ms();
        let mut lines = vec![(Kind::Muted, self.header())];
        for (project, why) in &self.failed {
            let name = (ctx.sidebar.projects.iter())
                .find(|p| p.id == *project)
                .map_or(project.0.clone(), |p| p.name.clone());
            lines.push((Kind::Bad, format!("{name}: {why}.")));
        }
        lines.push((Kind::Text, String::new()));
        let several = {
            let mut projects: Vec<&ProjectId> = self
                .rows
                .iter()
                .map(|r| &r.candidate.worktree.project)
                .collect();
            projects.dedup();
            projects.len() > 1
        };
        for (at, line) in self.lines().into_iter().enumerate() {
            let cursor = at == self.cursor;
            let pointer = if cursor { "›" } else { " " };
            match line {
                Line::Heading(g) => {
                    let count = self.rows.iter().filter(|r| r.group() == g).count();
                    let hint = match g {
                        Group::Held => " · tick the ones to remove anyway",
                        Group::Other if !self.unfolded.contains(&g) => {
                            " · not checked until you unfold it"
                        }
                        _ => "",
                    };
                    let fold = match (g.folds(), self.unfolded.contains(&g)) {
                        (true, true) => "▾ ",
                        (true, false) => "▸ ",
                        _ => "",
                    };
                    lines.push((
                        Kind::Strong,
                        format!("{pointer}{fold}{} {count}{hint}", g.heading()),
                    ));
                }
                Line::Row(i) => {
                    let r = &self.rows[i];
                    let tick = match (r.selected, r.selectable() || r.selected) {
                        (true, _) => "[x]",
                        (false, true) => "[ ]",
                        (false, false) => " - ",
                    };
                    let mut name = r.name();
                    if several {
                        let project = (ctx.sidebar.projects.iter())
                            .find(|p| p.id == r.candidate.worktree.project)
                            .map_or(String::new(), |p| p.name.clone());
                        name = format!("{project} › {name}");
                    }
                    let branch = match (r.selected, &r.candidate.branch, r.delete_branch) {
                        (false, ..) => String::new(),
                        (true, None, _) => "no branch".into(),
                        (true, Some(_), true) => "deletes branch".into(),
                        (true, Some(_), false) => "keeps branch".into(),
                    };
                    let active = r.candidate.last_activity_ms.map_or("—".to_owned(), |ms| {
                        rampant_view::sidebar::ago(ms, now_ms)
                    });
                    let size = match (&r.size, r.inspection.is_some()) {
                        (Some(s), _) => {
                            format!("{}{}", bytes(s.bytes), if s.partial { "+" } else { "" })
                        }
                        (None, _) => "…".into(),
                    };
                    let status = match self.ran {
                        true => r.status_words(),
                        false => branch,
                    };
                    let kind = match cursor {
                        true => Kind::Strong,
                        false => Kind::Text,
                    };
                    lines.push((
                        kind,
                        format!("{pointer} {tick} {name}  {status}  {active}  {size}"),
                    ));
                    if let Some(note) = r.note() {
                        lines.push((Kind::Muted, format!("      {note}")));
                    }
                }
            }
        }
        if let Some(error) = &self.error {
            lines.push((Kind::Bad, error.clone()));
        }
        let keys = match (self.ran, self.running()) {
            (true, false) => vec![
                sheet::button("Enter", "Done"),
                sheet::button("r", "Recently removed…"),
            ],
            (_, true) => vec![sheet::button("Esc", "Hide")],
            _ => vec![
                sheet::button("Space", "Tick"),
                sheet::button("b", "Branch"),
                sheet::danger("Enter", self.remove_label()),
                sheet::button("Esc", "Cancel"),
            ],
        };
        sheet::draw(ctx.theme, &lines, &keys, area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let lines = self.lines();
        let line = lines.get(self.cursor).copied();
        if self.ran && !self.running() {
            if is(p, "enter") {
                out.ui(Ui::Close);
            } else if is(p, "r") {
                let project = match &self.scope {
                    Scope::Project(p) => Some(p.clone()),
                    Scope::All | Scope::Picked(_) => self
                        .rows
                        .first()
                        .map(|r| r.candidate.worktree.project.clone()),
                };
                if let Some(project) = project {
                    out.ui(Ui::Close);
                    let what = super::Do::Removed(project);
                    out.ui(Ui::Shell(crate::shell::Pick::Work(Box::new(what))));
                }
            } else {
                return false;
            }
            return true;
        }
        if self.running() {
            return false;
        }
        if is(p, "up") || is(p, "k") {
            self.cursor = self.cursor.saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.cursor = (self.cursor + 1).min(lines.len().saturating_sub(1));
        } else if is(p, "space")
            // Enter unfolds a folded group; on any other line it removes.
            || (is(p, "enter") && matches!(line, Some(Line::Heading(g)) if g.folds()))
        {
            match line {
                Some(Line::Heading(g)) if g.folds() => {
                    match self.unfolded.iter().position(|u| *u == g) {
                        Some(at) => {
                            self.unfolded.remove(at);
                            for r in &mut self.rows {
                                if r.group() == g {
                                    r.selected = false;
                                }
                            }
                        }
                        None => self.unfolded.push(g),
                    }
                    self.check(out);
                }
                Some(Line::Heading(g)) => {
                    let rows: Vec<usize> = (0..self.rows.len())
                        .filter(|i| self.rows[*i].group() == g && self.rows[*i].selectable())
                        .collect();
                    let all = rows.iter().all(|i| self.rows[*i].selected);
                    for i in rows {
                        self.rows[i].selected = !all;
                        self.rows[i].touched = true;
                    }
                }
                Some(Line::Row(i)) => {
                    let r = &mut self.rows[i];
                    if r.selected || r.selectable() {
                        r.selected = !r.selected;
                        r.touched = true;
                    }
                }
                None => {}
            }
        } else if is(p, "b") {
            if let Some(Line::Row(i)) = line {
                let r = &mut self.rows[i];
                if r.candidate.branch.is_some() {
                    r.delete_branch = !r.delete_branch;
                }
            }
        } else if is(p, "enter") {
            if !ctx.sync.state().can_act() {
                self.error = Some("rampantd isn't connected.".into());
                return true;
            }
            if !self.ready() {
                return true;
            }
            for r in &mut self.rows {
                if r.selected {
                    r.status = Status::Queued;
                }
            }
            self.ran = true;
            self.cursor = 0;
            self.advance(out);
        } else {
            return false;
        }
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if let Some(at) = self.asking.iter().position(|(r, _)| r == req) {
            let (_, ask) = self.asking.remove(at);
            self.asked.insert(id, ask);
        }
    }

    fn fetched(
        &mut self,
        _: &Ctx,
        id: FetchId,
        body: &Result<FetchBody, FetchError>,
        out: &mut Out,
    ) {
        let Some(ask) = self.asked.remove(&id) else {
            return;
        };
        match (ask, body) {
            (Ask::List, Ok(FetchBody::CleanupCandidates { rows, failed })) => {
                self.rows = rows.iter().cloned().map(Row::new).collect();
                // Only those chosen, each selected.
                if let Scope::Picked(picked) = &self.scope {
                    self.rows.retain(|r| picked.contains(&r.candidate.worktree));
                    for r in &mut self.rows {
                        r.selected = true;
                    }
                }
                self.failed = failed.clone();
                self.listed = Some(Ok(()));
            }
            (Ask::List, Ok(_)) => {
                self.listed = Some(Err("rampantd answered something else".into()))
            }
            (Ask::List, Err(e)) => self.listed = Some(Err(fetch_error(e))),
            (Ask::Inspect(i), body) => {
                let Some(r) = self.rows.get_mut(i) else {
                    return;
                };
                match body {
                    Ok(FetchBody::InspectWorktree { inspection }) => {
                        if r.candidate.branch.is_none() {
                            r.candidate.branch = inspection.branch.clone();
                        }
                        if inspection.last_activity_ms.is_some() {
                            r.candidate.last_activity_ms = inspection.last_activity_ms;
                        }
                        r.inspection = Some(Ok(inspection.clone()));
                        let merged =
                            (r.candidate.merge.as_ref()).is_some_and(|m| m.merged_at_head());
                        r.delete_branch = r.delete_branch && merged && !r.held();
                        let ignored = (inspection.holds.iter())
                            .any(|h| matches!(h, Hold::IgnoredFiles { .. }));
                        if r.held() || !r.selectable() || (ignored && !r.touched) {
                            r.selected = false;
                        }
                    }
                    Ok(_) => r.inspection = Some(Err("rampantd answered something else".into())),
                    Err(e) => {
                        r.inspection = Some(Err(fetch_error(e)));
                        r.selected = false;
                    }
                }
            }
            (Ask::Size(i), Ok(FetchBody::WorktreeSize { size })) => {
                if let Some(r) = self.rows.get_mut(i) {
                    r.size = Some(size.clone());
                }
            }
            (Ask::Size(i), _) => {
                if let Some(r) = self.rows.get_mut(i) {
                    r.size = Some(WorktreeSize::default());
                }
            }
        }
        self.check(out);
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(r) = (self.rows.iter_mut()).find(|r| r.status == Status::Removing(id)) else {
            return;
        };
        r.status = match result {
            ActResult::Done { created, .. } => Status::Removed {
                kept: match created {
                    Some(rampant_protocol::Created::Removed {
                        branch: RemovedBranch::NotDeleted { reason, .. },
                        ..
                    }) => Some(reason.clone()),
                    _ => None,
                },
            },
            ActResult::Rejected {
                reason:
                    Rejection::WorktreeChanged {
                        changes,
                        inspection,
                        ..
                    },
            } => {
                if let Some(i) = inspection {
                    r.inspection = Some(Ok(i.clone()));
                }
                Status::Changed(changes.clone())
            }
            ActResult::Rejected {
                reason: Rejection::WorktreeFailed(f),
            } => {
                if let Some(row) = super::setup::row(ctx, id)
                    && row.attempt == id
                {
                    out.act(Action::DismissWorktreeOp {
                        op: id,
                        attempt: id,
                    });
                }
                Status::Failed(failed_words(f))
            }
            ActResult::Rejected { reason } => Status::Failed(describe(reason)),
        };
        self.advance(out);
        if !self.running() {
            let failed = (self.rows.iter()).any(|r| matches!(r.status, Status::Failed(_)));
            let summary = self.summary();
            match failed {
                true => out.message(
                    crate::status::Tone::Bad,
                    format!("{summary}. Restore one from Recently removed in its project's menu."),
                ),
                false => out.message(crate::status::Tone::Good, summary),
            }
        }
        let _ = WorktreeRef::clone;
    }
}
