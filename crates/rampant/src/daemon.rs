//! Daemon lifecycle (`start`/`stop`/`restart`/`upgrade`/`status`/`crashes`)
//! and `rampantd` control-socket client helpers.

use std::io::{self, Write};
use std::process::{Child, ExitCode};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rampant_client::ctl::{self, Phase, Response};
use rampant_client::{Config, Incompatible, Replace, Upgrade};
use rampant_core::channel::ChannelPaths;
use rampant_core::daemon::{self, ALREADY_RUNNING};
use rampant_protocol::{ClientKind, Refusal};

const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often `tail --follow` asks for new lines.
const TAIL_POLL: Duration = Duration::from_millis(200);

pub(crate) fn request(paths: &ChannelPaths, request: ctl::Request) -> Result<Response> {
    respond(paths, ctl::request(paths, &request))
}

/// Sends a request that changes nothing on `session`, connecting it first
/// if it is `None` and keeping it for the next request if it answered,
/// failing on its `Error`.
pub(crate) fn ask(
    paths: &ChannelPaths,
    session: &mut Option<ctl::Session>,
    request: &ctl::Request,
) -> Result<Response> {
    let mut result = exchange(paths, session, request);
    // rampantd can drop a connection, as one exiting does: the request, which
    // changes nothing, goes again on a new one.
    if result.as_ref().is_err_and(gone) {
        result = exchange(paths, session, request);
    }
    respond(paths, result)
}

/// One request on `session`, connected first if it is `None`; the session
/// stays only if it answered.
fn exchange(
    paths: &ChannelPaths,
    session: &mut Option<ctl::Session>,
    request: &ctl::Request,
) -> io::Result<Response> {
    let mut connected = match session.take() {
        Some(connected) => connected,
        None => ctl::Session::connect(paths)?,
    };
    let response = connected.request(request)?;
    *session = Some(connected);
    Ok(response)
}

/// rampantd's response, or its `Error`, or why it couldn't answer.
pub(crate) fn respond(paths: &ChannelPaths, result: io::Result<Response>) -> Result<Response> {
    match result {
        Ok(Response::Error(e)) => bail!("{e}"),
        Ok(response) => Ok(response),
        Err(e) if not_running(&e) => bail!("rampantd is not running on channel {}", paths.channel),
        Err(e) => Err(e).context("cannot reach rampantd"),
    }
}

/// Prints the current run's lines from `from` on, raw; with `follow`,
/// until that run has ended and every line is out, even if the session
/// goes on in another.
pub(crate) fn tail(
    paths: &ChannelPaths,
    session: &str,
    follow: bool,
    mut from: u64,
) -> Result<ExitCode> {
    let mut stdout = io::stdout().lock();
    let mut conn = None;
    let mut run = None;
    loop {
        let request = ctl::Request::Tail {
            session_id: session.to_owned(),
            from_offset: from,
            run_id: run.clone(),
        };
        let Response::Tail(tail) = ask(paths, &mut conn, &request)? else {
            bail!("unexpected response");
        };
        // In offset order, a skipped line's note where it would be.
        let mut skipped = tail.skipped.iter().peekable();
        for line in &tail.lines {
            while let Some(s) = skipped.next_if(|s| s.offset < line.offset) {
                stdout.flush()?;
                eprintln!("rampant: skipped a {}-byte line at {}", s.len, s.offset);
            }
            stdout.write_all(&line.bytes)?;
        }
        stdout.flush()?;
        for s in skipped {
            eprintln!("rampant: skipped a {}-byte line at {}", s.len, s.offset);
        }
        let more = tail.next_offset > from;
        from = tail.next_offset;
        run = Some(tail.run_id.clone());
        if let Some(ended) = &tail.ended {
            eprintln!("rampant: run {} ended: {ended:?}", tail.run_id);
            return Ok(ExitCode::SUCCESS);
        }
        if !follow {
            return Ok(ExitCode::SUCCESS);
        }
        if !more {
            std::thread::sleep(TAIL_POLL);
        }
    }
}

/// The running rampantd's status, or `None` if none answers.
pub(crate) fn status(paths: &ChannelPaths) -> Result<Option<ctl::Status>> {
    match probe(paths)? {
        Probe::Running(status) => Ok(Some(*status)),
        Probe::NotRunning => Ok(None),
        Probe::OtherProtocol(e) => Err(e).context("cannot reach rampantd"),
    }
}

/// Prints each outbox row, a page at a time.
pub(crate) fn print_outbox(paths: &ChannelPaths) -> Result<()> {
    let mut session = ctl::Session::connect(paths).context("cannot reach rampantd")?;
    let mut after = 0;
    loop {
        let request = ctl::Request::Outbox {
            after,
            limit: ctl::OUTBOX_PAGE,
        };
        let page = match session.request(&request).context("cannot reach rampantd")? {
            Response::Outbox(page) => page,
            other => bail!(crate::unexpected("response", other)),
        };
        for entry in &page.entries {
            print!("{}", entry.to_line());
        }
        match page.next {
            Some(next) => after = next,
            None => return Ok(()),
        }
    }
}

/// What answers on the channel's socket.
enum Probe {
    Running(Box<ctl::Status>),
    NotRunning,
    /// A rampantd that refuses this build's protocol.
    OtherProtocol(io::Error),
}

fn probe(paths: &ChannelPaths) -> Result<Probe> {
    probe_result(ctl::request(paths, &ctl::Request::Status))
}

fn probe_result(result: io::Result<Response>) -> Result<Probe> {
    match result {
        Ok(Response::Status(status)) => Ok(Probe::Running(Box::new(status))),
        // The socket can still accept a status request after the worker
        // pool has closed. Start and stop still wait for the channel lock.
        Ok(Response::Error(message)) if message == "rampantd is shutting down" => {
            Ok(Probe::NotRunning)
        }
        Ok(other) => bail!(crate::unexpected("response", other)),
        Err(e) if gone(&e) => Ok(Probe::NotRunning),
        Err(e) if matches!(ctl::Refused::of(&e), Some(Refusal::Protocol { .. })) => {
            Ok(Probe::OtherProtocol(e))
        }
        Err(e) => Err(e).context("cannot reach rampantd"),
    }
}

/// This build as a client of rampantd.
pub(crate) fn config(paths: &ChannelPaths) -> Config {
    Config {
        channel: paths.channel.to_string(),
        kind: ClientKind::Ctl,
        build_id: rampant_build::BUILD_ID.to_owned(),
        build_seq: rampant_build::BUILD_SEQ,
    }
}

/// The error for a reply of a kind the request can't produce.
pub(crate) fn unexpected(what: &str, got: impl std::fmt::Debug) -> anyhow::Error {
    anyhow::anyhow!("unexpected {what} {got:?}")
}

/// Handles the connection events every command treats alike: reports a
/// failed connection attempt and fails when rampantd won't serve this build.
pub(crate) fn connection_event(event: &rampant_client::Event) -> Result<()> {
    match event {
        rampant_client::Event::ConnectFailed(e) => eprintln!("rampant: cannot connect: {e}"),
        rampant_client::Event::State(rampant_client::ConnState::Incompatible(why)) => {
            bail!(incompatible(why))
        }
        _ => {}
    }
    Ok(())
}

/// Maps a failed fetch to an error naming what was fetched.
pub(crate) fn fetch_failed(what: &str, error: rampant_protocol::FetchError) -> anyhow::Error {
    use rampant_protocol::FetchError;
    match error {
        FetchError::Internal { message } => anyhow::anyhow!("{what} failed: {message}"),
        FetchError::Superseded {} => anyhow::anyhow!("{what} superseded"),
        other => anyhow::anyhow!("{what} failed: {other:?}"),
    }
}

/// Why rampantd won't serve this build, for an error.
pub(crate) fn incompatible(why: &Incompatible) -> String {
    match why {
        Incompatible::Refused(reason) => ctl::Refused(reason.clone()).to_string(),
        Incompatible::Protocol(protocol) => {
            format!("rampantd answered with protocol {protocol}, which this rampant doesn't speak")
        }
    }
}

/// Asks a rampantd that refuses this build's protocol to exit for it, as a
/// newer client replaces an older rampantd. Fails if rampantd refuses, being
/// newer.
fn replace_older(paths: &ChannelPaths) -> Result<()> {
    match rampant_client::shutdown_older(paths, &config(paths).hello()) {
        Ok(Upgrade::Welcomed | Upgrade::Asked) => Ok(()),
        Ok(Upgrade::Refused(reason)) => {
            bail!("rampantd refused to stop for this build: {reason:?}")
        }
        Err(e) if gone(&e) => Ok(()),
        Err(e) => Err(e).context("cannot reach rampantd"),
    }
}

/// Whether no rampantd listens on the channel's socket.
fn not_running(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// Whether no rampantd answers: none listens, or the one there dropped the
/// connection, as one that is exiting does. Only for requests that change
/// nothing or that waiting on the lock confirms.
fn gone(e: &io::Error) -> bool {
    not_running(e)
        || matches!(
            e.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::NotConnected
        )
}

/// Asks rampantd to stop and waits until it has released the channel's lock,
/// so a `start` right after finds the channel free. A rampantd that holds
/// the lock but doesn't answer yet is asked once it does.
///
/// A rampantd that refuses this build's protocol is asked once to exit for it
/// with `ShutdownForUpgrade`.
pub(crate) fn stop(paths: &ChannelPaths) -> Result<()> {
    let stopped = stop_with(paths, || std::thread::sleep(Duration::from_millis(20)))?;
    println!("{}", if stopped { "stopped" } else { "not running" });
    Ok(())
}

/// [`stop`]'s loop, calling `between_polls` before each poll after the
/// first. Returns whether a rampantd was there to stop.
fn stop_with(paths: &ChannelPaths, mut between_polls: impl FnMut()) -> Result<bool> {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut first = true;
    let mut asked = false;
    loop {
        let current = match probe(paths)? {
            Probe::Running(status) => Some(status),
            Probe::NotRunning => None,
            Probe::OtherProtocol(_) => {
                if !asked {
                    replace_older(paths)?;
                    asked = true;
                }
                first = false;
                None
            }
        };
        if current.is_none() && lock_free(paths)? {
            return Ok(!first);
        }
        first = false;
        if current.is_some_and(|s| !s.stopping) {
            match ctl::request(paths, &ctl::Request::Shutdown) {
                Ok(_) => {}
                Err(e) if gone(&e) => {}
                Err(e) => return Err(e).context("cannot reach rampantd"),
            }
        }
        if Instant::now() >= deadline {
            bail!("rampantd did not exit");
        }
        between_polls();
    }
}

/// Stops the rampantd that answers now, waits until it has let go of the
/// channel, and starts one as [`start`] does: under the LaunchAgent if one
/// is loaded. Only the rampantd first asked is stopped; one that took its
/// place meanwhile is the restart.
pub(crate) fn restart(paths: &ChannelPaths) -> Result<()> {
    let deadline = Instant::now() + START_TIMEOUT;
    let epoch = match probe(paths)? {
        Probe::Running(status) => Some(status.epoch),
        // `start` replaces one of another protocol.
        Probe::NotRunning | Probe::OtherProtocol(_) => None,
    };
    if let Some(epoch) = epoch {
        loop {
            // The old one is gone once the lock is free, or another
            // answers; it is asked until it says it is stopping.
            let asking = match probe(paths)? {
                Probe::Running(status) if status.epoch == epoch => !status.stopping,
                Probe::Running(_) | Probe::OtherProtocol(_) => break,
                Probe::NotRunning if lock_free(paths)? => break,
                Probe::NotRunning => false,
            };
            if asking {
                shutdown_epoch(paths, epoch)?;
            }
            if Instant::now() >= deadline {
                bail!("rampantd did not exit");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    start(paths)
}

/// Replaces a rampantd of an older build than this one, of this protocol or
/// another, with this build's, as an update's new CLI does: asks it to exit
/// (`ShutdownForUpgrade`), then starts this build's rampantd as [`start`] does
/// and waits until it serves ([`wait_serving`]). Shims keep running. With
/// `start_none`, also starts rampantd if none runs.
pub(crate) fn upgrade(paths: &ChannelPaths, start_none: bool) -> Result<()> {
    let ours = rampant_build::BUILD_ID;
    let old = match rampant_client::replace_older_build(paths, &config(paths).hello()) {
        Ok(Replace::Current {
            build_id,
            build_seq,
            phase,
        }) => {
            if build_seq > rampant_build::BUILD_SEQ {
                println!("rampantd runs {build_id}, newer than this build ({ours}); left running");
                return Ok(());
            }
            // A rampantd of this build that welcomed us must serve; one that
            // refused this build's protocol can't be this build.
            if phase.is_some() {
                wait_serving(paths)?;
            }
            println!("rampantd already runs {build_id}");
            return Ok(());
        }
        Ok(Replace::Asked { build_id }) => Some(build_id),
        Ok(Replace::Refused(reason)) => {
            bail!(
                "rampantd refused to stop for this build: {}",
                ctl::Refused(reason)
            )
        }
        Err(e) if gone(&e) && start_none => None,
        Err(e) if gone(&e) => {
            println!("not running");
            return Ok(());
        }
        Err(e) => return Err(e).context("cannot reach rampantd"),
    };
    start_with(paths, false)?;
    wait_serving(paths)?;
    let Probe::Running(status) = probe(paths)? else {
        bail!("rampantd stopped after starting");
    };
    match old {
        Some(old) => println!("replaced rampantd {old} with {ours} (pid {})", status.pid),
        None => println!("started rampantd {ours} (pid {})", status.pid),
    }
    Ok(())
}

/// Waits until the channel's rampantd is this build, by its build sequence,
/// and ready, for up to [`START_TIMEOUT`]. Fails at once for a rampantd of
/// another build or one that failed.
fn wait_serving(paths: &ChannelPaths) -> Result<()> {
    use rampant_protocol::{DaemonPhase, ServerMsg};
    let ours = rampant_build::BUILD_SEQ;
    let hello = config(paths).hello();
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        let waiting = match rampant_client::greet(paths, &hello) {
            Ok(ServerMsg::Welcome {
                build_id,
                build_seq,
                phase,
                ..
            }) => match phase {
                _ if build_seq != ours => bail!(
                    "the rampantd that runs is {build_id}, not this build ({}); \
                     is the LaunchAgent another installation's? See `rampant ctl launch-agent`",
                    rampant_build::BUILD_ID
                ),
                DaemonPhase::Ready {} => return Ok(()),
                DaemonPhase::Failed { errors } => {
                    bail!("rampantd {build_id} failed:\n  {}", errors.join("\n  "))
                }
                phase => format!("rampantd is {phase:?}"),
            },
            Ok(ServerMsg::Refused { reason }) => {
                format!("rampantd refused: {}", ctl::Refused(reason))
            }
            Ok(other) => format!("rampantd answered {other:?}"),
            Err(e) => e.to_string(),
        };
        if Instant::now() >= deadline {
            bail!("rampantd didn't become ready in {START_TIMEOUT:?}: {waiting}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Asks the rampantd of `epoch` to stop; one that answers for another epoch
/// stays.
fn shutdown_epoch(paths: &ChannelPaths, epoch: u64) -> Result<()> {
    match ctl::request(paths, &ctl::Request::ShutdownEpoch { epoch }) {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) => Ok(()),
        Err(e) => Err(e).context("cannot reach rampantd"),
    }
}

fn lock_free(paths: &ChannelPaths) -> Result<bool> {
    daemon::lock_free(paths).context("cannot check rampantd.lock")
}

/// Prints `rampant ctl crashes`.
pub(crate) fn crashes(paths: &ChannelPaths) -> Result<()> {
    let dir = paths.crashes_dir();
    let reports = rampant_core::crash::reports(&dir);
    if reports.is_empty() {
        println!("no panic reports in {}", dir.display());
    }
    for report in &reports {
        println!(
            "{}  {}  {}\n    {}",
            report.time,
            report.binary,
            report.first_line(),
            report.path.display()
        );
    }
    let home = std::env::home_dir().context("no home directory")?;
    let macos = rampant_core::crash::macos_reports(&home);
    if !macos.is_empty() {
        println!(
            "\nmacOS crash reports, all channels ({}):",
            home.join(rampant_core::crash::MACOS_REPORTS_DIR).display()
        );
    }
    for path in macos {
        println!("    {}", path.display());
    }
    Ok(())
}

/// Waits until a rampantd serving the channel has finished recovery, starting
/// one whenever nobody answers and the channel's lock is free: at first,
/// and again if the rampantd it was waiting for exits. A loaded LaunchAgent
/// starts it instead, asked again each [`KICK_AGAIN`] while nobody answers,
/// as launchd may not have seen a rampantd that just exited end. A rampantd that
/// refuses this build's protocol is asked once to exit for it, and
/// replaced.
pub(crate) fn start(paths: &ChannelPaths) -> Result<()> {
    start_with(paths, true)
}

/// [`start`], quietly.
pub(crate) fn ensure_started(paths: &ChannelPaths) -> Result<()> {
    start_with(paths, false)
}

/// [`start`], printing rampantd's status at the end if `report`.
fn start_with(paths: &ChannelPaths, report: bool) -> Result<()> {
    let deadline = Instant::now() + START_TIMEOUT;
    let log_path = paths.data_dir.join(daemon::LOG_FILE);
    let mut child: Option<Child> = None;
    let mut asked = false;
    // When the LaunchAgent was last asked to start rampantd.
    let mut kicked: Option<Instant> = None;
    loop {
        if let Some(rampantd) = &mut child
            && let Some(exit) = rampantd.try_wait()?
        {
            // Another rampantd holds the channel, starting or stopping.
            if exit.code() != Some(ALREADY_RUNNING) {
                bail!("rampantd exited with {exit}; see {}", log_path.display());
            }
            child = None;
        }
        // A stopping rampantd is about to let go of the channel.
        let current = match probe(paths)? {
            Probe::Running(status) => Some(*status).filter(|s| !s.stopping),
            Probe::NotRunning => None,
            Probe::OtherProtocol(e) => {
                // A rampantd this start spawned that refuses is no older build.
                if child.is_some() {
                    return Err(e).context("the rampantd started speaks another protocol");
                }
                // Nor is one the LaunchAgent started once the channel was
                // free: its plist names another build's rampantd.
                if kicked.is_some() {
                    return Err(e).context(
                        "the LaunchAgent's rampantd speaks another protocol; \
                         reinstall it with `rampant ctl launch-agent install`",
                    );
                }
                if !asked {
                    replace_older(paths)?;
                    asked = true;
                }
                if Instant::now() >= deadline {
                    return Err(e).context("the rampantd of another protocol did not stop");
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        match &current {
            Some(status) if recovered(status) => {
                if report {
                    // One the LaunchAgent started was asked for.
                    if kicked.is_none() && child.as_ref().is_none_or(|c| c.id() != status.pid) {
                        println!("already running");
                    }
                    print!("{}", status.to_lines());
                }
                return Ok(());
            }
            Some(_) => {}
            None if child.is_none()
                && kicked.is_none_or(|at| at.elapsed() >= KICK_AGAIN)
                && lock_free(paths)? =>
            {
                // A loaded LaunchAgent starts rampantd under launchd.
                if daemon::kickstart_launch_agent(paths)? {
                    kicked = Some(Instant::now());
                } else {
                    child = Some(daemon::spawn_rampantd(paths)?);
                }
            }
            None => {}
        }
        if Instant::now() >= deadline {
            bail!(
                "rampantd did not finish recovery on channel {}{}; see {}",
                paths.channel,
                blockers(current.as_ref()),
                log_path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// How long [`start`] waits on a LaunchAgent it asked to start rampantd
/// before asking again.
const KICK_AGAIN: Duration = Duration::from_secs(1);

/// rampantd has finished recovery. A blocked run holds up only its own session
/// and may stay blocked for good, so it doesn't keep `start` waiting; the
/// printed status lists it as a blocker.
fn recovered(status: &ctl::Status) -> bool {
    status.phase == Phase::Ready
}

/// What a rampantd that isn't ready reports as keeping its scheduler off, as
/// a suffix for an error.
fn blockers(status: Option<&ctl::Status>) -> String {
    match status {
        Some(status) if !status.blockers.is_empty() => {
            format!(":\n  {}", status.blockers.join("\n  "))
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use rampant_core::ipc::IpcListener;

    use rampant_core::channel::Channel;
    use rampant_core::daemon::DaemonLock;

    use super::*;

    #[test]
    fn a_closed_status_pool_is_like_a_closed_socket() {
        let error = |message: &str| probe_result(Ok(Response::Error(message.into())));
        assert!(matches!(
            error("rampantd is shutting down"),
            Ok(Probe::NotRunning)
        ));
        assert!(error("rampantd is busy; try again").is_err());
        assert!(error("rampantd cannot start a worker").is_err());
    }

    #[test]
    fn a_blocked_run_doesnt_hold_up_start() {
        let mut status = ctl::Status {
            pid: 1,
            channel: "test".into(),
            epoch: 1,
            store_id: String::new(),
            instance: None,
            protocol: 0,
            build_seq: 0,
            phase: Phase::Recovering,
            scheduler_enabled: false,
            build_id: None,
            blockers: vec!["recovering".into()],
            blocked_sessions: Vec::new(),
            stopping: false,
            keeping_awake: false,
            path: None,
            runs: Vec::new(),
            outbox: ctl::OutboxCounts::default(),
        };
        assert!(!recovered(&status));
        // Recovery done, one run blocked.
        status.phase = Phase::Ready;
        status.scheduler_enabled = true;
        status.blockers = vec!["run s/r is blocked".into()];
        status.blocked_sessions = vec!["s".into()];
        assert!(recovered(&status));
    }

    #[test]
    fn stop_waits_for_a_rampantd_that_holds_the_lock() {
        let home = tempfile::tempdir().unwrap();
        let mut paths = ChannelPaths::new(Channel::parse("test").unwrap(), home.path(), 0);
        paths.runtime_dir = home.path().join("run");
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::create_dir_all(&paths.runtime_dir).unwrap();
        // A rampantd that is exiting drops its listener before the lock.
        let mut lock = Some(DaemonLock::try_acquire(&paths.data_dir).unwrap().unwrap());
        let socket = paths.socket_path(daemon::SOCKET).unwrap();
        let listener = IpcListener::bind(&socket).unwrap();
        let mut exiting = Some(std::thread::spawn(move || drop(listener.accept())));
        let mut polls = 0;
        let stopped = stop_with(&paths, || {
            polls += 1;
            assert!(lock.is_some(), "stop polled on after the lock was free");
            if let Some(exiting) = exiting.take() {
                exiting.join().unwrap();
                #[cfg(unix)]
                std::fs::remove_file(&socket).unwrap();
            }
            // Released only after stop has seen it held twice.
            if polls == 2 {
                lock = None;
            }
        })
        .unwrap();
        assert!(stopped);
        assert_eq!(polls, 2);
    }
}
