//! The agent's goal, for a harness that takes one: what it is called at
//! each status, its objective on one line, and what it has spent.

use rampant_model::{Goal, GoalStatus};

/// What the strip and the transcript call a goal at `status`, `working`
/// on it in a turn now.
pub fn label(status: GoalStatus, working: bool) -> &'static str {
    match status {
        GoalStatus::Active if working => "Pursuing goal",
        GoalStatus::Active => "Goal set",
        GoalStatus::Paused => "Goal paused",
        GoalStatus::Blocked => "Goal blocked",
        GoalStatus::UsageLimited => "Goal hit a usage limit",
        GoalStatus::BudgetLimited => "Goal reached its token budget",
        GoalStatus::Complete => "Goal complete",
    }
}

/// The first nonempty line, with an ellipsis if any content is hidden.
pub fn preview(objective: &str) -> String {
    const SHOWN: usize = 80;
    let objective = objective.trim();
    let first = objective
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default();
    let shown: String = first.chars().take(SHOWN).collect();
    if shown.len() < objective.len() {
        format!("{}…", shown.trim_end())
    } else {
        shown
    }
}

/// What the goal has spent: its time, and its tokens against its budget
/// if it has one.
pub fn spent(goal: &Goal) -> Option<String> {
    let tokens = |n: u64| match n {
        n if n >= 1000 => format!("{}k", (n + 500) / 1000),
        n => n.to_string(),
    };
    let mut parts = Vec::new();
    if goal.time_used_secs > 0 {
        parts.push(crate::fmt::duration(goal.time_used_secs as i64));
    }
    match goal.token_budget {
        Some(budget) => parts.push(format!(
            "{} / {} tokens",
            tokens(goal.tokens_used),
            tokens(budget)
        )),
        None if goal.tokens_used > 0 => parts.push(format!("{} tokens", tokens(goal.tokens_used))),
        None => {}
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
