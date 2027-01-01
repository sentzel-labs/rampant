//! "Make this a rule": a correction handed to a new agent, to capture it
//! as a lint rule or a test in the codebase, so no agent makes the
//! mistake again. The rule lives in the codebase; Rampant only finds,
//! proposes and dispatches it.
//!
//! The work is added to the ledger as a task ([`task`]), which a worker
//! takes up; only if the ledger rejects it does a new worktree's agent
//! get the prompt instead ([`worktree`]).

use rampant_model::ActionId;
use rampant_protocol::{ActResult, Action, ProjectId, TaskCall};
use rampant_view::sidebar::SidebarModel;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::status::Tone;
use crate::views::{Ctx, Key, Out, Ui, View};

/// The prompt asking an agent to turn `correction` into a check;
/// `context` says where it was said, if anywhere in particular.
pub fn prompt(correction: &str, context: Option<&str>) -> String {
    let mut text = format!(
        "Turn this correction into a check, so no agent makes the mistake again:\n\n\
         > {}\n\n\
         Capture it in the codebase as a lint rule (in the project's linter \
         configuration, or a small custom lint) or as a test that fails when the \
         mistake is made. Prefer whatever the project already uses. Make sure the \
         check passes on the current code, and keep the change small.",
        correction.trim().replace('\n', "\n> ")
    );
    if let Some(context) = context {
        text.push_str(&format!("\n\nIt was said {context}."));
    }
    text
}

/// The ledger task capturing `correction` in `project`.
pub fn task(project: &ProjectId, correction: &str, context: Option<&str>) -> Action {
    let line = correction.trim().lines().next().unwrap_or_default();
    let short: String = line.chars().take(60).collect();
    let cut = if short.len() < correction.trim().len() {
        "…"
    } else {
        ""
    };
    Action::Task(TaskCall::Add {
        project: project.clone(),
        title: format!("Make a rule: {short}{cut}"),
        body: prompt(correction, context),
        accept: "A lint rule or test in the codebase that fails on the corrected pattern \
                 and passes on the current code."
            .to_owned(),
        priority: 0,
        after: Vec::new(),
        from: None,
    })
}

/// The fallback when the ledger refuses the task: a new worktree whose
/// agent is sent [`prompt`].
pub fn worktree(
    model: &SidebarModel,
    project: &ProjectId,
    correction: &str,
    context: Option<&str>,
) -> Action {
    Action::CreateWorktree {
        project: project.clone(),
        start: None,
        name: String::new(),
        base: None,
        pr: None,
        prompt: Some(prompt(correction, context)),
        attachments: Vec::new(),
        agent: true,
        harness: crate::launch::branch::new_harness(model, project, None),
        from: None,
        model: None,
        effort: None,
        mode: None,
        issue: None,
        issue_title: None,
        last_picked: false,
    }
}

/// Dispatches a rule: adds the ledger task as it opens, and starts a
/// worktree in its place only if the ledger rejects it.
pub struct Dispatch {
    project: ProjectId,
    correction: String,
    context: Option<String>,
    sent: Option<ActionId>,
    said: String,
}

impl Dispatch {
    pub fn new(project: ProjectId, correction: String, context: Option<String>) -> Self {
        Self {
            project,
            correction,
            context,
            sent: None,
            said: "Adding a task to write the rule…".to_owned(),
        }
    }
}

impl View for Dispatch {
    fn title(&self, _: &Ctx) -> String {
        "Make this a rule".to_owned()
    }

    fn opened(&mut self, _: &Ctx, out: &mut Out) {
        let action = task(&self.project, &self.correction, self.context.as_deref());
        self.sent = Some(out.act(action));
    }

    fn render(&self, ctx: &Ctx, area: Rect, buf: &mut Buffer) {
        Paragraph::new(Line::from(Span::styled(
            format!(" {}", self.said),
            ctx.styles.muted(),
        )))
        .render(area, buf);
    }

    fn key(&mut self, _: &Ctx, key: &Key, out: &mut Out) -> bool {
        if crate::keys::is(key.pressed, "escape") {
            out.ui(Ui::Close);
        }
        true
    }

    fn acked(&mut self, ctx: &Ctx, id: ActionId, result: &ActResult, out: &mut Out) {
        if self.sent != Some(id) {
            return;
        }
        self.sent = None;
        match result {
            ActResult::Rejected { .. } => {
                let action = worktree(
                    ctx.sidebar,
                    &self.project,
                    &self.correction,
                    self.context.as_deref(),
                );
                out.act(action);
                out.message(Tone::Plain, "Started an agent to write the rule");
            }
            _ => out.message(Tone::Good, "Added a task to write the rule"),
        }
        out.ui(Ui::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_quotes_the_correction_and_asks_for_a_check() {
        let text = prompt("don't unwrap\nin library code", Some("reviewing `feature`"));
        assert!(text.contains("> don't unwrap\n> in library code"), "{text}");
        assert!(text.contains("lint rule"));
        assert!(text.contains("a test that fails"));
        assert!(text.ends_with("It was said reviewing `feature`."));
    }
}
