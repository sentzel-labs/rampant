//! What a worktree without tabs says of its branch, so the user can tell
//! whether it is done with: where it stands against its base, what is
//! uncommitted, its pull request, and the commits only it has. rampantd reads
//! it (`WorktreeLog`) when the worktree shows, and again when its row in
//! the index changes; the last answer stays up meanwhile.

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, div, prelude::*};
use rampant_protocol::{DiffStat, FetchBody, FetchReq, PrState, WorktreeLog, WorktreeRef};
pub(crate) use rampant_view::shell::worktree_log::ago;
pub(super) use rampant_view::shell::worktree_log::{LISTED, age};
use rampant_view::shell::worktree_log::{Line, Part, Summary, Tone, Verdict, summary};

use super::Shell;
use crate::sidebar::model::WorktreeGroup;
use crate::style;
use crate::style::Typed as _;

/// The log of the worktree the main area shows without tabs.
pub(super) struct Shown {
    key: Key,
    /// The last answer, kept while a newer one is read; none before the
    /// first.
    log: Option<Result<WorktreeLog, ()>>,
}

impl Shown {
    /// What the pane draws of it.
    pub fn stamp(&self) -> (WorktreeRef, bool) {
        (self.key.worktree.clone(), self.log.is_some())
    }
}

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

impl Shell {
    /// Asks rampantd for the log of the worktree that shows without tabs,
    /// when it starts showing and when its row in the index changes.
    pub(super) fn want_worktree_log(&mut self, cx: &mut Context<Self>) {
        let shown = match (&self.worktree, &self.tab, self.loose) {
            (Some(worktree), None, None) if !self.page_open() => self
                .model
                .worktree(worktree)
                .filter(|(_, group)| !group.folder)
                .map(|(_, group)| Key::of(worktree, group)),
            _ => None,
        };
        let Some(key) = shown else {
            self.worktree_log = None;
            return;
        };
        if self.worktree_log.as_ref().is_some_and(|s| s.key == key) {
            return;
        }
        // The same worktree keeps its answer up while the new one is read.
        let kept = (self.worktree_log.take())
            .filter(|s| s.key.worktree == key.worktree)
            .and_then(|s| s.log);
        let asked = key.clone();
        let this = cx.weak_entity();
        self.hub.update(cx, |hub, _| {
            hub.fetch_then(
                FetchReq::WorktreeLog {
                    worktree: key.worktree.clone(),
                    limit: LISTED,
                },
                this,
                move |this: &mut Self, _, body, cx| {
                    let Some(shown) = (this.worktree_log.as_mut()).filter(|s| s.key == asked)
                    else {
                        return;
                    };
                    shown.log = Some(match body {
                        Ok(FetchBody::WorktreeLog { log }) => Ok(log),
                        _ => Err(()),
                    });
                    cx.notify();
                },
            )
        });
        self.worktree_log = Some(Shown { key, log: kept });
    }

    /// Asks to remove `worktree` as the sidebar's "Remove worktree…" does:
    /// the sheet shows what would be lost before anything goes.
    pub(super) fn ask_remove_worktree(&mut self, worktree: WorktreeRef, cx: &mut Context<Self>) {
        self.pending_sheet = Some(super::PendingSheet::Remove {
            worktree,
            merge: false,
        });
        cx.notify();
    }

    /// Whether the log of the worktree shown is read, so its commits show.
    pub(super) fn worktree_log_read(&self) -> bool {
        self.worktree_log.as_ref().is_some_and(|s| s.log.is_some())
    }

    /// The summary of the log shown for `worktree`, once read.
    fn worktree_summary(&self, worktree: &WorktreeRef) -> Option<Result<Summary, ()>> {
        let shown = (self.worktree_log.as_ref()).filter(|s| s.key.worktree == *worktree)?;
        let pr = self.model.worktree_pr(worktree);
        Some(match shown.log.as_ref()? {
            Ok(log) => Ok(summary(log, pr, crate::sidebar::now_ms())),
            Err(()) => Err(()),
        })
    }

    /// Whether removing `worktree` is what its view offers first: its
    /// branch is merged and nothing is uncommitted.
    pub(super) fn worktree_done(&self, worktree: &WorktreeRef) -> bool {
        matches!(self.worktree_summary(worktree), Some(Ok(s)) if s.done)
    }

    /// The branch's verdict as a badge beside its name, in the colour of
    /// where it stands; nothing until read, nor without a base.
    pub(super) fn worktree_verdict(&self, worktree: &WorktreeRef) -> Option<Div> {
        let summary = self.worktree_summary(worktree)?.ok()?;
        let verdict = summary.verdict?;
        let (ink, fill) = match verdict {
            Verdict::Merged { .. } => (style::merged(), style::alpha(style::merged(), 0.14)),
            Verdict::Ahead { .. } => (style::accent(), style::alpha(style::accent(), 0.14)),
            Verdict::Level { .. } => (style::muted(), style::wash()),
        };
        Some(
            div()
                .flex_none()
                .px(style::r(8.))
                .py(style::r(2.))
                .rounded(style::radius::R9)
                .bg(fill)
                .ty(style::ty::CAPTION)
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .whitespace_nowrap()
                .child(SharedString::from(verdict.text())),
        )
    }

    /// The facts under the worktree's name, each a label over its value:
    /// a quiet placeholder until rampantd answers.
    pub(super) fn worktree_status(&self, worktree: &WorktreeRef) -> Option<Div> {
        // As tall as the facts, so they take the placeholder's place
        // without moving what is under them.
        let row = div()
            .id("worktree-status")
            .debug_selector(|| "worktree-status".to_owned())
            .min_h(style::r(34.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(style::r(28.))
            .gap_y(style::r(10.));
        let line = |row| Some(div().child(row));
        let quiet = |text: &'static str| {
            div()
                .ty(style::ty::CAPTION)
                .text_color(style::faint())
                .child(text)
        };
        let summary = match self.worktree_summary(worktree) {
            None if self.worktree_log.is_some() => {
                return line(row.child(quiet("Reading the branch…")));
            }
            None => return None,
            Some(Err(())) => return line(row.child(quiet("Couldn't read the branch"))),
            Some(Ok(s)) => s,
        };
        line(row.children(summary.parts.into_iter().map(stat)))
    }

    /// The branch's own commits, newest first, or the commit it sits on
    /// when it has none; nothing until read, nor without a base. A click
    /// on one shows it in the changes panel.
    pub(super) fn worktree_commits(
        &self,
        worktree: &WorktreeRef,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let summary = self.worktree_summary(worktree)?.ok()?;
        let verdict = summary.verdict.as_ref()?;
        let section = section("ON THIS BRANCH")
            .id("worktree-log")
            .debug_selector(|| "worktree-log".to_owned());
        let note = |text: String| {
            div()
                .h(ROW)
                .px(style::r(10.))
                .flex()
                .items_center()
                .ty(style::ty::CAPTION)
                .text_color(style::muted())
                .child(SharedString::from(text))
        };
        let mut list = card();
        if summary.commits.is_empty() {
            list = list.child(note(match verdict {
                Verdict::Merged { into } => format!("All of its commits are in {into}"),
                _ => "No commits of its own".to_owned(),
            }));
            list = match summary.sits_on {
                Some(line) => list.child(commit_row(0, line, Some("Sits on"), cx)),
                None => list.child(note("It sits on no commit".to_owned())),
            };
            return Some(section.child(list));
        }
        for (n, line) in summary.commits.into_iter().enumerate() {
            list = list.child(commit_row(n, line, None, cx));
        }
        if summary.more > 0 {
            list = list.child(note(format!("+{} more", summary.more)).text_color(style::faint()));
        }
        Some(section.child(list))
    }

    /// The view's Remove button: filled when removing loses nothing.
    pub(super) fn remove_button(
        &self,
        worktree: &WorktreeRef,
        can_act: bool,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if self
            .model
            .worktree(worktree)
            .is_none_or(|(_, w)| w.main || w.folder)
        {
            return None;
        }
        // Filled with the accent when it is what to do next; otherwise the
        // quietest of the view's buttons.
        let button = div()
            .id("empty-remove-worktree")
            .debug_selector(|| "empty-remove-worktree".to_owned())
            .flex_none()
            .px(style::r(10.))
            .py(style::r(3.))
            .rounded(style::radius::R6)
            .border_1()
            .ty(style::ty::LABEL)
            .cursor_pointer()
            .child("Remove worktree…");
        let button = match self.worktree_done(worktree) {
            true => button
                .bg(style::accent())
                .border_color(style::accent())
                .text_color(style::on_accent())
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.opacity(0.88)),
            false => button
                .border_color(style::border())
                .text_color(style::muted())
                .hover(|s| s.bg(style::hover()).text_color(style::text())),
        };
        let worktree = worktree.clone();
        Some(button.when(can_act, |b| {
            b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.ask_remove_worktree(worktree.clone(), cx)
            }))
        }))
    }
}

/// The height of a line in one of the view's cards.
pub(super) const ROW: gpui::Rems = style::height::H28;

/// A fact of the status: its label over its value.
fn stat(part: Part) -> Div {
    let ink = match part.tone {
        Tone::Quiet => style::muted(),
        Tone::Plain => style::text2(),
        Tone::Warn => style::wait(),
    };
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(style::r(2.))
        .child(
            div()
                .ty(style::ty::MICRO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(style::faint())
                .child(part.label.to_uppercase()),
        )
        .child(
            div()
                .ty(style::ty::LABEL)
                .text_color(ink)
                .whitespace_nowrap()
                .child(SharedString::from(part.value)),
        )
}

/// A section of the view: its heading, over the card added to it.
pub(super) fn section(heading: impl Into<SharedString>) -> Div {
    div().pt(style::r(28.)).flex().flex_col().child(
        div()
            .pb(style::r(7.))
            .ty(style::ty::MICRO)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(style::faint())
            .child(heading.into()),
    )
}

/// The raised surface a section's lines sit on.
pub(super) fn card() -> Div {
    div()
        .p(style::r(4.))
        .flex()
        .flex_col()
        .rounded(style::radius::R8)
        .border_1()
        .border_color(style::border())
        .bg(style::panel())
}

/// The `n`th commit as a line of a card: what it is of the branch when
/// `role` says, its hash, subject and age.
fn commit_row(
    n: usize,
    line: Line,
    role: Option<&'static str>,
    cx: &Context<Shell>,
) -> gpui::Stateful<Div> {
    let oid = line.oid;
    let faint = |text: SharedString| {
        div()
            .flex_none()
            .whitespace_nowrap()
            .text_color(style::faint())
            .child(text)
    };
    let id = format!("worktree-commit-{n}");
    div()
        .id(SharedString::from(id.clone()))
        .children(crate::dev_control::maybe_target(|| id.clone()))
        .debug_selector(move || id)
        .relative()
        .h(ROW)
        .px(style::r(10.))
        .flex()
        .items_center()
        .gap(style::r(12.))
        .rounded(style::radius::R6)
        .cursor_pointer()
        .hover(|s| s.bg(style::hover()))
        .children(role.map(|role| faint(role.into()).beside(style::ty::CAPTION, style::ty::UI)))
        .child(faint(line.sha.into()).beside(style::ty::CAPTION.mono(), style::ty::UI))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .ty(style::ty::UI)
                .text_color(style::text2())
                .child(SharedString::from(line.subject)),
        )
        .child(
            div()
                .flex_none()
                .w(style::r(32.))
                .flex()
                .justify_end()
                .child(faint(line.age.into()).beside(style::ty::CAPTION, style::ty::UI)),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.show_commit(oid.clone(), window, cx)
        }))
}
