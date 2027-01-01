//! "Make this a rule": a correction handed to a new agent, to capture it
//! as a lint rule or a test in the codebase, so no agent makes the
//! mistake again. The rule lives in the codebase; Rampant only finds,
//! proposes and dispatches it.
//!
//! The work is dispatched as a new worktree with an agent prompted to
//! write it ([`Action::CreateWorktree`]). [`dispatch`] is the one place
//! that decides how, for a task ledger to take over.

use rampant_protocol::{Action, ProjectId};
use rampant_view::sidebar::SidebarModel;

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

/// What dispatches the rule's work in `project`: a new worktree whose
/// agent is sent [`prompt`].
pub fn dispatch(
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
