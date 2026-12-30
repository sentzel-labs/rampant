//! The window's bottom bar without GPUI: the connection to rampantd, how
//! many sessions there are, the focused worktree's pull request and how
//! much of the user's plan the agents' providers report used. A front end
//! derives a [`BarState`] when what it shows changes, and draws its
//! [`BarState::slots`], each as [`BarState::shown`] says.

use rampant_client::ConnState;
use rampant_client::sync::state::{SyncState, recovering_line};
use rampant_config::UsageMeters;
use rampant_model::config::{BarEntry, BarLayout, BarPart, BarSide};
use rampant_model::{Harness, PlanSpan, PlanWindow};
use rampant_protocol::{Account, DaemonPhase, HarnessUsage, PullRequest};

use crate::resources::StatusItem;

/// What the bar shows. `U` is what the updater has to say, as the front
/// end draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct BarState<U> {
    pub conn: Conn,
    /// The window has nothing to show yet, and says itself how the
    /// connection is.
    pub launching: bool,
    /// The channel, unless it is `stable` or a demo's (`scripts/demo-app`),
    /// which stays out of its screenshots.
    pub channel: Option<String>,
    /// The sidebar's agents; unknown until the index is.
    pub agents: Option<Summary>,
    pub pr: Option<PullRequest>,
    pub meters: Vec<Meter>,
    /// How the meters are drawn.
    pub usage_meters: UsageMeters,
    /// Why agents start without Rampant's Claude plugin.
    pub plugin_problem: Option<String>,
    pub disk_full: bool,
    /// What Rampant's processes use, once sampled.
    pub resources: Option<StatusItem>,
    /// The Processes popover is open, so the item's tooltip doesn't show.
    pub processes_open: bool,
    /// What the updater has to say.
    pub update: Option<U>,
    /// What the config lists for the bar.
    pub layout: BarLayout,
}

impl<U> Default for BarState<U> {
    fn default() -> Self {
        Self {
            conn: Conn::default(),
            launching: false,
            channel: None,
            agents: None,
            pr: None,
            meters: Vec::new(),
            usage_meters: UsageMeters::default(),
            plugin_problem: None,
            disk_full: false,
            resources: None,
            processes_open: false,
            update: None,
            layout: BarLayout::default(),
        }
    }
}

/// Something of Rampant's own in the bar: a part the config can list, or a
/// problem that shows whatever it lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Own {
    Part(BarPart),
    /// Agents start without Rampant's skill.
    NoSkill,
    /// The disk is full.
    DiskFull,
}

/// What a full disk means for the user.
pub const DISK_FULL: &str = "The disk is full. Agents wait until there is space to save \
     their work, then go on.";

impl Own {
    pub const ALL: [Self; 8] = [
        Self::Part(BarPart::Connection),
        Self::Part(BarPart::Agents),
        Self::Part(BarPart::Memory),
        Self::Part(BarPart::PullRequest),
        Self::Part(BarPart::Update),
        Self::Part(BarPart::Usage),
        Self::NoSkill,
        Self::DiskFull,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Part(part) => part.as_str(),
            Self::NoSkill => "no-skill",
            Self::DiskFull => "disk-full",
        }
    }

    pub fn part(self) -> Option<BarPart> {
        match self {
            Self::Part(part) => Some(part),
            Self::NoSkill | Self::DiskFull => None,
        }
    }
}

/// What `entry` is called where the user reads of it.
pub fn label(entry: &BarEntry) -> String {
    let part = match entry {
        BarEntry::Program(file) => return rampant_protocol::item_name(file).to_owned(),
        BarEntry::Part(part) => part,
    };
    match part {
        BarPart::Connection => "Connection",
        BarPart::Agents => "Agents",
        BarPart::Memory => "Memory",
        BarPart::PullRequest => "Pull request",
        BarPart::Update => "Update",
        BarPart::Usage => "Usage",
    }
    .to_owned()
}

/// How long after rampantd did what it was asked the config may still say
/// otherwise.
pub const SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

/// What one of [`Own`] shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown<U> {
    /// With the channel to name beside it.
    Connection(Conn, Option<String>),
    Agents(Summary),
    /// Whether the Processes popover is open.
    Memory(StatusItem, bool),
    PullRequest(Box<PullRequest>),
    NoSkill(String),
    DiskFull,
    Update(U),
    Usage(Vec<Meter>, UsageMeters),
}

/// Something with a place in the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    Own(Own),
    /// The user's item of this program.
    Item(String),
}

impl<U: Clone> BarState<U> {
    /// What `own` shows now, if anything.
    pub fn shown(&self, own: Own) -> Option<Shown<U>> {
        match own {
            Own::Part(BarPart::Connection) => {
                (!self.launching).then(|| Shown::Connection(self.conn, self.channel.clone()))
            }
            Own::Part(BarPart::Agents) => self.agents.map(Shown::Agents),
            Own::Part(BarPart::Memory) => {
                (self.resources.clone()).map(|item| Shown::Memory(item, self.processes_open))
            }
            Own::Part(BarPart::PullRequest) => {
                self.pr.clone().map(|pr| Shown::PullRequest(Box::new(pr)))
            }
            Own::Part(BarPart::Update) => self.update.clone().map(Shown::Update),
            Own::Part(BarPart::Usage) => (!self.meters.is_empty())
                .then(|| Shown::Usage(self.meters.clone(), self.usage_meters)),
            Own::NoSkill => self.plugin_problem.clone().map(Shown::NoSkill),
            Own::DiskFull => self.disk_full.then_some(Shown::DiskFull),
        }
    }

    /// What has a place at the left of the bar and at its right, each from
    /// its left. A problem has one though the config lists none for it.
    pub fn slots(&self) -> [Vec<Slot>; 2] {
        let connection = BarEntry::Part(BarPart::Connection);
        let unlisted = self.conn.is_trouble() && !self.layout.has(&connection);
        let of = |entry: &BarEntry| match entry {
            BarEntry::Part(part) => Slot::Own(Own::Part(*part)),
            BarEntry::Program(file) => Slot::Item(file.clone()),
        };
        let left = (unlisted.then_some(&connection).into_iter())
            .chain(self.layout.side(BarSide::Left))
            .map(of)
            .chain([Slot::Own(Own::NoSkill), Slot::Own(Own::DiskFull)]);
        let right = self.layout.side(BarSide::Right).iter().map(of);
        [left.collect(), right.collect()]
    }
}

/// What the bar's agents item says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The sessions not archived, with a process or not.
    pub sessions: usize,
    /// At least one of them needs the user.
    pub needs_you: bool,
}

impl Summary {
    pub fn text(self) -> String {
        match self.sessions {
            1 => "1 session".to_owned(),
            n => format!("{n} sessions"),
        }
    }
}

/// The connection to rampantd, as the bar names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Conn {
    #[default]
    Connecting,
    /// rampantd taking actions.
    Connected,
    /// Welcomed, waiting for rampantd's state.
    Syncing,
    /// Connected while rampantd recovers its sessions: `done` of `total`,
    /// which is 0 until it has found them.
    Recovering { done: u64, total: u64 },
    /// Connected, but rampantd failed and takes no actions until restarted.
    Failed,
    /// Lost after it was up; the app tries again on its own.
    Reconnecting,
    /// Refused, or never reached.
    Unavailable,
    /// Refused by a newer rampantd: restarting the app reconnects.
    Superseded,
}

impl Conn {
    /// The connection as a whole. A view still waiting for its snapshot,
    /// as a chat has that was just opened or that a new connection
    /// subscribed again, doesn't count: that is the view's to say.
    pub fn of(state: &SyncState) -> Self {
        let up = match state.conn() {
            ConnState::Ready => true,
            ConnState::Synchronizing => state.settled(),
            _ => false,
        };
        match state.conn() {
            _ if up && state.daemon_ready() => Self::Connected,
            _ if up => match state.phase() {
                Some(&DaemonPhase::Recovering { done, total }) => Self::Recovering { done, total },
                _ => Self::Recovering { done: 0, total: 0 },
            },
            ConnState::Synchronizing => Self::Syncing,
            ConnState::Incompatible(_) if state.superseded() => Self::Superseded,
            ConnState::Incompatible(_) | ConnState::CrashLoop { .. } => Self::Unavailable,
            // Welcomed, before the state that says so.
            ConnState::Negotiating if state.welcomed() => Self::Syncing,
            _ if state.welcomed() => Self::Reconnecting,
            _ if state.error().is_none() => Self::Connecting,
            _ => Self::Unavailable,
        }
    }

    /// The state in plain words, then what it means for the user, if
    /// anything: shown quieter.
    pub fn label(self) -> (String, Option<&'static str>) {
        let (state, note) = match self {
            Self::Connecting => ("Connecting to rampantd…", None),
            Self::Connected => ("rampantd connected", None),
            Self::Syncing => ("Syncing with rampantd…", Some("Read-only")),
            Self::Recovering { done, total } => {
                let line = recovering_line(done, total);
                return (line, Some("Read-only"));
            }
            Self::Failed => ("rampantd failed", Some("Restart rampantd")),
            Self::Reconnecting => ("Reconnecting to rampantd…", Some("Read-only")),
            Self::Unavailable => ("rampantd unavailable", Some("Read-only")),
            Self::Superseded => ("Update installed", Some("Restart Rampant")),
        };
        (state.to_owned(), note)
    }

    /// Whether something is wrong, which the bar says even if it isn't to
    /// say how the connection is.
    pub fn is_trouble(self) -> bool {
        !matches!(self, Self::Connecting | Self::Connected | Self::Syncing)
    }

    /// Whether the app is getting there on its own: a spinner, not a dot.
    pub fn pending(self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::Syncing | Self::Recovering { .. } | Self::Reconnecting
        )
    }
}

/// One provider's plan usage: its fullest window that hasn't reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meter {
    pub harness: Harness,
    pub used_pct: u16,
    pub tone: Pace,
    /// Every window that hasn't reset, shortest first within each group.
    pub windows: Vec<PlanWindow>,
    /// The fullest window of each span the provider reports, shortest
    /// first: one bar each.
    pub levels: Vec<Level>,
    /// Who the usage is of, where known.
    pub account: Option<Account>,
    /// When the usage was observed.
    pub at_ms: i64,
}

/// How full a provider's windows of one span are: the fullest across its
/// groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub span: PlanSpan,
    pub used_pct: u16,
    pub tone: Pace,
}

/// How a window's use compares with the time gone of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pace {
    Within,
    /// More used than the share of the window gone when it was reported.
    Ahead,
    /// 90% or more used.
    Near,
}

impl Pace {
    /// The pace of `w`, as reported at `at_ms`.
    pub fn of(w: &PlanWindow, at_ms: i64) -> Self {
        if w.used_pct >= 90 {
            return Self::Near;
        }
        let elapsed_pct = w.resets_at_ms.map(|resets| {
            let span = w.span.duration_ms();
            let gone = (at_ms - (resets - span)).clamp(0, span);
            gone * 100 / span
        });
        match elapsed_pct {
            Some(elapsed) if i64::from(w.used_pct) > elapsed => Self::Ahead,
            _ => Self::Within,
        }
    }
}
/// Each provider's meter, of the windows not reset by `now_ms`.
pub fn meters(usage: &[HarnessUsage], now_ms: i64) -> Vec<Meter> {
    usage
        .iter()
        .filter_map(|u| {
            let windows: Vec<PlanWindow> = current_windows(u, now_ms).cloned().collect();
            // The fullest; the shorter of two as full, then the faster pace.
            let fullness = |w: &&PlanWindow| {
                (
                    w.used_pct,
                    std::cmp::Reverse(w.span),
                    Pace::of(w, u.usage.at_ms),
                )
            };
            let top = windows.iter().max_by_key(fullness)?;
            let levels = [PlanSpan::FiveHours, PlanSpan::SevenDays]
                .into_iter()
                .filter_map(|span| {
                    let w = (windows.iter())
                        .filter(|w| w.span == span)
                        .max_by_key(fullness)?;
                    Some(Level {
                        span,
                        used_pct: w.used_pct,
                        tone: Pace::of(w, u.usage.at_ms),
                    })
                })
                .collect();
            Some(Meter {
                harness: u.harness,
                used_pct: top.used_pct,
                tone: Pace::of(top, u.usage.at_ms),
                levels,
                windows,
                account: u.account.clone(),
                at_ms: u.usage.at_ms,
            })
        })
        .collect()
}

/// When `w`, as reported at `at_ms`, is over and its figure void: at its
/// reset, or without one, once as long as it lasts has passed.
pub fn ends_ms(w: &PlanWindow, at_ms: i64) -> i64 {
    w.resets_at_ms
        .unwrap_or_else(|| at_ms.saturating_add(w.span.duration_ms()))
}

/// When the next window of `usage` is over after `now_ms`, which changes
/// the meters.
pub fn next_reset(usage: &[HarnessUsage], now_ms: i64) -> Option<i64> {
    (usage.iter())
        .flat_map(|u| u.usage.windows.iter().map(|w| ends_ms(w, u.usage.at_ms)))
        .filter(|&r| r > now_ms)
        .min()
}

/// `usage`'s windows not reset by `now_ms`.
pub fn current_windows(usage: &HarnessUsage, now_ms: i64) -> impl Iterator<Item = &PlanWindow> {
    (usage.usage.windows.iter()).filter(move |w| ends_ms(w, usage.usage.at_ms) > now_ms)
}
