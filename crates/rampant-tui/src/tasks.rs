//! Tasks (`show-tasks`): the factory ledger of the selected project, else
//! of every project, in the main pane, by state, each with its worktree.
//! `a` adds a task by its title, `x` drops the one under the cursor, `r`
//! retries it, `d` marks it done, Enter opens its worktree and `u` asks
//! again.

use rampant_model::ActionId;
use rampant_protocol::{
    ActResult, Action, FetchBody, FetchError, FetchId, FetchReq, ProjectId, Task, TaskCall,
    TaskState, WorktreeRef,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::keys::is;
use crate::pickers::input::Input;
use crate::sidebar::Item;
use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

const PROMPT: &str = "  New task: ";

#[derive(Default)]
pub struct TasksView {
    /// The project shown, and that new tasks go to; every project's shown
    /// without one.
    project: Option<ProjectId>,
    /// Sorted as shown: by state, then newest first.
    tasks: Vec<Task>,
    cursor: usize,
    error: Option<String>,
    /// The title of a task being added.
    adding: Option<Input>,
    waiting: bool,
    asked: Option<FetchId>,
    acting: Vec<ActionId>,
}

impl TasksView {
    pub fn new(project: Option<ProjectId>) -> Self {
        Self {
            project,
            ..Self::default()
        }
    }

    fn ask(&mut self, out: &mut Out) {
        self.waiting = true;
        self.asked = None;
        out.fetch(FetchReq::Tasks {
            project: self.project.clone(),
        });
    }

    fn set(&mut self, mut tasks: Vec<Task>) {
        let rank = |s: TaskState| TaskState::ALL.iter().position(|a| *a == s);
        tasks.sort_by_key(|t| (rank(t.state), std::cmp::Reverse(t.id)));
        self.tasks = tasks;
        self.cursor = self.cursor.min(self.tasks.len().saturating_sub(1));
    }

    fn current(&self) -> Option<&Task> {
        self.tasks.get(self.cursor)
    }

    fn call(&mut self, call: TaskCall, out: &mut Out) {
        let id = out.act(Action::Task(call));
        self.acting.push(id);
    }

    fn lines(&self, ctx: &Ctx) -> Vec<Line<'static>> {
        let muted = ctx.styles.muted();
        let text = ctx.styles.text();
        let accent = ctx.styles.accent();
        let mut lines = vec![
            Line::default(),
            Line::from(Span::styled(
                "  a add · x drop · r retry · d done · enter open worktree · u refresh",
                muted,
            )),
            Line::default(),
        ];
        if self.adding.is_some() {
            // The input draws itself over this line.
            lines.push(Line::default());
            lines.push(Line::default());
        }
        if let Some(error) = &self.error {
            lines.push(Line::from(Span::styled(format!("  {error}"), muted)));
            return lines;
        }
        if self.tasks.is_empty() {
            let shown = match self.waiting || self.asked.is_some() {
                true => "  Reading the ledger…",
                false => "  No tasks. Add one with a, or `rampant task add`.",
            };
            lines.push(Line::from(Span::styled(shown, muted)));
            return lines;
        }
        let mut last = None;
        for (i, t) in self.tasks.iter().enumerate() {
            if last != Some(t.state) {
                if last.is_some() {
                    lines.push(Line::default());
                }
                lines.push(Line::from(Span::styled(
                    format!("  {}", heading(t.state)),
                    accent,
                )));
                last = Some(t.state);
            }
            let mut spans = vec![Span::styled(format!("  {:>4}  {}", t.id, t.title), text)];
            if !t.after.is_empty() {
                let after: Vec<String> = t.after.iter().map(u64::to_string).collect();
                spans.push(Span::styled(format!("  after {}", after.join(", ")), muted));
            }
            if let Some(w) = &t.worktree {
                let name = w.rsplit('/').next().unwrap_or(w);
                spans.push(Span::styled(format!("  ⎇ {name}"), muted));
            }
            if let Some(note) = &t.note {
                spans.push(Span::styled(format!("  {note}"), muted));
            }
            let mut line = Line::from(spans);
            if i == self.cursor {
                line = line.style(ctx.styles.selected(ctx.focused));
            }
            lines.push(line);
        }
        lines
    }
}

fn heading(state: TaskState) -> &'static str {
    match state {
        TaskState::Running => "Running",
        TaskState::NeedsHuman => "Needs you",
        TaskState::Ready => "Ready",
        TaskState::Blocked => "Blocked",
        TaskState::Done => "Done",
        TaskState::Dropped => "Dropped",
    }
}

impl View for TasksView {
    fn title(&self, _: &Ctx) -> String {
        "Tasks".to_owned()
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        self.ask(out);
    }

    fn takes_focus(&self) -> bool {
        true
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.lines(ctx)).render(area, buf);
        if let Some(input) = &self.adding {
            let row = Rect {
                y: area.y + 3,
                height: 1,
                ..area
            };
            if row.bottom() <= area.bottom() {
                input.render(PROMPT, "title, then Enter", ctx.styles, row, buf);
            }
        }
    }

    fn cursor(&self, _: &Ctx, area: Rect) -> Option<(u16, u16)> {
        let input = self.adding.as_ref()?;
        let row = Rect {
            y: area.y + 3,
            height: 1,
            ..area
        };
        Some(input.cursor_at(PROMPT, row))
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        let p = key.pressed;
        if let Some(input) = &mut self.adding {
            if is(p, "escape") {
                self.adding = None;
            } else if is(p, "enter") {
                let title = input.text().trim().to_owned();
                self.adding = None;
                let project = self
                    .project
                    .clone()
                    .or_else(|| self.current().map(|t| t.project.clone()));
                match (project, title.is_empty()) {
                    (_, true) => {}
                    (None, false) => {
                        out.message(Tone::Bad, "Select a project in the sidebar first")
                    }
                    (Some(project), false) => self.call(
                        TaskCall::Add {
                            project,
                            title,
                            body: String::new(),
                            accept: String::new(),
                            priority: 0,
                            after: Vec::new(),
                            from: None,
                        },
                        out,
                    ),
                }
            } else {
                let _ = input.key(p);
            }
            return true;
        }
        if is(p, "down") || is(p, "j") {
            self.cursor = (self.cursor + 1).min(self.tasks.len().saturating_sub(1));
        } else if is(p, "up") || is(p, "k") {
            self.cursor = self.cursor.saturating_sub(1);
        } else if is(p, "a") {
            self.adding = Some(Input::default());
        } else if is(p, "x") {
            if let Some(id) = self.current().map(|t| t.id) {
                self.call(TaskCall::Drop { id }, out);
            }
        } else if is(p, "r") {
            if let Some(id) = self.current().map(|t| t.id) {
                self.call(TaskCall::Retry { id, note: None }, out);
            }
        } else if is(p, "d") {
            if let Some(id) = self.current().map(|t| t.id) {
                self.call(TaskCall::Done { id }, out);
            }
        } else if is(p, "enter") {
            match self.current() {
                Some(Task {
                    worktree: Some(path),
                    project,
                    ..
                }) => out.ui(Ui::Select(Item::Worktree(WorktreeRef {
                    project: project.clone(),
                    path: path.clone(),
                }))),
                Some(_) => out.message(Tone::Plain, "This task has no worktree yet"),
                None => {}
            }
        } else if is(p, "u") {
            self.ask(out);
        } else if is(p, "escape") || is(p, "q") {
            out.ui(Ui::FocusSidebar);
        } else {
            return false;
        }
        true
    }

    fn paste(&mut self, _: &Ctx, text: &str, _: &mut Out) -> bool {
        match &mut self.adding {
            Some(input) => {
                input.insert(text);
                true
            }
            None => false,
        }
    }

    fn acked(&mut self, _: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        let Some(at) = self.acting.iter().position(|a| *a == id) else {
            return;
        };
        self.acting.remove(at);
        if let ActResult::Rejected { reason } = result {
            let text = match reason {
                rampant_protocol::Rejection::BadTask { reason } => reason.clone(),
                other => format!("{other:?}"),
            };
            out.message(Tone::Bad, text);
        }
        self.ask(out);
    }

    fn fetch_sent(&mut self, id: FetchId, req: &FetchReq) {
        if self.waiting && matches!(req, FetchReq::Tasks { .. }) {
            self.waiting = false;
            self.asked = Some(id);
        }
    }

    fn fetched(&mut self, _: &Ctx, id: FetchId, body: &Result<FetchBody, FetchError>, _: &mut Out) {
        if self.asked != Some(id) {
            return;
        }
        self.asked = None;
        match body {
            Ok(FetchBody::Tasks { tasks }) => {
                self.error = None;
                self.set(tasks.clone());
            }
            Err(FetchError::Superseded {}) => {}
            Err(FetchError::Internal { message } | FetchError::InvalidInput { message }) => {
                self.error = Some(message.clone());
            }
            Err(_) => self.error = Some("rampantd can't tell".into()),
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
