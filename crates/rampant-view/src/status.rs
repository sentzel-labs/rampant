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

/// Copied from the GPUI app's status bar tests, for what is worked out here.
#[cfg(test)]
mod tests {
    use rampant_client::{ConnState, Event, Incompatible};
    use rampant_model::PlanUsage;
    use rampant_protocol::Refusal;

    use super::*;

    const HOUR: i64 = 3_600_000;

    fn welcome(phase: DaemonPhase) -> Event {
        Event::Welcome {
            instance: "01JEB6Q8Z3M4N5P6Q7R8S9T0VW".parse().unwrap(),
            build_id: "b".into(),
            build_seq: 1,
            projection_epoch: 1,
            phase,
            store_id: String::new(),
        }
    }

    fn window(span: PlanSpan, used_pct: u16, resets_at_ms: i64) -> PlanWindow {
        PlanWindow {
            span,
            used_pct,
            resets_at_ms: Some(resets_at_ms),
            group: None,
        }
    }

    fn claude(at_ms: i64, windows: Vec<PlanWindow>) -> HarnessUsage {
        HarnessUsage {
            harness: Harness::Claude,
            usage: PlanUsage { at_ms, windows },
            account: None,
        }
    }

    #[test]
    fn the_connection_reads_connected_only_while_the_app_can_act() {
        let mut sync = SyncState::default();
        assert_eq!(Conn::of(&sync), Conn::Connecting);
        sync.apply(Event::State(ConnState::Connecting));
        assert_eq!(Conn::of(&sync), Conn::Connecting);
        sync.apply(welcome(DaemonPhase::Ready {}));
        sync.apply(Event::State(ConnState::Ready));
        assert_eq!(Conn::of(&sync), Conn::Connected);

        sync.apply(Event::State(ConnState::Disconnected));
        assert_eq!(Conn::of(&sync), Conn::Reconnecting);
        sync.apply(Event::State(ConnState::Connecting));
        assert_eq!(Conn::of(&sync), Conn::Reconnecting);
        sync.apply(Event::State(ConnState::Synchronizing));
        assert_eq!(Conn::of(&sync), Conn::Syncing);

        sync.apply(Event::State(ConnState::Incompatible(
            Incompatible::Refused(Refusal::UiLocked {}),
        )));
        assert_eq!(Conn::of(&sync), Conn::Unavailable);
    }

    #[test]
    fn a_crash_loop_reads_unavailable_before_and_after_welcome() {
        let mut pre = SyncState::default();
        pre.apply(Event::State(ConnState::CrashLoop {
            detail: "exit 1".into(),
        }));
        assert_eq!(Conn::of(&pre), Conn::Unavailable);

        let mut post = SyncState::default();
        post.apply(welcome(DaemonPhase::Ready {}));
        post.apply(Event::State(ConnState::Ready));
        post.apply(Event::State(ConnState::CrashLoop {
            detail: "exit 1".into(),
        }));
        assert_eq!(Conn::of(&post), Conn::Unavailable);
    }

    #[test]
    fn a_view_awaiting_its_snapshot_leaves_the_connection_connected() {
        let mut sync = SyncState::default();
        sync.apply(Event::State(ConnState::Negotiating));
        // The welcome comes before the state that follows it.
        sync.apply(welcome(DaemonPhase::Ready {}));
        assert_eq!(Conn::of(&sync), Conn::Syncing);
        sync.apply(Event::State(ConnState::Ready));
        // A chat just opened waits for its topics.
        (sync.store_mut()).track(
            rampant_client::TopicHandle(9),
            rampant_protocol::Topic::Workspace {},
        );
        assert!(!sync.can_act());
        assert_eq!(Conn::of(&sync), Conn::Connected);
    }

    #[test]
    fn a_chat_still_syncing_leaves_the_connection_connected() {
        use rampant_client::TopicHandle;
        use rampant_protocol::{ServerMsg, SubId, Topic, TopicSnapshot};
        let mut sync = SyncState::default();
        let topics = [
            (1, Topic::Index {}),
            (2, Topic::Workspace {}),
            (3, Topic::Jobs {}),
        ];
        for (n, topic) in topics {
            sync.store_mut().track(TopicHandle(n), topic);
        }
        sync.apply(welcome(DaemonPhase::Ready {}));
        sync.apply(Event::State(ConnState::Synchronizing));
        let bodies = [
            TopicSnapshot::Index { rows: Vec::new() },
            TopicSnapshot::Workspace {
                sidebar_projects: Vec::new(),
                profile: None,
                ui_state: None,
                display: None,
                config: None,
                rows: Vec::new(),
            },
        ];
        for (n, body) in (1..).zip(bodies) {
            assert_eq!(Conn::of(&sync), Conn::Syncing);
            let (handle, sub) = (TopicHandle(n), SubId(n));
            sync.apply(Event::Resubscribed { handle, sub });
            let msg = ServerMsg::Snapshot { sub, seq: 0, body };
            sync.apply(Event::Topic { handle, msg });
        }
        assert_eq!(Conn::of(&sync), Conn::Connected);
        assert!(!sync.connected() && !sync.can_act(), "no action goes early");
    }

    #[test]
    fn a_recovering_rampantd_reads_recovering() {
        let mut sync = SyncState::default();
        sync.apply(welcome(DaemonPhase::Recovering { done: 1, total: 3 }));
        sync.apply(Event::State(ConnState::Ready));
        assert_eq!(Conn::of(&sync), Conn::Recovering { done: 1, total: 3 });
        assert_eq!(Conn::of(&sync).label().0, "Recovering sessions 1/3");
        sync.apply(Event::DaemonReady);
        assert_eq!(Conn::of(&sync), Conn::Connected);
    }

    #[test]
    fn a_meter_shows_the_fullest_window_not_yet_reset() {
        let now = 100 * HOUR;
        // Reported an hour ago, with two of five hours gone: 62% is ahead.
        let usage = [claude(
            now - HOUR,
            vec![
                window(PlanSpan::FiveHours, 62, now + 2 * HOUR),
                window(PlanSpan::SevenDays, 18, now + 100 * HOUR),
            ],
        )];
        let shown = meters(&usage, now);
        assert_eq!(shown.len(), 1);
        assert_eq!((shown[0].used_pct, shown[0].tone), (62, Pace::Ahead));
        assert_eq!(shown[0].windows.len(), 2);

        // Once the five-hour window resets, the weekly one is left, used
        // more slowly than its time goes.
        let later = meters(&usage, now + 2 * HOUR);
        assert_eq!((later[0].used_pct, later[0].tone), (18, Pace::Within));
        assert_eq!(next_reset(&usage, now), Some(now + 2 * HOUR));
        assert_eq!(next_reset(&usage, now + 2 * HOUR), Some(now + 100 * HOUR));

        // Every window reset: no meter.
        assert!(meters(&usage, now + 100 * HOUR).is_empty());
        assert_eq!(next_reset(&usage, now + 100 * HOUR), None);
    }

    #[test]
    fn a_meter_is_near_from_90_percent_and_the_shorter_window_wins_a_tie() {
        let now = 10 * HOUR;
        let full = [claude(
            now,
            vec![window(PlanSpan::SevenDays, 90, now + HOUR)],
        )];
        let shown = meters(&full, now);
        assert_eq!(shown[0].tone, Pace::Near);
        // A provider that reports one window has one level.
        assert_eq!(
            shown[0].levels,
            [Level {
                span: PlanSpan::SevenDays,
                used_pct: 90,
                tone: Pace::Near,
            }]
        );

        // Half used, the five-hour window is ahead of its pace with one
        // hour of five gone; the weekly one, six days of seven gone, isn't.
        let tie = [claude(
            now,
            vec![
                window(PlanSpan::FiveHours, 50, now + 4 * HOUR),
                window(PlanSpan::SevenDays, 50, now + 24 * HOUR),
            ],
        )];
        assert_eq!(meters(&tie, now)[0].tone, Pace::Ahead);

        // Without a reset time the pace is unknown, so within.
        let unknown = PlanWindow {
            span: PlanSpan::FiveHours,
            used_pct: 40,
            resets_at_ms: None,
            group: None,
        };
        assert_eq!(Pace::of(&unknown, now), Pace::Within);
    }

    #[test]
    fn a_grouped_meter_picks_the_fullest_and_faster_paced_window_across_groups() {
        let now = 200 * HOUR;
        let grouped = |group: &str, span, used_pct, resets_at_ms| PlanWindow {
            span,
            used_pct,
            resets_at_ms,
            group: Some(group.to_owned()),
        };
        let agy = [HarnessUsage {
            harness: Harness::Agy,
            usage: PlanUsage {
                at_ms: now,
                windows: vec![
                    grouped(
                        "Gemini Models",
                        PlanSpan::FiveHours,
                        3,
                        Some(now + 3 * HOUR),
                    ),
                    grouped(
                        "Gemini Models",
                        PlanSpan::SevenDays,
                        71,
                        Some(now + 32 * HOUR),
                    ),
                    grouped("Claude and GPT models", PlanSpan::FiveHours, 0, None),
                    grouped("Claude and GPT models", PlanSpan::SevenDays, 0, None),
                ],
            },
            account: None,
        }];
        let shown = meters(&agy, now);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].harness, Harness::Agy);
        assert_eq!((shown[0].used_pct, shown[0].tone), (71, Pace::Within));
        assert_eq!(shown[0].windows.len(), 4);

        // A bar for each span: the fullest of its windows across groups.
        let levels: Vec<_> = (shown[0].levels.iter())
            .map(|l| (l.span, l.used_pct, l.tone))
            .collect();
        assert_eq!(
            levels,
            [
                (PlanSpan::FiveHours, 3, Pace::Within),
                (PlanSpan::SevenDays, 71, Pace::Within),
            ]
        );

        // Two groups tied on percentage and span: the one ahead of pace wins.
        let tie = [HarnessUsage {
            harness: Harness::Agy,
            usage: PlanUsage {
                at_ms: now,
                windows: vec![
                    grouped(
                        "Gemini Models",
                        PlanSpan::SevenDays,
                        50,
                        Some(now + 120 * HOUR),
                    ),
                    grouped(
                        "Claude and GPT models",
                        PlanSpan::SevenDays,
                        50,
                        Some(now + 24 * HOUR),
                    ),
                ],
            },
            account: None,
        }];
        assert_eq!(meters(&tie, now)[0].tone, Pace::Ahead);
    }

    #[test]
    fn a_window_without_a_reset_time_is_over_once_its_length_has_passed() {
        let at = 100 * HOUR;
        let unused = |span| PlanWindow {
            span,
            used_pct: 0,
            resets_at_ms: None,
            group: None,
        };
        let usage = [claude(
            at,
            vec![unused(PlanSpan::FiveHours), unused(PlanSpan::SevenDays)],
        )];
        assert_eq!(meters(&usage, at + 4 * HOUR)[0].windows.len(), 2);
        assert_eq!(next_reset(&usage, at), Some(at + 5 * HOUR));
        let later = meters(&usage, at + 5 * HOUR);
        assert_eq!(later[0].windows, [unused(PlanSpan::SevenDays)]);
        assert_eq!(later[0].at_ms, at);
        assert!(meters(&usage, at + 7 * 24 * HOUR).is_empty());
    }
}
