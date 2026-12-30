//! The status bar's parts, as the desktop app's bar has them: its
//! [`BarState`] derived from what the TUI holds ([`derive`], the desktop
//! app's `status_bar::derive`), and each part as spans of text ([`own`],
//! [`item`]), laid out from the config's `status_bar.left` and `.right`
//! ([`BarState::slots`]).

use rampant_client::View as TopicView;
use rampant_client::host::HostId;
use rampant_model::config::{BarPart, UsageMeters};
use rampant_protocol::{Checks, DaemonPhase, JobsSnapshot, Key, PrState, Review, Row, Topic};
use rampant_view::resources::{Memory, StatusItem, under_pressure};
use rampant_view::status::{BarState, Conn, Level, Meter, Own, Pace, Shown, Slot, meters};
use ratatui::style::Style;
use ratatui::text::Span;

use super::{Counts, Tone, connection};
use crate::app::App;
use crate::theme::Theme;

/// What the bar shows; what the updater says is text.
pub type State = BarState<String>;

/// The topics the bar reads besides the app's: what Rampant's processes
/// use, and the user's items.
pub const TOPICS: [Topic; 2] = [Topic::Jobs {}, Topic::StatusBar {}];

/// What the bar keeps between draws: the TUI's own memory, read when the
/// jobs are sampled, and what was last asked of rampantd's sampling.
#[derive(Debug, Default)]
pub struct Status {
    /// The TUI's footprint, read at the snapshot sampled then.
    footprint: Option<(i64, Option<u64>)>,
    /// What rampantd was last asked to sample often.
    pub(crate) watching: Option<rampant_client::JobsWatch>,
    /// What the updater has to say, for the update part.
    pub update: Option<String>,
}

impl Status {
    /// Reads the TUI's own memory again when the jobs were sampled anew.
    pub(crate) fn sampled(&mut self, jobs: Option<&JobsSnapshot>) {
        let Some(at) = jobs.map(|s| s.sampled_at_ms) else {
            return;
        };
        if self.footprint.is_none_or(|(seen, _)| seen != at) {
            self.footprint = Some((at, rampant_view::resources::app_footprint()));
        }
    }

    pub fn footprint(&self) -> Option<u64> {
        self.footprint.and_then(|(_, f)| f)
    }
}

/// The latest jobs snapshot, once one came.
pub fn jobs(sync: &crate::sync::Sync) -> Option<&JobsSnapshot> {
    match sync.view(&Topic::Jobs {})? {
        (TopicView::Jobs(s), _) => Some(s),
        _ => None,
    }
}

/// The user's items by file, once rampantd listed them.
pub fn items(
    app: &App,
) -> Option<&std::collections::BTreeMap<String, rampant_protocol::StatusItemRow>> {
    match app.sync.view(&Topic::StatusBar {})? {
        (TopicView::StatusBar(items), _) => Some(items),
        _ => None,
    }
}

fn daemon(app: &App) -> Option<&rampant_protocol::DaemonRow> {
    match app.sync.index()?.get(&Key::Daemon {})? {
        Row::Daemon(d) => Some(d),
        _ => None,
    }
}

/// The plan usage rampantd last heard of.
pub fn usage(app: &App) -> &[rampant_protocol::HarnessUsage] {
    daemon(app).map_or(&[][..], |d| d.usage.as_slice())
}

/// The bar as it stands at `now_ms`.
pub fn derive(app: &App, now_ms: i64) -> State {
    let sync = app.sync.state();
    let built = app.sidebar.built();
    let model = built.then_some(&app.sidebar.model);
    let worktree = app.selected_worktree();
    let pr = (model.zip(worktree.as_ref())).and_then(|(m, w)| m.worktree_pr(w).cloned());
    let conn = match (Conn::of(sync), model.and_then(|m| m.daemon.as_ref())) {
        (Conn::Connected | Conn::Recovering { .. }, Some(DaemonPhase::Failed { .. })) => {
            Conn::Failed
        }
        (conn, _) => conn,
    };
    let channel = (app.env.paths.as_ref())
        .map(|p| p.channel.to_string())
        .filter(|c| c != "stable" && !c.starts_with("demo-"));
    let config = app.sync.workspace().and_then(|w| w.config.as_ref());
    let daemon = daemon(app);
    let resources = jobs(&app.sync)
        .map(|s| Memory::of(s, app.status.footprint()).status(HostId::Local, s.host.pressure));
    BarState {
        update: app
            .status
            .update
            .clone()
            .filter(|_| conn != Conn::Superseded),
        conn,
        launching: !built,
        channel,
        agents: model.map(|m| {
            let counts = Counts::of(m);
            rampant_view::status::Summary {
                sessions: counts.sessions,
                needs_you: counts.needs_you > 0,
            }
        }),
        pr,
        meters: meters(usage(app), now_ms),
        usage_meters: config.map(|c| c.usage_meters).unwrap_or_default(),
        plugin_problem: daemon.and_then(|d| d.plugin_problem.clone()),
        disk_full: daemon.is_some_and(|d| d.disk_full),
        resources,
        processes_open: false,
        layout: config.map(|c| c.status_bar.clone()).unwrap_or_default(),
    }
}

/// A part's spans and whether it is one that says something is wrong,
/// which is kept when room runs short.
pub struct Part {
    pub spans: Vec<Span<'static>>,
    pub slot: Slot,
}

impl Part {
    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }
}

/// The parts at the bar's left and its right, each from its left, with
/// nothing for those that show nothing now.
pub fn parts(app: &App, state: &State) -> [Vec<Part>; 2] {
    let theme = &app.theme;
    state.slots().map(|side| {
        (side.into_iter())
            .filter_map(|slot| {
                let spans = match &slot {
                    Slot::Own(own) => own_spans(app, state, *own, theme)?,
                    Slot::Item(file) => {
                        let row = items(app)?.get(file)?;
                        Some(super::items::bar(row, theme)).filter(|s| !s.is_empty())?
                    }
                };
                Some(Part { spans, slot })
            })
            .collect()
    })
}

fn own_spans(app: &App, state: &State, own: Own, theme: &Theme) -> Option<Vec<Span<'static>>> {
    // The TUI has no launch screen to say how the connection is.
    if own == Own::Part(BarPart::Connection) {
        return Some(connection_spans(
            app,
            state.conn,
            state.channel.clone(),
            theme,
        ));
    }
    // The branch shows with the pull request's part, whether there is one.
    if own == Own::Part(BarPart::PullRequest) {
        return branch(app, state.pr.as_ref(), theme);
    }
    let shown = state.shown(own)?;
    Some(match shown {
        Shown::Connection(..) => return None,
        Shown::Agents(_) => {
            let counts = Counts::of(&app.sidebar.model);
            let mut spans = Vec::new();
            for (i, (tone, text)) in counts.text().into_iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" · ", theme.faint()));
                }
                spans.push(Span::styled(text, tone.style(theme)));
            }
            spans
        }
        Shown::Memory(item, _) => memory_spans(app, &item, theme),
        Shown::PullRequest(_) => return None,
        Shown::NoSkill(_) => vec![Span::styled("⚠ No Rampant skill", Tone::Busy.style(theme))],
        Shown::DiskFull => vec![Span::styled("⚠ Disk full", Tone::Bad.style(theme))],
        Shown::Update(text) => vec![Span::styled(format!("↑ {text}"), theme.accent())],
        Shown::Usage(meters, style) => usage_spans(&meters, style, theme),
    })
}

/// The connection's dot and words, the channel beside them if it isn't
/// the usual one.
fn connection_spans(
    app: &App,
    conn: Conn,
    channel: Option<String>,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let said = connection(app.sync.state());
    let (dot, tone) = match conn {
        Conn::Connected => ("●", Tone::Good),
        Conn::Superseded => ("●", Tone::Busy),
        Conn::Failed | Conn::Unavailable => ("✗", Tone::Bad),
        _ => ("◌", Tone::Busy),
    };
    let tone = if said.tone == Tone::Bad {
        Tone::Bad
    } else {
        tone
    };
    let text = match conn {
        // Its own words say more than the bar's.
        Conn::Failed => "rampantd failed".to_owned(),
        _ => said.text,
    };
    let mut spans = vec![
        Span::styled(dot, tone.style(theme)),
        Span::raw(" "),
        Span::styled(text, tone.style(theme)),
    ];
    if let (_, Some(note)) = conn.label() {
        spans.push(Span::styled(format!(" · {note}"), theme.faint()));
    }
    if let Some(channel) = channel {
        spans.push(Span::styled(format!(" [{channel}]"), theme.muted()));
    }
    spans
}

/// What Rampant's processes use, and how many run away.
fn memory_spans(app: &App, item: &StatusItem, theme: &Theme) -> Vec<Span<'static>> {
    let pressure = jobs(&app.sync).is_some_and(under_pressure);
    let style = if pressure {
        Tone::Bad.style(theme)
    } else {
        theme.muted()
    };
    let mut spans = vec![Span::styled(format!("mem {}", item.total), style)];
    let runaways = jobs(&app.sync).map_or(0, |s| {
        (s.jobs.iter())
            .filter(|j| j.runaway.is_some() && !j.dismissed)
            .count()
    });
    if runaways > 0 {
        let what = match runaways {
            1 => "1 runaway".to_owned(),
            n => format!("{n} runaways"),
        };
        spans.push(Span::styled(format!(" ⚠ {what}"), Tone::Busy.style(theme)));
    }
    spans
}

/// The shown worktree's branch, with its pull request and what that
/// waits on.
fn branch(
    app: &App,
    pr: Option<&rampant_protocol::PullRequest>,
    theme: &Theme,
) -> Option<Vec<Span<'static>>> {
    let worktree = app.selected_worktree()?;
    let (_, group) = app.sidebar.model.worktree(&worktree)?;
    let mut spans = vec![Span::styled(format!("⎇ {}", group.label), theme.muted())];
    if let Some(pr) = pr {
        spans.push(Span::raw(" "));
        spans.extend(pr_spans(pr, theme));
    }
    Some(spans)
}

/// A pull request's badge: its number in its state's colour, its checks
/// and review.
pub fn pr_spans(pr: &rampant_protocol::PullRequest, theme: &Theme) -> Vec<Span<'static>> {
    let s = theme.scheme;
    let state = match pr.state {
        PrState::Open => theme.fg(s.run),
        PrState::Draft => theme.fg(s.draft),
        PrState::Merged => theme.fg(s.merged),
        PrState::Closed => theme.fg(s.fail),
    };
    let mut spans = vec![Span::styled(format!("#{}", pr.number), state)];
    if let Some(checks) = pr.checks {
        let (glyph, style) = checks_glyph(checks, theme);
        spans.push(Span::styled(format!(" {glyph}"), style));
    }
    match pr.review {
        Some(Review::Approved) => spans.push(Span::styled(" approved", theme.fg(s.run))),
        Some(Review::ChangesRequested) => {
            spans.push(Span::styled(" changes asked", theme.fg(s.wait)))
        }
        _ => {}
    }
    if pr.mergeable == Some(false) && pr.state == PrState::Open {
        spans.push(Span::styled(" conflicts", theme.fg(s.fail)));
    }
    spans
}

pub fn checks_glyph(checks: Checks, theme: &Theme) -> (&'static str, Style) {
    let s = theme.scheme;
    match checks {
        Checks::Passing => ("✓", theme.fg(s.run)),
        Checks::Failing => ("✗", theme.fg(s.fail)),
        Checks::Pending => ("●", theme.fg(s.wait)),
    }
}

/// A pace's colour, as the desktop app's meters have it.
pub fn pace_style(pace: Pace, theme: &Theme) -> Style {
    let s = theme.scheme;
    match pace {
        Pace::Within => theme.fg(s.text2),
        Pace::Ahead => theme.fg(s.wait),
        Pace::Near => theme.fg(s.fail),
    }
}

const COLUMNS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// A level as an upright bar, filled from the bottom.
fn column(level: &Level) -> char {
    COLUMNS[(usize::from(level.used_pct.min(100)) * 7)
        .div_ceil(100)
        .min(7)]
}

/// Each provider's plan: its name, then an upright bar per span
/// (`columns`) or its percentage (`stacked`).
fn usage_spans(meters: &[Meter], style: UsageMeters, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, meter) in meters.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(
            format!("{} ", meter.harness.short_name()),
            theme.muted(),
        ));
        match style {
            UsageMeters::Columns => {
                for level in &meter.levels {
                    spans.push(Span::styled(
                        column(level).to_string(),
                        pace_style(level.tone, theme),
                    ));
                }
            }
            UsageMeters::Stacked => {
                // The window furthest ahead of its pace, else the fullest.
                let shown = (meter.levels.iter())
                    .max_by_key(|l| (l.tone, l.used_pct))
                    .map_or((meter.used_pct, meter.tone), |l| (l.used_pct, l.tone));
                spans.push(Span::styled(
                    format!("{}%", shown.0),
                    pace_style(shown.1, theme),
                ));
            }
        }
    }
    spans
}
