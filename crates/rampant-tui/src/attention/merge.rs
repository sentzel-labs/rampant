//! A worktree's merge ([`rampant_view::sidebar::merge`]): the branch and its target, what
//! the merge waits for, the hook running and its latest line, why a try
//! failed and what its agent does about it, or that it landed (`p` on the
//! worktree's line while it merges). The agent that asked for it opens
//! from here.

use rampant_protocol::WorktreeRef;
use rampant_view::sidebar::merge::{self, CardLine, StepGlyph};
use ratatui::text::Span;

use super::sheet::{Act, Entry, Sheet, Source};
use super::wrap;
use crate::sidebar::Item;
use crate::views::{Ctx, View};

pub struct MergeCard {
    pub worktree: WorktreeRef,
}

pub fn open(worktree: WorktreeRef) -> Box<dyn View> {
    Box::new(Sheet::new(MergeCard { worktree }))
}

fn glyph(glyph: StepGlyph, ctx: &Ctx, now_ms: i64) -> Span<'static> {
    let styles = ctx.styles;
    let s = styles.colors;
    let (text, color) = match glyph {
        StepGlyph::Clock => ("◷".to_owned(), s.muted),
        StepGlyph::Spinner => (
            crate::sidebar::render_glyph(rampant_view::sidebar::StatusGlyph::Running, now_ms)
                .to_owned(),
            s.run,
        ),
        StepGlyph::Done => ("✓".to_owned(), s.done),
        StepGlyph::Passed => ("✓".to_owned(), s.faint),
        StepGlyph::Failed => ("✗".to_owned(), s.fail),
        StepGlyph::Warn => ("!".to_owned(), s.wait),
        StepGlyph::Ask => ("?".to_owned(), s.ask),
        StepGlyph::Stopped => ("○".to_owned(), s.fail),
    };
    Span::styled(format!("{text} "), styles.fg(color))
}

impl Source for MergeCard {
    fn title(&self, ctx: &Ctx) -> String {
        let label = (ctx.sidebar.worktree(&self.worktree))
            .map_or_else(|| self.worktree.path.clone(), |(_, w)| w.label.clone());
        format!("Merge · {label}")
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let styles = ctx.styles;
        let now_ms = rampant_view::sidebar::now_ms();
        let Some(m) = merge::of_worktree(ctx.sidebar, &self.worktree) else {
            return vec![Entry::text("No merge to tell of.", styles.muted())];
        };
        let mut out = vec![Entry::spans(vec![
            Span::styled(m.row.branch.clone(), styles.strong()),
            Span::styled(" into ", styles.faint()),
            Span::styled(m.row.into.clone(), styles.strong()),
        ])];
        for line in m.card(now_ms) {
            match line {
                CardLine::Step {
                    glyph: g,
                    text,
                    time,
                } => {
                    let mut lines = wrap(&text, super::WIDTH).into_iter();
                    let mut spans = vec![glyph(g, ctx, now_ms)];
                    spans.push(Span::styled(
                        lines.next().unwrap_or_default(),
                        styles.text(),
                    ));
                    if let Some(time) = time {
                        spans.push(Span::styled(format!("  {time}"), styles.faint()));
                    }
                    out.push(Entry::spans(spans));
                    out.extend(lines.map(|l| Entry::text(format!("  {l}"), styles.text())));
                }
                CardLine::Output(lines) => {
                    for line in lines {
                        for l in wrap(&line, super::WIDTH - 4) {
                            out.push(Entry::text(format!("    {l}"), styles.muted()));
                        }
                    }
                }
                CardLine::Note(text) => out.push(Entry::text(format!("  {text}"), styles.faint())),
            }
        }
        if let Some(from) = m.row.from.filter(|id| ctx.sidebar.agent(*id).is_some()) {
            out.push(Entry::blank());
            out.push(
                Entry::text("Open the agent that asked for it", styles.accent())
                    .act(Act::Open(Item::Session(from))),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use rampant_protocol::{
        Action, MergeHook, MergeState, ProjectId, Row, SessionStatus, WorktreeMergeRow, WorktreeRef,
    };

    use crate::app::Focus;
    use crate::event::Event;
    use crate::sidebar::Item;
    use crate::testing::{project, session, sid, worktree};
    use crate::worktree::Do;
    use crate::worktree::tests::{Harness, at};

    fn merge(n: u16, path: &str, branch: &str, state: MergeState) -> Row {
        Row::WorktreeMerge(WorktreeMergeRow {
            id: format!("01JEB6Q8Z3M4N5P6Q7R8S9T{n:03}").parse().unwrap(),
            worktree: WorktreeRef {
                project: ProjectId("p1".into()),
                path: path.into(),
            },
            branch: branch.into(),
            into: "main".into(),
            from: Some(sid(1)),
            asked_ms: i64::from(n),
            attempt: 1,
            state,
            last: None,
        })
    }

    /// `feature` in `/a` at its checks, and `other`, from a worktree
    /// since removed, landed on main.
    fn merging() -> Harness {
        let now = rampant_view::sidebar::now_ms();
        let mut h = Harness::of(vec![
            project("p1", "alpha"),
            worktree("p1", "/alpha", Some("main"), true),
            worktree("p1", "/a", Some("feature"), false),
            session(
                1,
                Some(("p1", "/a")),
                "fix the bug",
                SessionStatus::Working {},
            ),
            session(2, Some(("p1", "/alpha")), "on main", SessionStatus::Idle {}),
            merge(
                1,
                "/a",
                "feature",
                MergeState::Running {
                    started_ms: now - 40_000,
                    rebased: true,
                    checks_ms: Some(now - 36_000),
                    hook: Some(MergeHook {
                        command: "cargo test".into(),
                        index: 1,
                        count: 2,
                        started_ms: now - 36_000,
                        line: Some("running 12 tests".into()),
                    }),
                    usual_ms: None,
                },
            ),
            merge(
                2,
                "/gone",
                "other",
                MergeState::Landed {
                    head: None,
                    commits: Some(2),
                    removed: true,
                    until_ms: None,
                },
            ),
        ]);
        h.app.focus = Focus::Sidebar;
        h
    }

    #[test]
    fn a_worktree_line_says_its_merge_stage_and_its_target_counts_what_landed() {
        let h = merging();
        let screen = h.screen();
        let line = |text: &str| {
            (screen.lines())
                .find(|l| l.contains(text))
                .unwrap_or_else(|| panic!("{text}:\n{screen}"))
                .to_owned()
        };
        assert!(line("feature").contains("checks 0:3"), "{screen}");
        assert!(line("⎇ main").contains("✓1 landed"), "{screen}");
    }

    #[test]
    fn p_on_a_merging_worktree_opens_its_card() {
        let mut h = merging();
        assert!(h.app.sidebar.select(Item::Worktree(at("/a"))));
        h.app.focus = Focus::Sidebar;
        h.press('p');
        let screen = h.screen();
        for want in [
            "feature into main",
            "Rebased onto main",
            "cargo test · hook 1 of 2",
            "running 12 tests",
            "Open the agent that asked for it",
        ] {
            assert!(screen.contains(want), "{want}:\n{screen}");
        }
    }

    #[test]
    fn a_merge_that_waits_its_turn_says_so() {
        let mut h = merging();
        h.run(Do::Merge {
            allow_flagged: false,
            worktree: at("/a"),
            rebase_busy: false,
        });
        let (id, _) = h.sent(|a| matches!(a, Action::MergeWorktree { .. }));
        let now = std::time::Instant::now();
        let waiting = rampant_client::Event::MergeWaiting {
            action_id: id,
            into: "main".into(),
            ahead: 2,
        };
        h.app.update(Event::Sync(waiting), now);
        let effects = h.app.flush(now);
        h.take(effects);
        assert_eq!(
            h.message().as_deref(),
            Some("Merging feature into main after 2 other merges…")
        );
    }
}
