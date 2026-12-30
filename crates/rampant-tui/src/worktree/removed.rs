//! A project's recently removed worktrees, as the desktop app lists them:
//! newest first, those already on the base folded into one last line,
//! each restored by Enter (`RestoreWorktree`) as a new worktree.

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, Created, FetchBody, FetchError, FetchId, FetchReq, ProjectId, RemovalReason,
    RemovedWorktree, WorktreeRef,
};
use rampant_view::actions::draft::describe;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::fetch_error;
use super::sheet::{self, Kind};
use crate::keys::is;
use crate::views::{Ctx, Key, Out, Ui, View};

/// What a removed worktree's row says after its name.
pub fn removed_detail(name: &str, branch: Option<&str>, ago: &str) -> String {
    match branch {
        Some(branch) if branch == name => format!("Removed {ago}"),
        branch => format!("{} · removed {ago}", branch.unwrap_or("detached")),
    }
}

pub fn removed_ago(ms: i64, now_ms: i64) -> String {
    match rampant_view::sidebar::ago(ms, now_ms).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

pub struct Removed {
    project: ProjectId,
    name: String,
    req: FetchReq,
    asked: Option<FetchId>,
    rows: Option<Result<Vec<RemovedWorktree>, String>>,
    base: Option<String>,
    /// The landed ones show.
    unfolded: bool,
    pub selected: usize,
    restoring: Option<(ActionId, usize)>,
    error: Option<String>,
}

impl Removed {
    pub fn new(project: ProjectId, name: String, out: &mut Out) -> Self {
        let req = FetchReq::RemovedWorktrees {
            project: project.clone(),
            landed: true,
        };
        out.fetch(req.clone());
        Self {
            project,
            name,
            req,
            asked: None,
            rows: None,
            base: None,
            unfolded: false,
            selected: 0,
            restoring: None,
            error: None,
        }
    }

    /// The rows shown, by index into the list, and how many landed ones
    /// fold into the last line.
    fn shown(&self) -> (Vec<usize>, usize) {
        let Some(Ok(rows)) = &self.rows else {
            return (Vec::new(), 0);
        };
        let mut shown: Vec<usize> = (0..rows.len()).filter(|i| !rows[*i].landed).collect();
        let landed: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].landed).collect();
        if self.unfolded {
            shown.extend(&landed);
            return (shown, 0);
        }
        (shown, landed.len())
    }

    fn row_name(r: &RemovedWorktree) -> String {
        rampant_view::paths::basename(&r.path).to_owned()
    }
}

impl View for Removed {
    fn title(&self, _: &Ctx) -> String {
        format!("Recently removed in {}", self.name)
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        let mut lines = vec![(
            Kind::Muted,
            "Restoring brings a worktree back with the changes and commits it had, as a new worktree."
                .to_owned(),
        )];
        lines.push((Kind::Text, String::new()));
        let now_ms = rampant_view::sidebar::now_ms();
        match &self.rows {
            None => lines.push((Kind::Muted, "Loading…".into())),
            Some(Err(why)) => lines.push((Kind::Bad, why.clone())),
            Some(Ok(rows)) if rows.is_empty() => lines.push((
                Kind::Muted,
                "No worktree of this project was removed in the last 30 days.".into(),
            )),
            Some(Ok(rows)) => {
                let (shown, folded) = self.shown();
                for (at, i) in shown.iter().enumerate() {
                    let r = &rows[*i];
                    let name = Self::row_name(r);
                    let tag = match r.reason {
                        Some(RemovalReason::Merged) => "  PR merged",
                        Some(RemovalReason::Cleanup) => "  cleanup",
                        _ => "",
                    };
                    let detail = removed_detail(
                        &name,
                        r.branch.as_deref(),
                        &removed_ago(r.removed_ms, now_ms),
                    );
                    let restoring = self.restoring.is_some_and(|(_, x)| x == *i);
                    let mark = match (at == self.selected, restoring) {
                        (_, true) => "Restoring…",
                        (true, false) => "↵ Restore",
                        _ => "",
                    };
                    let kind = match at == self.selected {
                        true => Kind::Strong,
                        false => Kind::Text,
                    };
                    lines.push((kind, format!("{name}{tag}  {detail}  {mark}")));
                }
                if folded > 0 {
                    let on = self.base.as_deref().unwrap_or("the base branch");
                    let what = match shown.is_empty() {
                        true => rampant_core::fmt::plural(
                            folded,
                            "removed worktree",
                            "removed worktrees",
                        ),
                        false => format!("{folded} more"),
                    };
                    let kind = match self.selected == shown.len() {
                        true => Kind::Strong,
                        false => Kind::Muted,
                    };
                    lines.push((kind, format!("{what}, already on {on}")));
                }
            }
        }
        if let Some(error) = &self.error {
            lines.push((Kind::Bad, error.clone()));
        }
        let keys = [
            sheet::button("Enter", "Restore"),
            sheet::button("Esc", "Close"),
        ];
        sheet::draw(ctx.theme, &lines, &keys, area, buf);
    }

    fn key(&mut self, ctx: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        let (shown, folded) = self.shown();
        let count = shown.len() + usize::from(folded > 0);
        if is(p, "up") || is(p, "k") {
            self.selected = self.selected.saturating_sub(1);
        } else if is(p, "down") || is(p, "j") {
            self.selected = (self.selected + 1).min(count.saturating_sub(1));
        } else if is(p, "enter") {
            if self.selected == shown.len() && folded > 0 {
                self.unfolded = true;
                return true;
            }
            let Some(i) = shown.get(self.selected).copied() else {
                return true;
            };
            let Some(Ok(rows)) = &self.rows else {
                return true;
            };
            if self.restoring.is_some() {
                return true;
            }
            if !ctx.sync.state().can_act() {
                self.error = Some("rampantd isn't connected.".into());
                return true;
            }
            let id = out.act(Action::RestoreWorktree {
                project: self.project.clone(),
                snapshot: rows[i].snapshot.clone(),
            });
            self.restoring = Some((id, i));
        } else {
            return false;
        }
        true
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if *req == self.req && self.asked.is_none() {
            self.asked = Some(id);
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        if self.asked != Some(id) {
            return;
        }
        self.rows = Some(match body {
            Ok(FetchBody::RemovedWorktrees { snapshots, base }) => {
                self.base = base.clone();
                let mut rows = snapshots.clone();
                rows.sort_by_key(|r| std::cmp::Reverse(r.removed_ms));
                Ok(rows)
            }
            Ok(_) => Err("rampantd answered something else.".into()),
            Err(e) => Err(fetch_error(e)),
        });
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some((sent, i)) = self.restoring else {
            return;
        };
        if sent != id {
            return;
        }
        self.restoring = None;
        let name = match &self.rows {
            Some(Ok(rows)) => rows.get(i).map(Self::row_name).unwrap_or_default(),
            _ => String::new(),
        };
        match result {
            ActResult::Done {
                created: Some(Created::Worktree { path, .. }),
                ..
            } => {
                out.message(crate::status::Tone::Good, format!("Restored {name}"));
                out.ui(Ui::Close);
                out.ui(Ui::Select(crate::sidebar::Item::Worktree(WorktreeRef {
                    project: self.project.clone(),
                    path: path.clone(),
                })));
            }
            ActResult::Done { .. } => out.ui(Ui::Close),
            ActResult::Rejected { reason } => {
                self.error = Some(format!("Not restored: {}", describe(reason)))
            }
        }
    }
}
