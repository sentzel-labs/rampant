//! The status bar's details: the cards of its parts, in one sheet (`s` in the
//! sidebar). The connection; the agents that need the user, work or finished
//! unread, to go to; the shown worktree's pull request; plan usage by window
//! with its pace and reset; memory, with the processes; the user's items with
//! their cards, what they can be clicked for, and restarting, hiding or
//! removing them; and the notifications: banners on or off, and which alerts
//! ring.

use rampant_client::View as TopicView;
use rampant_model::config::{BannerScope, BarEntry, BarMove, BarSide};
use rampant_protocol::{
    Action, DaemonPhase, HarnessUsage, Key, Row, StatusItemAct, StatusItemRow, StatusItemState,
    Topic,
};
use rampant_view::resources::Memory;
use rampant_view::sidebar::traversal::Key as Want;
use rampant_view::status::{Conn, Pace, current_windows};
use rampant_view::workspace;
use ratatui::text::Span;

use super::bar::pace_style;
use super::{Counts, connection};
use crate::app::App;
use crate::attention::sheet::{Act, Entry, Sheet, Source};
use crate::attention::{pr, processes};
use crate::notify::Flavor;
use crate::sidebar::Item;
use crate::views::{Ctx, View};

/// What only the app knows, as it was when the sheet opened.
pub struct Details {
    banners: bool,
    flavor: Flavor,
    tmux: bool,
    footprint: Option<u64>,
    update: Option<String>,
}

pub fn open(app: &App) -> Box<dyn View> {
    Box::new(Sheet::new(Details {
        banners: app.notifier.enabled,
        flavor: app.notifier.osc.flavor,
        tmux: app.notifier.osc.tmux,
        footprint: app.status.footprint(),
        update: app.status.update.clone(),
    }))
}

fn daemon<'a>(ctx: &Ctx<'a>) -> Option<&'a rampant_protocol::DaemonRow> {
    match ctx.sync.index()?.get(&Key::Daemon {})? {
        Row::Daemon(d) => Some(d),
        _ => None,
    }
}

impl Source for Details {
    fn title(&self, _: &Ctx) -> String {
        "Status".to_owned()
    }

    fn topics(&self) -> Vec<Topic> {
        super::TOPICS.to_vec()
    }

    fn entries(&self, ctx: &Ctx) -> Vec<Entry> {
        let mut out = Vec::new();
        self.connection(ctx, &mut out);
        self.agents(ctx, &mut out);
        self.pull_request(ctx, &mut out);
        self.usage(ctx, &mut out);
        self.memory(ctx, &mut out);
        self.items(ctx, &mut out);
        self.notifications(ctx, &mut out);
        out
    }
}

impl Details {
    fn connection(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        let said = connection(ctx.sync.state());
        out.push(Entry::heading("Connection", ctx));
        out.push(Entry::text(said.text, said.tone.style(styles)));
        let mut conn = Conn::of(ctx.sync.state());
        if let Some(DaemonPhase::Failed { .. }) = ctx.sidebar.daemon {
            conn = Conn::Failed;
        }
        if let (_, Some(note)) = conn.label() {
            out.push(Entry::text(note, styles.muted()));
        }
        if let Some(paths) = &ctx.env.paths {
            out.push(Entry::text(
                format!("Channel {}", paths.channel),
                styles.muted(),
            ));
        }
        if let Some(d) = daemon(ctx) {
            if let Some(problem) = &d.plugin_problem {
                out.push(Entry::text(
                    format!(
                        "Agents start without Rampant's skill, so they don't know the \
                         Rampant command: {problem}"
                    ),
                    styles.fg(styles.colors.wait),
                ));
            }
            if d.disk_full {
                out.push(Entry::text(
                    rampant_view::status::DISK_FULL,
                    styles.fg(styles.colors.fail),
                ));
            }
        }
        if let Some(update) = &self.update {
            out.push(Entry::text(update.clone(), styles.accent()));
        }
    }

    /// The agents by what they want, as the agents item's card groups
    /// them; each opens.
    fn agents(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        out.push(Entry::blank());
        out.push(Entry::heading("Agents", ctx));
        let counts = Counts::of(ctx.sidebar);
        let text: Vec<String> = counts.text().into_iter().map(|(_, t)| t).collect();
        out.push(Entry::text(text.join(" · "), styles.muted()));
        let mut groups: [(&str, Vec<_>); 3] = [
            ("Need you", Vec::new()),
            ("Working", Vec::new()),
            ("Unread", Vec::new()),
        ];
        for row in ctx.sidebar.agents() {
            let at = match super::group(row) {
                Some(super::Group::NeedsYou) => 0,
                Some(super::Group::Working) => 1,
                Some(super::Group::Unread) => 2,
                None => continue,
            };
            groups[at].1.push(row);
        }
        // The oldest want first, as the traversal goes.
        groups[0].1.sort_by_key(|r| Want::of(r));
        for (title, rows) in groups {
            if rows.is_empty() {
                continue;
            }
            out.push(Entry::text(title, styles.text()));
            for row in rows {
                let mut spans = vec![Span::styled(format!("  {}", row.title), styles.text())];
                if let Some(request) = row.open_request.as_ref().filter(|_| row.needs_you) {
                    spans.push(Span::styled(format!("  {request}"), styles.muted()));
                }
                out.push(Entry::spans(spans).act(Act::Open(Item::Session(row.id))));
            }
        }
    }

    fn pull_request(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let Some(at) = ctx.sync.workspace().and_then(workspace::selected_worktree) else {
            return;
        };
        let Some(pr) = ctx.sidebar.worktree_pr(at) else {
            return;
        };
        out.push(Entry::blank());
        out.push(Entry::heading("Pull request", ctx));
        let mut spans = super::bar::pr_spans(pr, ctx.styles);
        if let Some(title) = &pr.title {
            spans.push(Span::styled(format!("  {title}"), ctx.styles.text()));
        }
        let at = at.clone();
        out.push(
            Entry::spans(spans).act(Act::Sheet(std::rc::Rc::new(move || pr::open(at.clone())))),
        );
    }

    /// Each provider's plan, window by window.
    fn usage(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        let usage: &[HarnessUsage] = daemon(ctx).map_or(&[], |d| &d.usage);
        let now_ms = rampant_core::clock::now_ms();
        if usage.is_empty() {
            return;
        }
        out.push(Entry::blank());
        out.push(Entry::heading("Plan usage", ctx));
        for u in usage {
            let mut head = u.harness.short_name().to_owned();
            if let Some(account) = &u.account {
                head.push_str(&format!(" · {}", account.email));
                if let Some(plan) = &account.plan {
                    head.push_str(&format!(" ({plan})"));
                }
            }
            out.push(Entry::text(head, styles.text()));
            let mut any = false;
            for w in current_windows(u, now_ms) {
                any = true;
                let pace = Pace::of(w, u.usage.at_ms);
                let span = match w.span {
                    rampant_model::PlanSpan::FiveHours => "5 hours",
                    rampant_model::PlanSpan::SevenDays => "7 days",
                };
                let mut text = format!("  {span}");
                if let Some(group) = &w.group {
                    text.push_str(&format!(" ({group})"));
                }
                text.push_str(&format!(": {}% used", w.used_pct));
                if let Some(resets) = w.resets_at_ms {
                    text.push_str(&format!(
                        ", resets {}",
                        rampant_view::fmt::clock(resets, now_ms)
                    ));
                }
                let (filled, rest) = super::items::meter(f32::from(w.used_pct) / 100., 10);
                let mut spans = vec![
                    Span::styled("  ", styles.text()),
                    Span::styled(filled, pace_style(pace, styles)),
                    Span::styled(rest, styles.faint()),
                    Span::styled(text, pace_style(pace, styles)),
                ];
                match pace {
                    Pace::Ahead => spans.push(Span::styled(" · ahead of pace", styles.muted())),
                    Pace::Near => spans.push(Span::styled(" · nearly used up", styles.muted())),
                    Pace::Within => {}
                }
                out.push(Entry::spans(spans));
            }
            if !any {
                out.push(Entry::text("  Every window reset since", styles.faint()));
            }
        }
    }

    fn memory(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        let Some((TopicView::Jobs(s), _)) = ctx.sync.view(&Topic::Jobs {}) else {
            return;
        };
        let summary = Memory::of(s, self.footprint).summary();
        out.push(Entry::blank());
        out.push(Entry::heading("Memory", ctx));
        out.push(Entry::text(
            format!(
                "{} in all: agents {}, shells {}, rampantd {}, this window {}",
                summary.total,
                summary.agents,
                summary.terminals,
                summary.daemon,
                summary.app.unwrap_or_default()
            ),
            styles.text(),
        ));
        let runaways = (s.jobs.iter()).filter(|j| j.runaway.is_some() && !j.dismissed);
        let runaways = runaways.count();
        let label = match runaways {
            0 => "Processes…".to_owned(),
            1 => "Processes… 1 runs away".to_owned(),
            n => format!("Processes… {n} run away"),
        };
        out.push(
            Entry::text(label, styles.accent()).act(Act::Sheet(std::rc::Rc::new(|| {
                processes::open(processes::Scope::All)
            }))),
        );
    }

    /// The user's items: those the bar lists, then those it doesn't.
    fn items(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        let Some((TopicView::StatusBar(items), _)) = ctx.sync.view(&Topic::StatusBar {}) else {
            return;
        };
        if items.is_empty() {
            return;
        }
        let layout = (ctx.sync.workspace())
            .and_then(|w| w.config.as_ref())
            .map(|c| c.status_bar.clone())
            .unwrap_or_default();
        out.push(Entry::blank());
        out.push(Entry::heading("Your items", ctx));
        let mut rows: Vec<&StatusItemRow> = items.values().collect();
        rows.sort_by_key(|r| !layout.has_program(&r.file));
        for row in rows {
            let listed = layout.has_program(&row.file);
            let (state, color) = match &row.state {
                StatusItemState::Running { .. } => ("running", styles.colors.muted),
                StatusItemState::Waiting { .. } => ("waiting to run again", styles.colors.muted),
                StatusItemState::Failed { .. } => ("broken", styles.colors.fail),
                StatusItemState::Off {} => ("not in the bar", styles.colors.faint),
            };
            let mut spans = vec![Span::styled(row.name().to_owned(), styles.text())];
            spans.push(Span::styled(format!(" · {state}  "), styles.fg(color)));
            spans.extend(super::items::bar(row, styles));
            out.push(Entry::spans(spans).act(Act::Choose(
                row.name().to_owned(),
                item_menu(row, listed, ctx),
            )));
            if let StatusItemState::Failed { error, stderr, .. } = &row.state {
                out.push(Entry::text(
                    format!("  {error}"),
                    styles.fg(styles.colors.fail),
                ));
                if let Some(stderr) = stderr.as_ref().and_then(|e| e.lines().last()) {
                    out.push(Entry::text(format!("  {stderr}"), styles.faint()));
                }
            }
            if let Some(picture) = &row.picture {
                for line in super::items::card(picture, styles) {
                    let mut spans = vec![Span::raw("  ")];
                    spans.extend(line);
                    out.push(Entry::spans(spans));
                }
            }
            for warning in &row.warnings {
                out.push(Entry::text(format!("  ⚠ {warning}"), styles.muted()));
            }
        }
    }

    fn notifications(&self, ctx: &Ctx, out: &mut Vec<Entry>) {
        let styles = ctx.styles;
        let config = ctx.sync.workspace().and_then(|w| w.config.as_ref());
        out.push(Entry::blank());
        out.push(Entry::heading("Notifications", ctx));
        let how = match (self.flavor, self.tmux) {
            (Flavor::Off, _) => "the terminal is asked for none".to_owned(),
            (flavor, false) => format!("asked of the terminal with {}", flavor.name()),
            (flavor, true) => format!("asked of the terminal with {}, through tmux", flavor.name()),
        };
        let (label, act) = if self.banners {
            (format!("Banners on, {how}"), Act::Banners(false))
        } else {
            ("Banners off".to_owned(), Act::Banners(true))
        };
        let hint = if self.banners {
            "  Enter turns them off"
        } else {
            "  Enter turns them on"
        };
        out.push(
            Entry::spans(vec![
                Span::styled(label, styles.text()),
                Span::styled(hint, styles.faint()),
            ])
            .act(act),
        );
        let scope = config.map(|c| c.banners).unwrap_or_default();
        out.push(Entry::text(
            match scope {
                BannerScope::Everything => {
                    "For agents that need you or finished, and programs in shells"
                }
                BannerScope::NeedsYou => "For agents that need you",
            },
            styles.muted(),
        ));
        let sounds = config
            .map(|c| c.notification_sounds.clone())
            .unwrap_or_default();
        let rings: Vec<&str> = [
            (sounds.needs_you.is_some(), "needing you"),
            (sounds.finished.is_some(), "finishing"),
            (sounds.shell.is_some(), "shells"),
        ]
        .into_iter()
        .filter_map(|(on, what)| on.then_some(what))
        .collect();
        out.push(Entry::text(
            match rings.as_slice() {
                [] => "The bell rings for none".to_owned(),
                rings => format!("The bell rings for {}", rings.join(", ")),
            },
            styles.muted(),
        ));
    }
}

/// What can be done to the item: click its pieces, run it again, take it
/// out of the bar or put it in, or remove it.
fn item_menu(row: &StatusItemRow, listed: bool, ctx: &Ctx) -> Vec<Entry> {
    let styles = ctx.styles;
    let send = |act: StatusItemAct, what: String| Act::Send {
        action: Action::StatusItem {
            file: row.file.clone(),
            act,
        },
        what,
    };
    let arrange = |to: BarMove, what: String| Act::Send {
        action: Action::ArrangeStatusBar {
            entry: BarEntry::Program(row.file.clone()),
            to,
        },
        what,
    };
    let mut out = Vec::new();
    let runs = matches!(row.state, StatusItemState::Running { .. });
    if let Some(picture) = row.picture.as_ref().filter(|_| runs) {
        for (id, said) in super::items::clickable(picture) {
            out.push(
                Entry::text(format!("Click “{said}”"), styles.text())
                    .act(send(StatusItemAct::Click { id }, format!("Clicked {said}"))),
            );
        }
    }
    out.push(Entry::text("Restart it", styles.text()).act(send(
        StatusItemAct::Restart {},
        format!("Restarted {}", row.name()),
    )));
    if listed {
        out.push(
            Entry::text("Take it out of the bar", styles.text()).act(arrange(
                BarMove::Hide {},
                format!("{} is out of the bar", row.name()),
            )),
        );
        for side in [BarSide::Left, BarSide::Right] {
            let name = match side {
                BarSide::Left => "left",
                BarSide::Right => "right",
            };
            out.push(
                Entry::text(format!("Move it to the {name} end"), styles.text()).act(arrange(
                    BarMove::To { side, before: None },
                    format!("Moved {}", row.name()),
                )),
            );
        }
    } else {
        out.push(
            Entry::text("Show it in the bar", styles.text()).act(arrange(
                BarMove::Show { side: None },
                format!("{} is in the bar", row.name()),
            )),
        );
    }
    out.push(
        Entry::text(format!("Copy its path, {}", row.path), styles.text()).act(Act::Copy {
            text: row.path.clone(),
            what: format!("the path of {}", row.name()),
        }),
    );
    out.push(
        Entry::text(
            "Remove it (moves its program to the trash)",
            styles.fg(styles.colors.fail),
        )
        .act(send(
            StatusItemAct::Remove {},
            format!("Removed {}", row.name()),
        )),
    );
    out
}
