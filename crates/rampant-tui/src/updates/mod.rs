//! Rampant updating itself, in the TUI, as the desktop app's `updates/`:
//! the background check and download, the footer's item, the update sheet
//! ([`Sheet`]), Restart to update and What's new once a release first
//! runs. The work is `rampant_update`'s, as `rampant update` is the CLI's.
//!
//! [`Updates`] is a handle the views share ([`Env::updates`]); its work
//! runs on threads of its own, which wake the loop when they are done. Only
//! a release build checks on its own: [`FIRST_CHECK`] after launch, then
//! when the state says the next check is due ([`Updates::tick`]).
//!
//! Restart to update lets go of rampantd ([`Effect::Pause`]), installs the
//! download beside the installation, has the new build's `rampant ctl
//! upgrade` take rampantd over, and ends the TUI to start again from disk
//! ([`relaunch`]). [`relaunch`] also starts the TUI again by itself when
//! rampantd refuses it as older than itself.
//!
//! [`Env::updates`]: crate::views::Env::updates

pub mod relaunch;
mod sheet;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rampant_update::state::{CHECK_INTERVAL, FIRST_BACKOFF};
use rampant_update::{Download, Error, NotUpdatable, Offer, Progress, StateDir, Target, Updater};
use semver::Version;

pub use sheet::Sheet;

use crate::app::{App, Effect};
use crate::event::Waker;
use crate::status::Tone;
use crate::views::{Out, Ui};

/// Turns the automatic check off, as `updates.check: false` does.
pub const NO_CHECK_ENV: &str = "RAMPANT_NO_UPDATE_CHECK";

/// How long after launch the first automatic check waits.
pub const FIRST_CHECK: Duration = Duration::from_secs(30);

/// The wait after a background download fails, doubling up to
/// [`CHECK_INTERVAL`].
const DOWNLOAD_RETRY: Duration = Duration::from_secs(15 * 60);

/// Where an offer stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// No newer release known.
    #[default]
    Idle,
    /// Downloading the offer's archive.
    Downloading(Progress),
    /// Downloaded and verified: Restart to update installs it.
    Ready,
    /// Offered, but this installation doesn't update itself.
    Available,
    /// The download failed; it is tried again later.
    DownloadFailed(String),
    /// The download isn't what the signed manifest describes.
    VerifyFailed(String),
    /// Installing, handing rampantd over and starting the new build.
    Restarting,
    /// Restart to update failed. `swapped` when the new build is on disk
    /// already, so only starting Rampant again is left.
    RestartFailed { swapped: bool, message: String },
}

/// A check for a newer release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    Idle,
    /// `manual` once the user asked for it, so its outcome is told.
    Running { manual: bool },
    /// A check the user asked for failed: the sheet says why. `network`
    /// when the feed couldn't be reached.
    Failed { message: String, network: bool },
}

/// What the update sheet shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The offer, or the check looking for one; for a build that doesn't
    /// update itself, why.
    Update,
    /// The notes of the releases after `from` up to this build: every
    /// release when `None`.
    WhatsNew { from: Option<Version> },
}

/// Why Restart to update failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The new build is installed already.
    pub swapped: bool,
    /// The download didn't verify: it is gone, and only downloading it
    /// again helps.
    pub unverified: bool,
    pub message: String,
}

/// Installs `download`, if any, into the target and hands rampantd over to
/// the installed build. Runs on a thread of its own.
pub type Perform =
    Arc<dyn Fn(Option<&Download>, Option<&Target>) -> Result<(), Failure> + Send + Sync>;

/// What the controller works with: the running build and installation,
/// and how it installs. Tests give their own.
pub struct Setup {
    /// The running build's version, without build metadata.
    pub current: Version,
    /// A release build, which checks on its own and says What's new.
    pub release: bool,
    /// `None` where nothing can be checked: no version or platform.
    pub updater: Option<Updater>,
    pub state: Option<StateDir>,
    pub target: Result<Target, NotUpdatable>,
    /// Whether this runs from where an install put it, not out of a
    /// checkout, whose rampantd is rebuilt as often as it.
    pub installed: bool,
    pub perform: Perform,
    /// Whether the automatic check is on (`updates.check`,
    /// [`NO_CHECK_ENV`]); asked before each.
    pub checks_on: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Setup {
    /// This process's build and installation, its state in the channel's
    /// data folder `data_dir`.
    pub fn for_process(data_dir: &Path) -> Self {
        let updater = Updater::for_process(data_dir).ok();
        let current = rampant_update::version::parse_version(rampant_build::BUILD_ID)
            .unwrap_or_else(|| Version::new(0, 0, 0));
        let installer = updater.clone();
        Self {
            current,
            release: rampant_build::RELEASE,
            updater,
            state: Some(StateDir::new(data_dir)),
            target: Target::running(),
            installed: installed(),
            perform: Arc::new(move |download, target| {
                perform(installer.as_ref(), download, target)
            }),
            checks_on: Arc::new(checks_on),
        }
    }

    /// A build of `current` that checks nothing by itself and installs
    /// with `perform`, for tests.
    pub fn fake(current: Version, target: Result<Target, NotUpdatable>, perform: Perform) -> Self {
        Self {
            current,
            release: false,
            updater: None,
            state: None,
            target,
            installed: true,
            perform,
            checks_on: Arc::new(|| false),
        }
    }
}

/// Whether this process runs from where an install put it: an installed
/// tree, symlinks resolved. A Homebrew installation updates with `brew`.
fn installed() -> bool {
    rampant_core::executable()
        .and_then(rampant_core::os::canonicalize)
        .is_ok_and(|exe| (exe.parent()).is_some_and(|dir| dir.join(".rampant-channel").exists()))
}

/// Restart to update's work: install, and hand rampantd over. The TUI
/// then starts again as the new build.
fn perform(
    updater: Option<&Updater>,
    download: Option<&Download>,
    target: Option<&Target>,
) -> Result<(), Failure> {
    let failure = |e: Error| Failure {
        swapped: matches!(e, Error::AfterSwap(_)),
        unverified: matches!(e, Error::Verification(_)),
        message: e.to_string(),
    };
    if let (Some(updater), Some(download), Some(target)) = (updater, download, target) {
        let installed = updater
            .install(download, target, &AtomicBool::new(false))
            .map_err(failure)?;
        installed.handover(true).map_err(failure)?;
    }
    Ok(())
}

/// Whether the automatic check is on: `updates.check` in the config file,
/// unless [`NO_CHECK_ENV`] is set.
fn checks_on() -> bool {
    if std::env::var_os(NO_CHECK_ENV).is_some_and(|v| !v.is_empty()) {
        return false;
    }
    let (Some(path), Some(home)) = (rampant_config::path_from_process(), std::env::home_dir())
    else {
        return true;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return true;
    };
    let channel = rampant_core::channel::Channel::current()
        .map_or_else(|_| "stable".to_owned(), |c| c.as_str().to_owned());
    rampant_config::parse_with_fonts(&text, &channel, &home, &NoFonts)
        .config
        .is_none_or(|c| c.updates.check)
}

/// Fonts nobody asks about: only `updates.check` is read.
struct NoFonts;

impl rampant_config::Fonts for NoFonts {
    fn installed(&self) -> Option<Vec<String>> {
        None
    }

    fn monospaced(&self, _: &str) -> bool {
        false
    }
}

/// The footer's update item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub tone: Tone,
    /// What it says at length, in the sheet.
    pub tip: Option<String>,
}

#[derive(Default)]
struct Inner {
    setup: Option<Setup>,
    waker: Waker,
    phase: Phase,
    check: Check,
    offer: Option<Offer>,
    download: Option<Download>,
    /// The version put off with Later.
    seen: Option<Version>,
    /// A later build rampantd runs, installed since the TUI started.
    newer_installed: Option<String>,
    /// The version this build replaced, when it first runs after an update.
    updated_from: Option<Version>,
    /// The sheet to open.
    request: Option<Mode>,
    /// A message for the footer, and whether What's new has more.
    toast: Option<(String, bool)>,
    download_failures: u32,
    check_failures: u32,
    /// When the next automatic check is due.
    next_check: Option<Instant>,
    /// When a failed download is tried again.
    retry_download: Option<Instant>,
    /// Cancels the download under way; each download has its own.
    cancel: Arc<AtomicBool>,
    /// How Restart to update went, for the app to act on.
    finished: Option<Result<(), Failure>>,
    relaunch: relaunch::State,
}

/// Rampant's updates: a handle the views share. A handle that was never
/// [started](Self::start) checks nothing and offers nothing.
#[derive(Clone, Default)]
pub struct Updates(Arc<Mutex<Inner>>);

impl std::fmt::Debug for Updates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

impl Updates {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts the controller over `setup`: cleans up after an update, says
    /// What's new, and schedules the automatic check.
    pub fn start(&self, setup: Setup, waker: Waker) {
        if let Some(state) = &setup.state {
            rampant_update::cleanup(state);
        }
        let mut inner = self.lock();
        inner.seen = (setup.state.as_ref())
            .and_then(|s| s.load().seen_version)
            .and_then(|v| Version::parse(&v).ok());
        inner.setup = Some(setup);
        inner.waker = waker;
        launched(&mut inner);
        schedule(&mut inner, Some(FIRST_CHECK), Instant::now());
    }

    /// Starts the controller over `setup` with nothing scheduled, for tests.
    pub fn start_still(&self, setup: Setup) {
        let mut inner = self.lock();
        inner.setup = Some(setup);
    }

    /// Starts what is due at `now`: an automatic check, a download again.
    pub fn tick(&self, now: Instant) {
        let mut inner = self.lock();
        if inner.next_check.is_some_and(|at| at <= now) {
            inner.next_check = None;
            if automatic(&inner) && inner.check == Check::Idle {
                drop(inner);
                self.start_check(false);
                return;
            }
            schedule(&mut inner, Some(CHECK_INTERVAL), now);
        }
        if inner.retry_download.is_some_and(|at| at <= now) {
            inner.retry_download = None;
            if matches!(inner.phase, Phase::DownloadFailed(_)) && automatic(&inner) {
                drop(inner);
                self.start_download();
            }
        }
    }

    /// rampantd runs `id`, a later build installed since the TUI started,
    /// or not.
    pub fn set_newer_installed(&self, id: Option<String>) {
        let mut inner = self.lock();
        let installed = inner.setup.as_ref().is_some_and(|s| s.installed);
        inner.newer_installed = id.filter(|_| installed);
    }

    pub fn phase(&self) -> Phase {
        self.lock().phase.clone()
    }

    pub fn check_state(&self) -> Check {
        self.lock().check.clone()
    }

    pub fn offer(&self) -> Option<Offer> {
        self.lock().offer.clone()
    }

    pub fn newer_installed(&self) -> Option<String> {
        self.lock().newer_installed.clone()
    }

    /// The running build's version.
    pub fn current(&self) -> Version {
        (self.lock().setup.as_ref()).map_or_else(|| Version::new(0, 0, 0), |s| s.current.clone())
    }

    /// Why this installation doesn't update itself, if it doesn't.
    pub fn not_updatable(&self) -> Option<String> {
        match self.lock().setup.as_ref().map(|s| &s.target) {
            Some(Err(e)) => Some(e.to_string()),
            Some(Ok(_)) => None,
            None => Some("this TUI doesn't check for updates".to_owned()),
        }
    }

    /// Whether this is a build from a checkout, which never updates itself.
    pub fn source_build(&self) -> bool {
        source_build(&self.lock())
    }

    /// Whether the offer was put off with Later.
    pub fn seen(&self) -> bool {
        seen(&self.lock())
    }

    /// The release page of the offer.
    pub fn release_page(&self) -> Option<String> {
        let inner = self.lock();
        let updater = inner.setup.as_ref()?.updater.as_ref()?;
        Some(
            updater
                .feed
                .release_page(&inner.offer.as_ref()?.manifest.tag()),
        )
    }

    /// Where the full changelog is.
    pub fn changelog_page(&self) -> String {
        match self.lock().setup.as_ref().and_then(|s| s.updater.as_ref()) {
            Some(updater) => updater.feed.base().to_owned(),
            None => rampant_update::feed::DEFAULT_FEED.to_owned(),
        }
    }

    /// The sheet to open, once.
    pub fn take_request(&self) -> Option<Mode> {
        self.lock().request.take()
    }

    /// The message for the footer, once, and whether What's new has more.
    pub fn take_toast(&self) -> Option<(String, bool)> {
        self.lock().toast.take()
    }

    /// How Restart to update went, once it has.
    pub fn take_finished(&self) -> Option<Result<(), Failure>> {
        self.lock().finished.take()
    }

    /// The footer's item, if there is anything to say.
    pub fn item(&self) -> Option<Item> {
        item(&self.lock())
    }

    /// The footer's item as it shows: its tone and text.
    pub fn footer(&self) -> Option<(Tone, String)> {
        self.item().map(|i| (i.tone, i.label))
    }

    /// Check for Updates…: the sheet if an offer is known, else a check
    /// whose outcome is told; one under way is joined.
    pub fn check_for_updates(&self) {
        let mut inner = self.lock();
        if inner.offer.is_some() || inner.newer_installed.is_some() || source_build(&inner) {
            inner.request = Some(Mode::Update);
            if !source_build(&inner) {
                return;
            }
        }
        match &mut inner.check {
            Check::Running { manual } => *manual = true,
            _ => {
                drop(inner);
                self.start_check(true);
            }
        }
    }

    /// What's New: the notes since the build this one replaced, or of
    /// every release.
    pub fn whats_new(&self) {
        let mut inner = self.lock();
        inner.request = Some(Mode::WhatsNew {
            from: inner.updated_from.clone(),
        });
    }

    /// Later: an offer ready to install is put off, so the item stops
    /// asking.
    pub fn later(&self) {
        let mut inner = self.lock();
        if matches!(inner.check, Check::Failed { .. }) {
            inner.check = Check::Idle;
        }
        if matches!(inner.phase, Phase::Ready | Phase::Available)
            && let Some(version) = inner.offer.as_ref().map(|o| o.version().clone())
        {
            if let Some(state) = inner.setup.as_ref().and_then(|s| s.state.clone()) {
                let seen = version.to_string();
                std::thread::spawn(move || {
                    let _ = state.modify(|s| s.seen_version = Some(seen));
                });
            }
            inner.seen = Some(version);
        }
    }

    /// Retry in the sheet: the check or the download again.
    pub fn retry(&self) {
        let inner = self.lock();
        match (&inner.check, &inner.phase) {
            (Check::Failed { .. }, _) => {
                drop(inner);
                self.start_check(true);
            }
            (_, Phase::DownloadFailed(_) | Phase::VerifyFailed(_)) => {
                drop(inner);
                self.lock().download_failures = 0;
                self.start_download();
            }
            (_, Phase::RestartFailed { swapped: false, .. }) => {
                drop(inner);
                self.lock().phase = Phase::Ready;
            }
            _ => {}
        }
    }

    /// Whether Restart to update can be pressed now.
    pub fn can_restart(&self) -> bool {
        can_restart(&self.lock())
    }

    /// Restart to update: installs and hands rampantd over on a thread,
    /// [`Self::take_finished`] saying how it went. Returns whether it
    /// started; the caller lets go of rampantd first ([`Effect::Pause`]).
    pub fn restart(&self) -> bool {
        let mut inner = self.lock();
        if !can_restart(&inner) {
            return false;
        }
        let download = match &inner.newer_installed {
            Some(_) => None,
            None => inner.download.clone(),
        };
        inner.phase = Phase::Restarting;
        let Some(setup) = &inner.setup else {
            return false;
        };
        let perform = setup.perform.clone();
        let target = setup.target.clone().ok();
        drop(inner);
        let this = self.clone();
        std::thread::Builder::new()
            .name("rampant-tui-update".into())
            .spawn(move || {
                let done = perform(download.as_ref(), target.as_ref());
                let mut inner = this.lock();
                if let Err(failure) = &done {
                    inner.phase = if failure.unverified {
                        // The bad download is gone: Download again fetches
                        // it afresh.
                        inner.download = None;
                        Phase::VerifyFailed(failure.message.clone())
                    } else {
                        Phase::RestartFailed {
                            swapped: failure.swapped,
                            message: failure.message.clone(),
                        }
                    };
                }
                inner.finished = Some(done);
                inner.waker.wake();
            })
            .is_ok()
    }

    fn start_check(&self, manual: bool) {
        let mut inner = self.lock();
        let Some(updater) = inner.setup.as_ref().and_then(|s| s.updater.clone()) else {
            if manual {
                inner.check = Check::Failed {
                    message: "this build names no version to compare releases with".into(),
                    network: false,
                };
                if !source_build(&inner) {
                    inner.request = Some(Mode::Update);
                }
            }
            return;
        };
        inner.check = Check::Running { manual };
        drop(inner);
        let this = self.clone();
        std::thread::spawn(move || {
            let found = updater.check(&AtomicBool::new(false));
            this.checked(found, Instant::now());
        });
    }

    /// A check's outcome.
    pub fn checked(&self, found: rampant_update::Result<Option<Offer>>, now: Instant) {
        let mut inner = self.lock();
        let manual = matches!(inner.check, Check::Running { manual: true });
        inner.check = Check::Idle;
        let next = match &found {
            Ok(_) => {
                inner.check_failures = 0;
                CHECK_INTERVAL
            }
            Err(_) => {
                let wait = FIRST_BACKOFF
                    .saturating_mul(1 << inner.check_failures.min(16))
                    .min(CHECK_INTERVAL);
                inner.check_failures = inner.check_failures.saturating_add(1);
                wait
            }
        };
        let mut download = false;
        match found {
            Ok(Some(offer)) => {
                download = offered(&mut inner, offer);
                if manual && !source_build(&inner) {
                    inner.request = Some(Mode::Update);
                }
            }
            Ok(None) => {
                if manual && !source_build(&inner) && inner.offer.is_none() {
                    let current = inner.setup.as_ref().map(|s| s.current.clone());
                    if let Some(current) = current {
                        inner.toast =
                            Some((format!("Rampant {current} is the latest version"), false));
                    }
                }
            }
            Err(Error::Cancelled) => {}
            Err(e) => {
                if manual && !source_build(&inner) {
                    inner.check = Check::Failed {
                        network: matches!(e, Error::Network(_)),
                        message: e.to_string(),
                    };
                    inner.request = Some(Mode::Update);
                }
            }
        }
        schedule(&mut inner, Some(next), now);
        inner.waker.wake();
        drop(inner);
        if download {
            self.start_download();
        }
    }

    fn start_download(&self) {
        let mut inner = self.lock();
        let Some(offer) = inner.offer.clone() else {
            return;
        };
        // A download this one supersedes stops, and with it its hold on
        // the update lock.
        inner.cancel.store(true, Ordering::Relaxed);
        inner.cancel = Arc::new(AtomicBool::new(false));
        inner.phase = Phase::Downloading(Progress {
            done: 0,
            total: offer.asset.size,
        });
        let Some(updater) = inner.setup.as_ref().and_then(|s| s.updater.clone()) else {
            return;
        };
        let cancel = inner.cancel.clone();
        drop(inner);
        let this = self.clone();
        std::thread::spawn(move || {
            let mut last = None;
            let progress = this.clone();
            let downloaded = updater.download(
                &offer,
                &mut |p| {
                    // Only a whole percent more is worth drawing.
                    let pct = p.done.saturating_mul(100) / p.total.max(1);
                    if last != Some(pct) {
                        last = Some(pct);
                        progress.progressed(p);
                    }
                },
                &cancel,
            );
            this.downloaded(downloaded, Instant::now());
        });
    }

    pub fn progressed(&self, progress: Progress) {
        let mut inner = self.lock();
        if let Phase::Downloading(p) = &mut inner.phase
            && *p != progress
        {
            *p = progress;
            inner.waker.wake();
        }
    }

    /// A download's outcome. A failure to fetch it is tried again later;
    /// one that didn't verify waits for Retry.
    pub fn downloaded(&self, result: rampant_update::Result<Download>, now: Instant) {
        let mut inner = self.lock();
        if !matches!(inner.phase, Phase::Downloading(_)) {
            return;
        }
        match result {
            Ok(download) => {
                inner.download = Some(download);
                inner.download_failures = 0;
                inner.phase = Phase::Ready;
            }
            Err(Error::Cancelled) => inner.phase = Phase::Idle,
            Err(Error::Verification(e)) => inner.phase = Phase::VerifyFailed(e),
            Err(e) => {
                inner.phase = Phase::DownloadFailed(e.to_string());
                if automatic(&inner) {
                    let wait = DOWNLOAD_RETRY
                        .saturating_mul(1 << inner.download_failures.min(16))
                        .min(CHECK_INTERVAL);
                    inner.download_failures = inner.download_failures.saturating_add(1);
                    inner.retry_download = Some(now + wait);
                }
            }
        }
        inner.waker.wake();
    }

    /// Offers `offer` as a found release, its download not started, for
    /// tests and pictures.
    pub fn fake_offer(&self, offer: Offer) {
        let mut inner = self.lock();
        let updatable = inner.setup.as_ref().is_some_and(|s| s.target.is_ok());
        inner.phase = if updatable {
            Phase::Downloading(Progress {
                done: 0,
                total: offer.asset.size,
            })
        } else {
            Phase::Available
        };
        inner.offer = Some(offer);
        inner.download = None;
        inner.check = Check::Idle;
    }

    /// The phase as given, for tests and pictures.
    pub fn fake_phase(&self, phase: Phase) {
        self.lock().phase = phase;
    }

    /// As if this build first ran after an update from `from`.
    pub fn fake_updated_from(&self, from: Version) {
        let mut inner = self.lock();
        let current = inner.setup.as_ref().map(|s| s.current.clone());
        if let Some(current) = current {
            inner.toast = Some((format!("Updated to {current}"), true));
        }
        inner.updated_from = Some(from);
    }

    /// The state in a line, for the control socket and tests.
    pub fn describe(&self) -> String {
        let inner = self.lock();
        let phase = match &inner.phase {
            Phase::Idle => "idle".to_owned(),
            Phase::Downloading(p) => format!("downloading:{}:{}", p.done, p.total),
            Phase::Ready => "ready".into(),
            Phase::Available => "available".into(),
            Phase::DownloadFailed(_) => "download-failed".into(),
            Phase::VerifyFailed(_) => "verify-failed".into(),
            Phase::Restarting => "restarting".into(),
            Phase::RestartFailed { swapped, .. } => format!("restart-failed:{swapped}"),
        };
        let check = match &inner.check {
            Check::Idle => "idle",
            Check::Running { manual: false } => "auto",
            Check::Running { manual: true } => "manual",
            Check::Failed { .. } => "failed",
        };
        format!(
            "phase={phase} check={check} offer={} seen={}",
            inner
                .offer
                .as_ref()
                .map_or_else(|| "none".to_owned(), |o| o.version().to_string()),
            seen(&inner),
        )
    }
}

/// On launch: a release that first runs after an update says so; the
/// first release to run says nothing.
fn launched(inner: &mut Inner) {
    let Some(setup) = &inner.setup else {
        return;
    };
    let Some(state) = setup.state.clone().filter(|_| setup.release) else {
        return;
    };
    let current = setup.current.clone();
    let last = state
        .load()
        .last_seen_version
        .and_then(|v| Version::parse(&v).ok());
    if last.as_ref().is_some_and(|last| *last >= current) {
        return;
    }
    let seen = current.to_string();
    std::thread::spawn(move || {
        let _ = state.modify(|s| s.last_seen_version = Some(seen));
    });
    if let Some(last) = last {
        inner.updated_from = Some(last);
        inner.toast = Some((format!("Updated to {current}"), true));
    }
}

/// Whether this build checks and downloads on its own now: a release
/// whose updates are on and that can verify what it finds.
fn automatic(inner: &Inner) -> bool {
    inner.setup.as_ref().is_some_and(|s| {
        s.release
            && (s.updater.as_ref()).is_some_and(|u| u.trust.public_key.is_some())
            && (s.checks_on)()
    })
}

/// Schedules the next automatic check: after `at_least`, and not before the
/// state says it is due. A build without a release key never checks on its
/// own: no check could succeed.
fn schedule(inner: &mut Inner, at_least: Option<Duration>, now: Instant) {
    let Some(setup) = &inner.setup else {
        return;
    };
    let keyed = (setup.updater.as_ref()).is_some_and(|u| u.trust.public_key.is_some());
    if !setup.release || !keyed {
        return;
    }
    let due_in = (setup.state.as_ref())
        .and_then(|s| s.load().next_check_ms)
        .map_or(Duration::ZERO, |next| {
            Duration::from_millis(
                u64::try_from(next.saturating_sub(rampant_update::now_ms())).unwrap_or(0),
            )
        })
        .min(CHECK_INTERVAL);
    let wait = at_least.map_or(due_in, |least| least.max(due_in));
    // A release the last check found is offered without waiting for the
    // next one to be due.
    let wait = match (at_least, cached_offer(setup)) {
        (Some(least), true) => least,
        _ => wait,
    };
    inner.next_check = Some(now + wait);
}

/// Whether the manifest the last check kept offers a newer release.
fn cached_offer(setup: &Setup) -> bool {
    let (Some(state), Some(updater)) = (&setup.state, &setup.updater) else {
        return false;
    };
    (state.load().manifest)
        .and_then(|m| rampant_update::Manifest::parse(m.as_bytes()).ok())
        .is_some_and(|m| updater.current.is_replaced_by(&m.version, m.build_seq))
}

fn source_build(inner: &Inner) -> bool {
    matches!(
        inner.setup.as_ref().map(|s| &s.target),
        Some(Err(NotUpdatable::SourceBuild { .. }))
    )
}

fn seen(inner: &Inner) -> bool {
    (inner.offer.as_ref()).is_some_and(|o| inner.seen.as_ref() == Some(o.version()))
}

/// Whether Restart to update owns the offer: nothing else changes it then.
fn restart_owns(inner: &Inner) -> bool {
    matches!(
        inner.phase,
        Phase::Restarting | Phase::RestartFailed { swapped: true, .. }
    )
}

/// A release newer than this build was found. Returns whether to download
/// it: where this installation updates itself.
fn offered(inner: &mut Inner, offer: Offer) -> bool {
    if restart_owns(inner) {
        return false;
    }
    // The same release: its version and its archive. A release rebuilt
    // under the same version is another download.
    let same = inner
        .offer
        .as_ref()
        .is_some_and(|o| o.version() == offer.version() && o.asset.sha256 == offer.asset.sha256);
    inner.offer = Some(offer);
    if same && inner.phase != Phase::Idle {
        return false;
    }
    inner.download = None;
    inner.download_failures = 0;
    if inner.setup.as_ref().is_some_and(|s| s.target.is_ok()) {
        true
    } else {
        inner.phase = Phase::Available;
        false
    }
}

fn can_restart(inner: &Inner) -> bool {
    match &inner.phase {
        Phase::Restarting => false,
        _ if inner.newer_installed.is_some() => true,
        Phase::Ready => inner.download.is_some(),
        _ => false,
    }
}

/// How much of a download is done, 0 to 1.
pub fn share(p: Progress) -> f32 {
    if p.total == 0 {
        return 0.;
    }
    (p.done as f64 / p.total as f64).clamp(0., 1.) as f32
}

fn item(inner: &Inner) -> Option<Item> {
    let version = inner.offer.as_ref().map(|o| o.version().to_string());
    let item = |label: String, tone, tip: Option<String>| Item { label, tone, tip };
    if inner.phase == Phase::Restarting {
        return Some(item("Restarting…".into(), Tone::Busy, None));
    }
    if let Some(id) = &inner.newer_installed {
        let short: String = id.chars().take(12).collect();
        return Some(item(
            "New version ready · Restart".into(),
            Tone::Good,
            Some(format!("Rampant {short} is installed; restart into it")),
        ));
    }
    if source_build(inner) {
        return None;
    }
    let Some(version) = version else {
        return matches!(inner.check, Check::Running { manual: true })
            .then(|| item("Checking for updates…".into(), Tone::Plain, None));
    };
    let ready = if seen(inner) { Tone::Plain } else { Tone::Good };
    Some(match &inner.phase {
        Phase::Idle | Phase::Restarting => return None,
        Phase::Downloading(p) => item(
            format!("Downloading {version} · {}%", (share(*p) * 100.).floor()),
            Tone::Plain,
            Some(format!("Downloading Rampant {version} in the background")),
        ),
        Phase::Ready => item(
            format!("Update {version}"),
            ready,
            Some(format!("Rampant {version} is ready to install")),
        ),
        Phase::Available => item(
            format!("Update {version}"),
            ready,
            Some(format!("Rampant {version} is available")),
        ),
        Phase::DownloadFailed(_) => item(
            format!("Update {version} · download failed"),
            Tone::Busy,
            Some("The download failed; Rampant tries again on its own".into()),
        ),
        Phase::VerifyFailed(_) => item(
            format!("Update {version} · not verified"),
            Tone::Bad,
            Some("The download didn't pass verification and wasn't installed".into()),
        ),
        Phase::RestartFailed { swapped: true, .. } => item(
            format!("Update {version} · start Rampant again"),
            Tone::Good,
            Some(format!(
                "Rampant {version} is installed. Quit and start it again"
            )),
        ),
        Phase::RestartFailed { swapped: false, .. } => item(
            format!("Update {version} · not installed"),
            Tone::Bad,
            Some("Installing the update failed".into()),
        ),
    })
}

/// What the app does with the updates' news: opens the sheet asked for,
/// says what there is to say, and starts again as the new build once Restart
/// to update is done, or gets rampantd back if it failed. Called after each
/// batch of events and on each tick.
pub fn poll(app: &mut App, now: Instant, out: &mut Out) {
    let updates = app.env.updates.clone();
    let newer = app.sync.state().newer_installed().map(str::to_owned);
    if newer != updates.newer_installed() {
        updates.set_newer_installed(newer);
    }
    updates.tick(now);
    // The status bar's update part.
    let said = updates.footer().map(|(_, text)| text);
    if app.status.update != said {
        app.status.update = said;
        app.redraw();
    }
    if let Some(mode) = updates.take_request() {
        out.ui(Ui::Overlay(Box::new(Sheet::new(mode))));
    }
    if let Some((text, whats_new)) = updates.take_toast() {
        let text = if whats_new {
            let name = app.keymap.name_of(rampant_keymap::Cmd::WhatsNew);
            format!("{text} · {name} shows what changed")
        } else {
            text
        };
        out.message(Tone::Good, text);
    }
    match updates.take_finished() {
        Some(Ok(())) => out.ui(Ui::Relaunch),
        Some(Err(failure)) => {
            out.effect(Effect::Resume);
            out.message(
                Tone::Bad,
                format!("Restart to update failed: {}", failure.message),
            );
        }
        None => {}
    }
    relaunch::poll(app, out);
}

/// Restart to update, from the sheet or a key: lets go of rampantd and
/// starts the install.
pub fn restart(updates: &Updates, out: &mut Out) {
    if updates.can_restart() {
        out.effect(Effect::Pause);
        if !updates.restart() {
            out.effect(Effect::Resume);
        }
    }
}

#[cfg(test)]
mod tests;
