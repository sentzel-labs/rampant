//! The sidebar's rows as the TUI draws them: rampant-view's
//! [`FocusModel`] (the Focus sidebar) laid out one terminal
//! row each, with what each row says taken out of the model so drawing
//! needs no borrow of it.
//!
//! The order is the model's [`items`]: each project's heading, then its
//! cards (a header row per worktree and a row per line, a lead's workers
//! under it), the quiet worktrees' disclosure, checkouts no longer listed
//! and lines elsewhere; then the agents outside every project, and the
//! Snoozed group.

use rampant_model::TerminalId;
use rampant_protocol::{ProjectId, WorktreeRef};
use rampant_view::sidebar::clock::Slot;
use rampant_view::sidebar::focus::{Card, FocusModel, Line, LineKind};
use rampant_view::sidebar::limit::Limit;
use rampant_view::sidebar::merge::{self, LandedCount, Merge};
use rampant_view::sidebar::model::{SidebarModel, setup_tag};
use rampant_view::sidebar::{GlyphTone, Item as Part, Part as BodyPart, StatusGlyph, items};
use rampant_view::workspace::Selection;

/// What a row stands for, which stays while what is around it changes:
/// the cursor keeps to it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Project(ProjectId),
    /// A worktree's card, by its header.
    Card(WorktreeRef),
    /// An agent's, a tab's or a shell's line, or a snoozed session's row,
    /// by what it selects.
    Line(Selection),
    /// The folded workers of a lead, as one row.
    Workers(rampant_model::SessionId),
    /// The disclosure over a project's quiet worktrees.
    Quiet(ProjectId),
    /// A checkout no longer listed that still has lines.
    Former(WorktreeRef),
    Elsewhere(ProjectId),
    OtherHeading,
    SnoozedHeading,
    Empty,
    /// A row the registered servers add: a host's header, a server's
    /// projects and agents, a launch ([`crate::remote::sidebar`]).
    Remote(crate::remote::sidebar::RowId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: RowKey,
    /// How far in it is indented, in steps.
    pub depth: u16,
    pub kind: RowKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Project {
        name: String,
        folded: bool,
        /// Agents that wait on the user, and unread turns, shown while
        /// folded.
        needs_you: usize,
        unread: usize,
        muted: bool,
        /// Nothing under it to fold.
        bare: bool,
    },
    Card {
        label: String,
        main: bool,
        /// Lines added and deleted on the branch, or uncommitted.
        diff: Option<(u64, u64)>,
        /// How far a main checkout is behind its remote.
        behind: Option<u64>,
        pr: Option<u64>,
        /// How many reward-hacking signals its changes have.
        flags: usize,
        /// A setup under way, in a few words.
        tag: Option<String>,
        /// The merge its line tells of: its stage, ticking as it is drawn.
        merge: Option<Box<Merge>>,
        /// The merges that landed on its branch lately.
        landed: Option<LandedCount>,
    },
    Agent {
        title: String,
        glyph: StatusGlyph,
        tone: GlyphTone,
        shortcut: Option<usize>,
        /// What follows the title: a usage limit, when a snooze ends.
        note: Option<String>,
        unread: bool,
        /// Drawn compact, under its lead.
        worker: bool,
        /// The `Workspace` shows it in no tab.
        detached: bool,
        /// Its turn's clock: how long it has worked or waited, or how
        /// long ago it last did anything.
        clock: Option<Slot>,
        /// Something can wake it without the user: a wake-up, a
        /// heartbeat, a watch.
        armed: bool,
        /// The terminals of its tab, whose runaways and ports it shows.
        beside: Vec<TerminalId>,
    },
    Window {
        name: String,
        shortcut: Option<usize>,
        terminals: usize,
        /// Its terminals, whose runaways and ports it shows.
        ids: Vec<TerminalId>,
    },
    Shell {
        name: String,
        shortcut: Option<usize>,
    },
    Workers {
        count: usize,
    },
    Quiet {
        count: usize,
        open: bool,
    },
    Former {
        branch: String,
        removed: bool,
    },
    Heading(String),
    /// What the list says with nothing open.
    Empty,
    /// A host's header, a launch on a server, what a server did while
    /// away ([`crate::remote::sidebar`]).
    Remote(crate::remote::sidebar::Kind),
}

impl Row {
    /// What opening it shows, if it shows something: see
    /// [`super::Item`].
    pub fn selection(&self) -> Option<Selection> {
        match self.key {
            RowKey::Line(s) => Some(s),
            _ => None,
        }
    }
}

/// The rows of `focus`, `model` lending what it says of a worktree.
pub fn rows(focus: &FocusModel, model: &SidebarModel, now_ms: i64) -> Vec<Row> {
    let mut out = Vec::new();
    let mut landed = merge::landed(model);
    for (_, item) in items(focus) {
        match item {
            Part::Heading(p) => {
                let project = &focus.projects[p];
                out.push(Row {
                    key: RowKey::Project(project.group.id.clone()),
                    depth: 0,
                    kind: RowKind::Project {
                        name: project.group.name.clone(),
                        folded: project.folded,
                        needs_you: project.attention.needs_you,
                        unread: project.attention.unread,
                        muted: project.group.muted,
                        bare: project.bare(),
                    },
                });
            }
            Part::Body { project, part, .. } => {
                let project = &focus.projects[project];
                match part {
                    BodyPart::Card(k) => {
                        card(&project.cards[k], model, &mut landed, now_ms, &mut out)
                    }
                    BodyPart::Quiet => out.push(Row {
                        key: RowKey::Quiet(project.group.id.clone()),
                        depth: 1,
                        kind: RowKind::Quiet {
                            count: project.quiet,
                            open: project.quiet_open,
                        },
                    }),
                    BodyPart::Former(k) => {
                        let former = &project.former[k];
                        out.push(Row {
                            key: RowKey::Former(former.worktree.clone()),
                            depth: 1,
                            kind: RowKind::Former {
                                branch: (former.branch.clone())
                                    .unwrap_or_else(|| basename(&former.worktree.path)),
                                removed: former.removed.is_some(),
                            },
                        });
                        for line in &former.lines {
                            out.push(line_row(line, 2, false, now_ms));
                        }
                    }
                    BodyPart::Elsewhere => {
                        out.push(Row {
                            key: RowKey::Elsewhere(project.group.id.clone()),
                            depth: 1,
                            kind: RowKind::Heading("Elsewhere".into()),
                        });
                        for line in &project.elsewhere {
                            out.push(line_row(line, 2, false, now_ms));
                        }
                    }
                }
            }
            Part::OtherHeading => out.push(Row {
                key: RowKey::OtherHeading,
                depth: 0,
                kind: RowKind::Heading("Other agents".into()),
            }),
            Part::Other => {
                for line in &focus.other {
                    out.push(line_row(line, 1, false, now_ms));
                }
            }
            Part::SnoozedHeading => {
                let open = if focus.snoozed_open { "▾" } else { "▸" };
                out.push(Row {
                    key: RowKey::SnoozedHeading,
                    depth: 0,
                    kind: RowKind::Heading(format!("{open} Snoozed {}", focus.snoozed.len())),
                })
            }
            Part::Snoozed { n, .. } => {
                let agent = focus.snoozed[n];
                let wakes = match agent.disposition {
                    Some(rampant_protocol::Disposition::Snoozed { ref until, .. }) => match until {
                        rampant_protocol::SnoozeUntil::Deadline { at_ms } => {
                            Some(rampant_view::sidebar::wakes_in(*at_ms, now_ms))
                        }
                        rampant_protocol::SnoozeUntil::UntilNeeded {} => {
                            Some("until needed".to_owned())
                        }
                        rampant_protocol::SnoozeUntil::UntilWoken {} => {
                            Some("until woken".to_owned())
                        }
                    },
                    _ => None,
                };
                out.push(Row {
                    key: RowKey::Line(Selection::Agent(agent.id)),
                    depth: 1,
                    kind: RowKind::Agent {
                        title: agent.title.clone(),
                        glyph: StatusGlyph::Idle,
                        tone: GlyphTone::Faint,
                        shortcut: None,
                        note: wakes,
                        unread: false,
                        worker: false,
                        detached: false,
                        clock: None,
                        armed: false,
                        beside: Vec::new(),
                    },
                });
            }
            Part::Empty => out.push(Row {
                key: RowKey::Empty,
                depth: 0,
                kind: RowKind::Empty,
            }),
        }
    }
    out
}

/// A card's header and its lines, each lead's workers under it.
fn card(
    card: &Card,
    model: &SidebarModel,
    landed: &mut std::collections::HashMap<WorktreeRef, LandedCount>,
    now_ms: i64,
    out: &mut Vec<Row>,
) {
    let group = card.group;
    let diff = (group.diff.as_ref())
        .or(group.uncommitted.as_ref())
        .map(|d| (d.added, d.deleted))
        .filter(|(a, d)| a + d > 0);
    let tag = model.setup_in(&card.worktree).map(setup_tag);
    let merge = merge::of_worktree(model, &card.worktree).map(Box::new);
    out.push(Row {
        key: RowKey::Card(card.worktree.clone()),
        depth: 1,
        kind: RowKind::Card {
            label: group.label.clone(),
            main: group.main,
            diff,
            behind: rampant_view::sidebar::upstream::behind(group).map(|(_, n)| n),
            pr: group.pr.as_ref().map(|p| p.number),
            flags: group.signals.len(),
            tag,
            merge,
            landed: landed.remove(&card.worktree),
        },
    });
    for (k, line) in card.lines.iter().enumerate() {
        out.push(line_row(line, 2, false, now_ms));
        let Some(workers) = card.workers_at(k) else {
            continue;
        };
        if workers.folded {
            out.push(Row {
                key: RowKey::Workers(workers.lead),
                depth: 3,
                kind: RowKind::Workers {
                    count: workers.rows.len(),
                },
            });
        } else {
            for worker in &workers.rows {
                out.push(line_row(&worker.line, 3, true, now_ms));
            }
        }
    }
}

fn line_row(line: &Line, depth: u16, worker: bool, now_ms: i64) -> Row {
    let kind = match &line.kind {
        LineKind::Agent(a) => {
            let (glyph, tone) = rampant_view::sidebar::agent_status(a.row);
            let note = a.row.and_then(|r| {
                let limit = Limit::of(r.effective.as_ref(), r.usage_limit)?;
                Some(limit.label(now_ms))
            });
            RowKind::Agent {
                title: rampant_view::sidebar::model::agent_name(a.row),
                glyph,
                tone,
                shortcut: line.shortcut,
                note,
                unread: a.row.is_some_and(|r| {
                    r.needs_attention()
                        && r.effective.as_ref().map(|e| e.rank)
                            == Some(rampant_protocol::AttentionRank::FinishedUnread)
                }),
                worker,
                detached: a.detached,
                clock: a
                    .row
                    .and_then(|r| rampant_view::sidebar::clock::slot(r, now_ms)),
                armed: a.row.is_some_and(|r| {
                    r.armed.as_ref().is_some_and(|armed| {
                        !rampant_view::sidebar::clock::armed_words(armed, now_ms).is_empty()
                    })
                }),
                beside: a.beside.clone(),
            }
        }
        LineKind::Window(w) => RowKind::Window {
            name: w.name.clone(),
            shortcut: line.shortcut,
            terminals: w.terminals.len(),
            ids: w.terminals.clone(),
        },
        LineKind::Shell(s) => RowKind::Shell {
            name: s.name().to_owned(),
            shortcut: line.shortcut,
        },
    };
    Row {
        key: RowKey::Line(line.selection()),
        depth,
        kind,
    }
}

fn basename(path: &str) -> String {
    (path.trim_end_matches('/').rsplit('/').next())
        .unwrap_or(path)
        .to_owned()
}
