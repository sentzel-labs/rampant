//! The log a worktree shown without tabs lists, as the desktop app's empty
//! worktree does: where its branch stands against its base and the commits
//! only it has ([`rampant_view::shell::worktree_log`]). rampantd reads it
//! (`WorktreeLog`) when the worktree starts showing that way and again when
//! its row in the index changes; the last answer stays up meanwhile.

use rampant_protocol::{
    DiffStat, FetchBody, FetchError, FetchId, FetchReq, PrState, WorktreeLog, WorktreeRef,
};
use rampant_view::shell::worktree_log::{LISTED, Summary, Verdict, summary};
use rampant_view::sidebar::model::WorktreeGroup;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::views::Out;

/// What of a worktree's index row changes with its branch: a new key
/// reads the log again.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    worktree: WorktreeRef,
    label: String,
    base: Option<String>,
    commits: u64,
    diff: Option<DiffStat>,
    uncommitted: Option<DiffStat>,
    pr: Option<(u64, PrState, Option<String>)>,
}

impl Key {
    fn of(worktree: &WorktreeRef, group: &WorktreeGroup) -> Self {
        Self {
            worktree: worktree.clone(),
            label: group.label.clone(),
            base: group.base.clone(),
            commits: group.commits,
            diff: group.diff,
            uncommitted: group.uncommitted,
            pr: (group.pr.as_ref()).map(|p| (p.number, p.state, p.head_sha.clone())),
        }
    }
}

/// The log of the worktree shown without tabs.
#[derive(Debug, Default)]
pub struct Log {
    key: Option<Key>,
    asking: Option<FetchReq>,
    asked: Option<FetchId>,
    /// The last answer, kept while a newer one is read; none before the
    /// first.
    log: Option<Result<WorktreeLog, ()>>,
}

/// What the card says of the branch's log.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    Reading,
    Failed,
    Read(Summary),
}

impl Log {
    /// What the card shows of `worktree`'s log: nothing unless it is the
    /// one asked for.
    pub fn of(
        &self,
        model: &rampant_view::sidebar::SidebarModel,
        worktree: &WorktreeRef,
    ) -> Option<Said> {
        let key = self.key.as_ref().filter(|k| k.worktree == *worktree)?;
        let pr = model.worktree_pr(&key.worktree);
        Some(match &self.log {
            None => Said::Reading,
            Some(Err(())) => Said::Failed,
            Some(Ok(log)) => Said::Read(summary(log, pr, rampant_view::sidebar::now_ms())),
        })
    }
}

/// Asks for the log of the worktree the main area shows without tabs, when
/// it starts showing and when its row in the index changes.
pub fn want(app: &mut App, out: &mut Out) {
    let shown = match (app.shown_window(), app.selected_worktree()) {
        (None, Some(worktree)) if !app.shell.loose => (app.sidebar.model.worktree(&worktree))
            .filter(|(_, group)| !group.folder)
            .map(|(_, group)| Key::of(&worktree, group)),
        _ => None,
    };
    let log = &mut app.shell.log;
    let Some(key) = shown else {
        *log = Log::default();
        return;
    };
    if log.key.as_ref() == Some(&key) {
        return;
    }
    // The same worktree keeps its answer up while the new one is read.
    let kept = (log.key.as_ref())
        .filter(|k| k.worktree == key.worktree)
        .and(log.log.take());
    let req = FetchReq::WorktreeLog {
        worktree: key.worktree.clone(),
        limit: LISTED,
    };
    *log = Log {
        key: Some(key),
        asking: Some(req.clone()),
        asked: None,
        log: kept,
    };
    out.fetch(req);
}

/// The runtime sent `req` as `id`.
pub fn fetch_sent(app: &mut App, id: FetchId, req: &FetchReq) {
    let log = &mut app.shell.log;
    if log.asking.as_ref() == Some(req) {
        log.asking = None;
        log.asked = Some(id);
    }
}

/// Takes rampantd's answer; whether it was to this.
pub fn fetched(app: &mut App, id: FetchId, body: &Result<FetchBody, FetchError>) -> bool {
    let log = &mut app.shell.log;
    if log.asked != Some(id) {
        return false;
    }
    log.asked = None;
    log.log = Some(match body {
        Ok(FetchBody::WorktreeLog { log }) => Ok(log.clone()),
        // Another view's request took its place: asked again next time.
        Err(FetchError::Superseded {}) => {
            log.key = None;
            return true;
        }
        _ => Err(()),
    });
    true
}

/// The card's lines of the branch's log, as the desktop app's "On this
/// branch": its verdict, then its own commits, or what it sits on.
pub fn lines(theme: &crate::theme::Theme, said: Said, lines: &mut Vec<Line<'static>>) {
    let summary = match said {
        Said::Read(summary) => summary,
        Said::Reading => {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "  Reading the branch's log…",
                theme.faint(),
            )));
            return;
        }
        Said::Failed => {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "  The branch's log couldn't be read",
                theme.faint(),
            )));
            return;
        }
    };
    let Some(verdict) = &summary.verdict else {
        return;
    };
    let note = |text: String| Line::from(Span::styled(format!("  {text}"), theme.muted()));
    lines.push(Line::default());
    let mut head = vec![
        Span::styled("  On this branch  ", theme.muted()),
        Span::styled(verdict.text(), theme.strong()),
    ];
    if summary.done {
        head.push(Span::styled(
            "  · removing it loses nothing",
            theme.fg(theme.scheme.done),
        ));
    }
    lines.push(Line::from(head));
    let commit = |role: Option<&str>, line: &rampant_view::shell::worktree_log::Line| {
        let mut spans = vec![Span::raw("  ")];
        if let Some(role) = role {
            spans.push(Span::styled(format!("{role}  "), theme.faint()));
        }
        spans.extend([
            Span::styled(format!("{}  ", line.sha), theme.faint()),
            Span::styled(line.subject.clone(), theme.text()),
            Span::styled(format!("  {}", line.age), theme.faint()),
        ]);
        Line::from(spans)
    };
    if summary.commits.is_empty() {
        lines.push(note(match verdict {
            Verdict::Merged { into } => format!("All of its commits are in {into}"),
            _ => "No commits of its own".to_owned(),
        }));
        lines.push(match &summary.sits_on {
            Some(line) => commit(Some("Sits on"), line),
            None => note("It sits on no commit".to_owned()),
        });
        return;
    }
    for line in &summary.commits {
        lines.push(commit(None, line));
    }
    if summary.more > 0 {
        lines.push(Line::from(Span::styled(
            format!("  +{} more", summary.more),
            theme.faint(),
        )));
    }
}
