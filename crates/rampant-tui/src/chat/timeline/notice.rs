//! What a notice's divider says, and in which tone, as the desktop's
//! chat words them.

use rampant_model::{
    GoalStatus, InterruptReason, ItemStatus, Notice, ResetCause, RewoundFiles, RunOutcome,
};

/// How a notice reads: in passing, as a warning, or as a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Faint,
    Wait,
    Fail,
}

/// What `notice` says, as an item in `status`.
pub fn text(notice: &Notice, status: ItemStatus) -> (String, Tone) {
    match notice {
        Notice::Compacting {} if status != ItemStatus::Streaming => {
            ("Compaction stopped".to_owned(), Tone::Wait)
        }
        Notice::ProviderRetry { retry } => {
            let mut label = "Retried".to_owned();
            match (retry.attempt, retry.max_attempts) {
                (Some(a), Some(m)) => label.push_str(&format!(" ({a}/{m})")),
                (Some(a), None) => label.push_str(&format!(" ({a})")),
                (None, Some(m)) => label.push_str(&format!(" (up to {m})")),
                (None, None) => {}
            }
            if let Some(reason) = (retry.reason.as_deref().map(str::trim)).filter(|r| !r.is_empty())
            {
                label.push_str(": ");
                label.push_str(&reason.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            (label, Tone::Wait)
        }
        Notice::Compacted {
            pre_tokens,
            post_tokens,
        } => {
            let k = |n: u64| format!("{}k", (n + 500) / 1000);
            let text = match (pre_tokens, post_tokens) {
                (Some(a), Some(b)) => format!("Context compacted · {} → {} tokens", k(*a), k(*b)),
                _ => "Context compacted".to_owned(),
            };
            (text, Tone::Faint)
        }
        Notice::Compacting {} => ("Compacting context…".to_owned(), Tone::Faint),
        Notice::CompactFailed { message } => (
            match message {
                Some(message) => format!("Couldn't compact context · {message}"),
                None => "Couldn't compact context".to_owned(),
            },
            Tone::Fail,
        ),
        Notice::ContextReset { cause } => (reset_text(*cause).to_owned(), Tone::Faint),
        Notice::Interrupted {} => ("Interrupted".to_owned(), Tone::Wait),
        Notice::Vcs { kind, branch, .. } => (vcs_text(kind, branch.as_deref()), Tone::Faint),
        Notice::Published {
            provider,
            identifier,
            action,
            ..
        } => (
            published_text(provider, identifier, action.as_deref()),
            Tone::Faint,
        ),
        Notice::Note { text, warn, .. } => {
            (text.clone(), if *warn { Tone::Wait } else { Tone::Faint })
        }
        Notice::ModelChanged { model } => (
            format!(
                "Model changed to {}",
                rampant_model::model_short_name(model)
            ),
            Tone::Faint,
        ),
        Notice::Goal { objective, status } => goal_text(objective, *status),
        Notice::RunEnded { outcome } => (run_ended(outcome), Tone::Faint),
        Notice::Restarted { .. } => ("Started the agent again".to_owned(), Tone::Faint),
        Notice::Error { message } => (format!("Error · {message}"), Tone::Fail),
        Notice::SignedOut {} => (
            "Not signed in · sign the agent in in a terminal, then send again".to_owned(),
            Tone::Fail,
        ),
        Notice::Forked { title, .. } => (
            match title {
                Some(title) => format!("Forked from “{title}”"),
                None => "Forked from another session".to_owned(),
            },
            Tone::Faint,
        ),
        Notice::SideChat { title, .. } => (
            match title {
                Some(title) => format!("Context from “{title}”"),
                None => "Context from another session".to_owned(),
            },
            Tone::Faint,
        ),
        Notice::HandedOver { harness, title, .. } => (
            match title {
                Some(title) => format!("Handed over from {} · “{title}”", harness.short_name()),
                None => format!("Handed over from {}", harness.short_name()),
            },
            Tone::Faint,
        ),
        Notice::Moved {
            from, to, changes, ..
        } => (rampant_model::moved_text(from, to, *changes), Tone::Faint),
        Notice::Imported { omitted, .. } => (
            match omitted {
                0 => "Earlier, outside Rampant".to_owned(),
                1 => "Earlier, outside Rampant · 1 earlier prompt not shown".to_owned(),
                n => format!("Earlier, outside Rampant · {n} earlier prompts not shown"),
            },
            Tone::Faint,
        ),
        Notice::Rewound {
            prompt,
            files,
            context,
            ..
        } => (rewound(prompt, files, *context), Tone::Faint),
    }
}

fn goal_text(objective: &str, status: Option<GoalStatus>) -> (String, Tone) {
    let objective = objective.split_whitespace().collect::<Vec<_>>().join(" ");
    let objective = super::lines::ellipsis(&objective, 80);
    match status {
        Some(status) => (
            format!("{} · {objective}", goal_label(status)),
            match status {
                GoalStatus::Active | GoalStatus::Paused | GoalStatus::Complete => Tone::Faint,
                _ => Tone::Wait,
            },
        ),
        None => (format!("Goal cleared · {objective}"), Tone::Faint),
    }
}

/// A goal's status in words.
pub fn goal_label(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "Goal set",
        GoalStatus::Paused => "Goal paused",
        GoalStatus::Blocked => "Goal blocked",
        GoalStatus::UsageLimited => "Goal stopped by the usage limit",
        GoalStatus::BudgetLimited => "Goal's budget spent",
        GoalStatus::Complete => "Goal met",
    }
}

fn reset_text(cause: ResetCause) -> &'static str {
    match cause {
        ResetCause::Clear | ResetCause::Other => "Context cleared",
        ResetCause::PlanExit => "Context cleared to carry out the plan",
        ResetCause::FreshSession => "Context cleared for a fresh session",
        ResetCause::Onboarding => "Context cleared after onboarding",
    }
}

fn vcs_text(kind: &str, branch: Option<&str>) -> String {
    let on = |word: &str, joint: &str| match branch {
        Some(b) => format!("{word}{joint}{b}"),
        None => word.to_owned(),
    };
    match kind {
        "commit" => on("Committed", " on "),
        "push" => on("Pushed", " "),
        "checkout" => on("Switched branch", " to "),
        "pull" => on("Pulled", " into "),
        "merge" => on("Merged", " into "),
        "rebase" => on("Rebased", " "),
        other => on(&format!("Changed the repository ({other})"), " on "),
    }
}

fn published_text(provider: &str, identifier: &str, action: Option<&str>) -> String {
    let change = match provider {
        "gitlab" => format!("MR !{identifier}"),
        "gerrit" => format!("change {identifier}"),
        _ => format!("PR #{identifier}"),
    };
    match action {
        Some("created") => format!("Opened {change}"),
        Some("edited") => format!("Edited {change}"),
        Some("merged") => format!("Merged {change}"),
        Some("commented") => format!("Commented on {change}"),
        Some("closed") => format!("Closed {change}"),
        Some("reopened") => format!("Reopened {change}"),
        Some("ready") => format!("Marked {change} ready for review"),
        Some("draft") => format!("Marked {change} as a draft"),
        Some("auto-merge-enabled") => format!("Turned on auto-merge for {change}"),
        Some("auto-merge-disabled") => format!("Turned off auto-merge for {change}"),
        Some("pushed") => format!("Pushed to {change}"),
        Some("checked-out") => format!("Checked out {change}"),
        Some("started") => format!("Working on {change}"),
        _ => format!("Updated {change}"),
    }
}

fn run_ended(outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Exited {
            status: Some(0), ..
        } => "Agent exited".to_owned(),
        RunOutcome::Exited {
            status: Some(s), ..
        } => format!("Agent exited with status {s}"),
        RunOutcome::Exited {
            signal: Some(9), ..
        } => "Agent was killed".to_owned(),
        RunOutcome::Exited {
            signal: Some(s), ..
        } => format!("Agent ended by signal {s}"),
        RunOutcome::Exited { .. } => "Agent exited".to_owned(),
        RunOutcome::Stopped {} => "Agent stopped".to_owned(),
        RunOutcome::Restarted {} => "Agent stopped to restart".to_owned(),
        RunOutcome::IdleStopped {} => "Agent stopped while idle".to_owned(),
        RunOutcome::Interrupted {
            reason: InterruptReason::HostRestart,
        } => "Run lost when the machine restarted".to_owned(),
        RunOutcome::Interrupted {
            reason: InterruptReason::ShimCrash,
        } => "Run lost: its rampant-shim crashed".to_owned(),
        RunOutcome::SpawnFailed { message } => format!("The agent didn't start: {message}"),
        RunOutcome::Rewound {
            prompt,
            files,
            context,
            ..
        } => rewound(prompt, files, *context),
    }
}

fn rewound(prompt: &str, files: &RewoundFiles, context: bool) -> String {
    let files = match files {
        RewoundFiles::Kept {} => String::new(),
        RewoundFiles::Restored { paths: 1 } => " · 1 file restored".to_owned(),
        RewoundFiles::Restored { paths } => format!(" · {paths} files restored"),
        RewoundFiles::Failed { message } => format!(" · files not restored: {message}"),
    };
    let context = match context {
        true => " · the agent gets the earlier conversation with the next prompt",
        false => "",
    };
    format!("Rewound to before “{prompt}”{files}{context}")
}
