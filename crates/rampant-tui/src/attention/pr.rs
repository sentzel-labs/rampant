//! A worktree's pull request, as the desktop app's badge card has it: what
//! decides whether it can merge, its checks with the failing and running
//! ones by name, its review and its conflicts (`c` on the worktree, or from
//! the status details). A check's link, and the pull request's, can be
//! copied.

use rampant_protocol::{Checks, PrState, PullRequest, Review, WorktreeRef};

use super::sheet::{Act, Entry, Sheet, Source};
use crate::status::bar::{checks_glyph, pr_spans};
use crate::views::{Ctx, View};

pub struct PrCard {
    pub worktree: WorktreeRef,
}

pub fn open(worktree: WorktreeRef) -> Box<dyn View> {
    Box::new(Sheet::new(PrCard { worktree }))
}

fn copy(url: &str, what: &str) -> Act {
    Act::Copy {
        text: url.to_owned(),
        what: what.to_owned(),
    }
}

/// The lines of `pr`'s card.
pub fn lines(pr: &PullRequest, ctx: &Ctx) -> Vec<Entry> {
    let theme = ctx.theme;
    let s = theme.scheme;
    let mut out = Vec::new();
    let mut head = pr_spans(pr, theme);
    if let Some(title) = &pr.title {
        head.push(ratatui::text::Span::styled(
            format!("  {title}"),
            theme.strong(),
        ));
    }
    out.push(Entry::spans(head));
    let state = match pr.state {
        PrState::Open => "Open",
        PrState::Draft => "Draft",
        PrState::Merged => "Merged",
        PrState::Closed => "Closed",
    };
    let mut place = state.to_owned();
    if let Some(base) = &pr.base {
        place.push_str(&format!(
            " · into {}/{}:{}",
            base.owner, base.name, base.branch
        ));
    }
    if let Some(branch) = &pr.head_branch {
        place.push_str(&format!(" from {branch}"));
    }
    out.push(Entry::text(place, theme.muted()));
    if pr.state == PrState::Open || pr.state == PrState::Draft {
        let (text, color) = match pr.mergeable {
            Some(true) => ("Merges without conflicts", s.run),
            Some(false) => ("Has conflicts with its base", s.fail),
            None => ("GitHub is still working out whether it merges", s.faint),
        };
        out.push(Entry::text(text, theme.fg(color)));
    }
    out.push(Entry::blank());
    out.push(Entry::heading("Checks", ctx));
    match (pr.check_counts, pr.checks) {
        (Some(c), _) => {
            let mut said = Vec::new();
            for (n, what) in [
                (c.failing, "failing"),
                (c.pending, "running"),
                (c.passing, "passing"),
            ] {
                if n > 0 {
                    said.push(format!("{n} {what}"));
                }
            }
            if said.is_empty() {
                said.push("None listed".into());
            }
            out.push(Entry::text(said.join(", "), theme.text()));
        }
        (None, Some(checks)) => {
            let (glyph, style) = checks_glyph(checks, theme);
            let said = match checks {
                Checks::Passing => "All passing",
                Checks::Failing => "Some failing",
                Checks::Pending => "Running",
            };
            out.push(Entry::text(format!("{glyph} {said}"), style));
        }
        (None, None) => out.push(Entry::text("No checks", theme.faint())),
    }
    for check in &pr.check_runs {
        let (glyph, style) = checks_glyph(check.state, theme);
        let entry = Entry::spans(vec![
            ratatui::text::Span::styled(format!("{glyph} "), style),
            ratatui::text::Span::styled(check.name.clone(), theme.text()),
        ]);
        out.push(match &check.url {
            Some(url) => entry.act(copy(url, &format!("the link to {}", check.name))),
            None => entry,
        });
    }
    if !pr.reviewers.is_empty() || pr.review.is_some() {
        out.push(Entry::blank());
        out.push(Entry::heading("Review", ctx));
        match pr.review {
            Some(Review::Approved) => out.push(Entry::text("Approved", theme.fg(s.run))),
            Some(Review::ChangesRequested) => {
                out.push(Entry::text("Changes requested", theme.fg(s.wait)))
            }
            Some(Review::Required) => out.push(Entry::text("Review required", theme.muted())),
            None => {}
        }
        for reviewer in &pr.reviewers {
            let said = match reviewer.review {
                Review::Approved => "approved",
                Review::ChangesRequested => "asked for changes",
                Review::Required => "asked to review",
            };
            out.push(Entry::text(
                format!("{} {said}", reviewer.name),
                theme.text(),
            ));
        }
    }
    out.push(Entry::blank());
    out.push(
        Entry::text("Copy the pull request's link", theme.accent())
            .act(copy(&pr.url, "the pull request's link")),
    );
    out
}

impl Source for PrCard {
    fn title(&self, ctx: &Ctx) -> String {
        match ctx.sidebar.worktree_pr(&self.worktree) {
            Some(pr) => format!("Pull request #{}", pr.number),
            None => "Pull request".to_owned(),
        }
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        match ctx.sidebar.worktree_pr(&self.worktree) {
            Some(pr) => lines(pr, ctx),
            None => vec![Entry::text(
                "This worktree has no pull request.",
                ctx.theme.muted(),
            )],
        }
    }
}
