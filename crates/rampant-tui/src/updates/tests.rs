use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

use crossterm::event::KeyCode;
use rampant_keymap::Cmd;
use rampant_update::{Asset, Build, Manifest};

use super::*;
use crate::settings::tests::{config, connected, key, run};

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn offer(version: &str) -> Offer {
    let asset = Asset {
        name: "rampant.tar.gz".into(),
        sha256: "0".repeat(64),
        size: 1000,
    };
    Offer {
        manifest: Manifest {
            schema: rampant_update::manifest::SCHEMA,
            date: "2027-01-25".into(),
            build_seq: u64::MAX,
            protocol: rampant_protocol::PROTOCOL,
            assets: BTreeMap::from([("fake".to_owned(), asset.clone())]),
            changelog: Asset {
                name: "CHANGELOG.md".into(),
                sha256: "0".repeat(64),
                size: 0,
            },
            version: v(version),
        },
        asset,
        changelog: format!("# Changelog\n\n## {version} - 2027-01-25\n\n- Fixed: the thing.\n"),
        current: Build {
            version: v("1.0.0"),
            build_seq: 0,
        },
    }
}

fn target() -> Target {
    #[cfg(target_os = "macos")]
    return Target::MacBundle {
        bundle: PathBuf::from("/Applications/Rampant.app"),
    };
    #[cfg(not(target_os = "macos"))]
    Target::LinuxTree {
        tree: PathBuf::from("/opt/rampant"),
        channel: "stable".into(),
        dest: PathBuf::from("/opt"),
        bin_dir: PathBuf::from("/usr/local/bin"),
        data_home: PathBuf::from("/home/u/.local/share"),
    }
}

/// Updates of an installed 1.0.0 whose install counts its runs and
/// succeeds as `ok` says.
fn updates(ok: bool) -> (Updates, Arc<AtomicUsize>) {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = runs.clone();
    let perform: Perform = Arc::new(move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        if ok {
            Ok(())
        } else {
            Err(Failure {
                swapped: false,
                unverified: false,
                message: "disk full".into(),
            })
        }
    });
    let u = Updates::default();
    u.start_still(Setup::fake(v("1.0.0"), Ok(target()), perform));
    (u, runs)
}

#[test]
fn the_item_follows_the_offer_from_download_to_ready() {
    let (u, _) = updates(true);
    assert_eq!(u.item(), None);
    u.fake_offer(offer("1.1.0"));
    assert_eq!(u.footer().unwrap().1, "Downloading 1.1.0 · 0%");
    u.progressed(Progress {
        done: 500,
        total: 1000,
    });
    assert_eq!(u.footer().unwrap().1, "Downloading 1.1.0 · 50%");
    u.downloaded(
        Ok(Download {
            offer: offer("1.1.0"),
            archive: PathBuf::from("/tmp/a.tar.gz"),
        }),
        Instant::now(),
    );
    assert_eq!(u.phase(), Phase::Ready);
    assert_eq!(u.footer(), Some((Tone::Good, "Update 1.1.0".into())));
    assert!(u.can_restart());
    u.later();
    assert!(u.seen());
    assert_eq!(u.footer(), Some((Tone::Plain, "Update 1.1.0".into())));
}

#[test]
fn a_build_that_doesnt_update_itself_says_why() {
    let u = Updates::default();
    let perform: Perform = Arc::new(|_, _| Ok(()));
    u.start_still(Setup::fake(
        v("1.0.0"),
        Err(NotUpdatable::UnknownLayout {
            path: PathBuf::from("/x"),
            reason: "read-only".into(),
        }),
        perform,
    ));
    u.fake_offer(offer("1.1.0"));
    assert_eq!(u.phase(), Phase::Available);
    assert!(!u.can_restart());
    assert!(u.not_updatable().unwrap().contains("read-only"));
}

#[test]
fn a_manual_check_without_an_updater_opens_the_sheet_saying_so() {
    let (u, _) = updates(true);
    u.check_for_updates();
    assert!(matches!(u.check_state(), Check::Failed { .. }));
    assert_eq!(u.take_request(), Some(Mode::Update));
}

#[test]
fn the_sheet_shows_the_offer_and_restart_hands_over_then_relaunches() {
    let mut app = connected(config(Vec::new()));
    let (u, runs) = updates(true);
    app.env.updates = u.clone();
    u.fake_offer(offer("1.1.0"));
    u.downloaded(
        Ok(Download {
            offer: offer("1.1.0"),
            archive: PathBuf::from("/tmp/a.tar.gz"),
        }),
        Instant::now(),
    );
    run(&mut app, Cmd::CheckForUpdates);
    // The sheet opens once the app hears of the request.
    app.update(crate::event::Event::Tick, Instant::now());
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains("Rampant 1.1.0"), "{text}");
    assert!(text.contains("25 January 2027"), "{text}");
    assert!(text.contains("restart to update"), "{text}");
    assert!(text.contains("Update 1.1.0"), "the footer: {text}");
    let effects = key(&mut app, KeyCode::Enter);
    assert!(effects.contains(&Effect::Pause), "{effects:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.exit().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        app.update(crate::event::Event::Tick, Instant::now());
    }
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(app.exit(), Some(&crate::Exit::Relaunch));
}

#[test]
fn a_failed_restart_gets_rampantd_back_and_says_why() {
    let mut app = connected(config(Vec::new()));
    let (u, _) = updates(false);
    app.env.updates = u.clone();
    u.fake_offer(offer("1.1.0"));
    u.downloaded(
        Ok(Download {
            offer: offer("1.1.0"),
            archive: PathBuf::from("/tmp/a.tar.gz"),
        }),
        Instant::now(),
    );
    let mut out = Out::default();
    restart(&u, &mut out);
    assert_eq!(out.effects, [Effect::Pause]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut effects = Vec::new();
    while !effects.contains(&Effect::Resume) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        effects.extend(app.update(crate::event::Event::Tick, Instant::now()));
    }
    assert!(effects.contains(&Effect::Resume), "{effects:?}");
    assert!(matches!(
        u.phase(),
        Phase::RestartFailed { swapped: false, .. }
    ));
    assert_eq!(app.exit(), None);
    let said = app.messages.current().map(|m| m.text.clone()).unwrap();
    assert!(said.contains("disk full"), "{said}");
}

#[test]
fn whats_new_lists_the_releases_since_the_last_build() {
    let mut app = connected(config(Vec::new()));
    let (u, _) = updates(true);
    app.env.updates = u.clone();
    u.fake_updated_from(v("0.0.1"));
    app.update(crate::event::Event::Tick, Instant::now());
    let said = app.messages.current().map(|m| m.text.clone()).unwrap();
    assert!(said.starts_with("Updated to 1.0.0"), "{said}");
    run(&mut app, Cmd::WhatsNew);
    app.update(crate::event::Event::Tick, Instant::now());
    let text = crate::screen(&app, 120, 40);
    assert!(text.contains("What's new in Rampant 1.0.0"), "{text}");
    assert!(text.contains("Updated from 0.0.1"), "{text}");
}

#[test]
fn dates_read_as_words() {
    assert_eq!(sheet::long_date("2027-01-25"), "25 January 2027");
    assert_eq!(sheet::long_date("soon"), "soon");
}

#[test]
fn later_mutes_a_ready_update_until_a_newer_one() {
    let (u, _) = updates(true);
    let ready = |version: &str| {
        u.fake_offer(offer(version));
        u.downloaded(
            Ok(Download {
                offer: offer(version),
                archive: PathBuf::from("/tmp/a.tar.gz"),
            }),
            Instant::now(),
        );
    };
    ready("1.1.0");
    u.later();
    assert_eq!(u.footer(), Some((Tone::Plain, "Update 1.1.0".into())));
    // The same version offered again stays put off.
    ready("1.1.0");
    assert_eq!(u.footer(), Some((Tone::Plain, "Update 1.1.0".into())));
    // A newer one asks again.
    ready("1.2.0");
    assert!(!u.seen());
    assert_eq!(u.footer(), Some((Tone::Good, "Update 1.2.0".into())));
}
