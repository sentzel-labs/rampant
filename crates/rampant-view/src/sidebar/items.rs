//! The rows of the sidebar's scrolling list, made from the [`FocusModel`],
//! and which of them shows a line or heading.

use rampant_protocol::{ProjectId, SessionId, WorktreeRef};

use super::focus::{FocusModel, Line};
use crate::workspace::Selection;

/// What a reveal of a row brings into view: the app scrolls to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevealTarget {
    Selection(Selection),
    Project(ProjectId),
    /// A worktree's card, by its header.
    Worktree(WorktreeRef),
}

/// The list row of `items` that holds the line or heading showing `target`.
pub fn item_showing(focus: &FocusModel, items: &[Item], target: &RevealTarget) -> Option<usize> {
    match target {
        RevealTarget::Project(id) => items.iter().position(|item| match *item {
            Item::Heading(p) => focus.projects[p].group.id == *id,
            _ => false,
        }),
        RevealTarget::Worktree(worktree) => items.iter().position(|item| match *item {
            Item::Body {
                project,
                part: Part::Card(k),
                ..
            } => focus.projects[project].cards[k].worktree == *worktree,
            _ => false,
        }),
        RevealTarget::Selection(selected) => {
            let selected = *selected;
            let any = |lines: &[Line]| lines.iter().any(|l| l.shows(selected));
            items.iter().position(|item| match *item {
                Item::Body { project, part, .. } => {
                    let project = &focus.projects[project];
                    match part {
                        Part::Card(k) => project.cards[k].shown_lines().any(|l| l.shows(selected)),
                        Part::Elsewhere => any(&project.elsewhere),
                        Part::Former(k) => any(&project.former[k].lines),
                        Part::Quiet => false,
                    }
                }
                Item::Other => any(&focus.other),
                Item::Snoozed { n, .. } => selected == Selection::Agent(focus.snoozed[n].id),
                Item::Heading(_) | Item::OtherHeading | Item::SnoozedHeading | Item::Empty => false,
            })
        }
    }
}

/// A row of the sidebar's scrolling list, which draws only the rows in
/// view: a heading, or a part of what is under one, by its place in the
/// [`FocusModel`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Heading(usize),
    /// A part of project `project`'s body, along its rail.
    Body {
        project: usize,
        part: Part,
        edge: Edge,
    },
    OtherHeading,
    /// The lines outside every project.
    Other,
    SnoozedHeading,
    /// The `n`th snoozed session, while it shows: see
    /// [`FocusModel::shown_snoozed`].
    Snoozed {
        n: usize,
        edge: Edge,
    },
    /// What the list says while no project has live work: that nothing
    /// is open, and a way to open a project.
    Empty,
}

/// What of a project's body an [`Item::Body`] holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Card(usize),
    Quiet,
    /// An unlisted checkout with lines or outside processes.
    Former(usize),
    Elsewhere,
}

/// Where a part sits in its body, which spaces the first and last apart
/// from what is around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub first: bool,
    pub last: bool,
}

/// What a list row stands for, which stays while what is around it
/// changes: the list keeps the rows it has measured by it.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemKey {
    Heading(ProjectId),
    Card(WorktreeRef),
    Quiet(ProjectId),
    Former(WorktreeRef),
    Elsewhere(ProjectId),
    OtherHeading,
    Other,
    SnoozedHeading,
    Snoozed(SessionId),
    Empty,
}

/// The list's rows, in order, and what each stands for.
pub fn items(focus: &FocusModel) -> Vec<(ItemKey, Item)> {
    let mut items = Vec::new();
    let edges = |n: usize| {
        (0..n).map(move |k| Edge {
            first: k == 0,
            last: k + 1 == n,
        })
    };
    for (p, project) in focus.projects.iter().enumerate() {
        let id = &project.group.id;
        items.push((ItemKey::Heading(id.clone()), Item::Heading(p)));
        if project.folded {
            continue;
        }
        let mut parts: Vec<_> = project
            .cards
            .iter()
            .enumerate()
            .map(|(k, c)| (ItemKey::Card(c.worktree.clone()), Part::Card(k)))
            .collect();
        let quiet = project.cards.partition_point(|c| !c.quiet());
        let elsewhere = (!project.elsewhere.is_empty())
            .then(|| (ItemKey::Elsewhere(id.clone()), Part::Elsewhere));
        // Over the quiet worktrees it shows, after all else.
        let fold = (project.quiet > 0).then(|| (ItemKey::Quiet(id.clone()), Part::Quiet));
        parts.splice(
            quiet..quiet,
            (project.former.iter().enumerate())
                .map(|(k, c)| (ItemKey::Former(c.worktree.clone()), Part::Former(k)))
                .chain(elsewhere)
                .chain(fold),
        );
        let n = parts.len();
        for ((key, part), edge) in parts.into_iter().zip(edges(n)) {
            items.push((
                key,
                Item::Body {
                    project: p,
                    part,
                    edge,
                },
            ));
        }
    }
    if !focus.other.is_empty() {
        items.push((ItemKey::OtherHeading, Item::OtherHeading));
        items.push((ItemKey::Other, Item::Other));
    }
    // Snoozed sessions alone leave it empty: they are set aside.
    if items.is_empty() {
        items.push((ItemKey::Empty, Item::Empty));
    }
    if !focus.snoozed.is_empty() {
        items.push((ItemKey::SnoozedHeading, Item::SnoozedHeading));
        let shown: Vec<_> = focus.shown_snoozed().collect();
        for ((k, row), edge) in shown.iter().zip(edges(shown.len())) {
            items.push((ItemKey::Snoozed(row.id), Item::Snoozed { n: *k, edge }));
        }
    }
    items
}

/// Whether rows of project `p` show under its heading.
pub fn items_after_heading(focus: &FocusModel, p: usize) -> Option<bool> {
    let project = focus.projects.get(p)?;
    Some(
        !project.folded
            && (!project.cards.is_empty()
                || project.quiet > 0
                || !project.former.is_empty()
                || !project.elsewhere.is_empty()),
    )
}
