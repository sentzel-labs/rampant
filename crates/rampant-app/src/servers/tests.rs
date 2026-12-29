//! The setup modal and the registry it registers servers with. The state
//! machine's and the SSH runner's own tests are in `rampant-remote`.

use std::sync::{Arc, Mutex};

use super::*;
use crate::hosts::{HostId, HostRegistry, HostStatus, ServerId, ServerRecord};

fn base_preflight(dest: &str, installation: InstallationStatus) -> Preflight {
    Preflight {
        destination: dest.into(),
        channel: "stable".into(),
        account: "dev".into(),
        platform: Some("linux-x86_64".into()),
        remote_bin: None,
        installation,
        systemd_user: CheckResult::Ok,
        linger: CheckResult::Ok,
        git: CheckResult::Ok,
        versions: Versions {
            libc: "glibc 2.35".into(),
            python: "Python 3.10.12".into(),
            git: "git version 2.36.0".into(),
        },
        refused: None,
    }
}

struct FakeRunner {
    calls: Arc<Mutex<Vec<&'static str>>>,
    fail_step2: bool,
}

impl FakeRunner {
    fn new(fail_step2: bool) -> (Arc<Self>, Arc<Mutex<Vec<&'static str>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runner = Arc::new(Self {
            calls: calls.clone(),
            fail_step2,
        });
        (runner, calls)
    }
}

impl ServerRunner for FakeRunner {
    fn preflight(&self, target: &SetupTarget) -> Result<Preflight, SetupError> {
        self.calls.lock().unwrap().push("preflight");
        Ok(base_preflight(
            &target.destination,
            InstallationStatus::Missing,
        ))
    }

    fn copy_binaries(
        &self,
        target: &SetupTarget,
        _is_update: bool,
    ) -> Result<InstallReceipt, SetupError> {
        self.calls.lock().unwrap().push("copy_binaries");
        Ok(InstallReceipt {
            target: target.clone(),
            staging_dir: "/tmp/rampant-stage".into(),
            is_update: false,
        })
    }

    fn start_service(&self, _receipt: &InstallReceipt) -> Result<(), SetupError> {
        self.calls.lock().unwrap().push("start_service");
        if self.fail_step2 {
            Err(SetupError::new("systemd start failed"))
        } else {
            Ok(())
        }
    }

    fn verify_service(&self, receipt: &InstallReceipt) -> Result<VerifiedServer, SetupError> {
        self.calls.lock().unwrap().push("verify_service");
        Ok(VerifiedServer {
            destination: receipt.target.destination.clone(),
            channel: receipt.target.channel.clone(),
            store_id: "store-installed-123".into(),
            remote_bin: Some("/home/dev/.local/bin/rampant".into()),
            display_name: "build".into(),
            hostname: Some("build".into()),
        })
    }

    fn uninstall(&self, _target: &SetupTarget, _store_id: &str) -> Result<(), SetupError> {
        unreachable!("setup never uninstalls a registered server")
    }

    fn rollback(&self, _receipt: &InstallReceipt) -> Result<(), String> {
        self.calls.lock().unwrap().push("rollback");
        Ok(())
    }
}

#[gpui::test]
fn modal_runs_fake_runner_and_waits_for_done(cx: &mut gpui::TestAppContext) {
    let (runner, calls) = FakeRunner::new(false);
    let reg = cx.update(HostRegistry::init_offline);
    let completed = Arc::new(Mutex::new(None));
    let completed_sub = completed.clone();
    let (modal, cx) = cx.add_window_view(|window, cx| {
        let mut modal =
            ServerSetupModal::new("stable".into(), runner, Some(reg.clone()), window, cx);
        modal.offline_registration = true;
        modal
    });
    cx.update(|_, cx| {
        cx.subscribe(&modal, move |_, event: &SetupModalEvent, _| {
            if let SetupModalEvent::Completed(id) = event {
                *completed_sub.lock().unwrap() = Some(id.clone());
            }
        })
        .detach();
    });
    modal.update(cx, |m, cx| {
        m.dispatch(
            SetupEvent::Connect {
                destination: "dev@build".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    modal.read_with(cx, |m, _| {
        assert_eq!(m.phase().heading(), "Install Rampant on build?");
    });
    modal.update(cx, |m, cx| m.dispatch(SetupEvent::StartInstall, cx));
    cx.run_until_parked();
    modal.read_with(cx, |m, _| {
        assert!(m.phase().is_installed());
        assert_eq!(m.phase().heading(), "Rampant installed on build");
    });
    assert!(completed.lock().unwrap().is_none(), "must wait for Done");
    modal.update(cx, |m, cx| m.dispatch(SetupEvent::Done, cx));
    cx.run_until_parked();
    assert!(completed.lock().unwrap().is_some());
    assert_eq!(
        *calls.lock().unwrap(),
        vec![
            "preflight",
            "copy_binaries",
            "start_service",
            "verify_service"
        ]
    );
}

/// Lets a sheet with `reg` register `server` as one it just checked.
fn register(
    reg: &gpui::Entity<HostRegistry>,
    server: VerifiedServer,
    cx: &mut gpui::TestAppContext,
) {
    let (runner, _) = FakeRunner::new(false);
    let window = cx.add_window(|window, cx| {
        let mut modal =
            ServerSetupModal::new("stable".into(), runner, Some(reg.clone()), window, cx);
        modal.offline_registration = true;
        modal
    });
    window
        .update(cx, |m, _, cx| m.register_verified(server, cx))
        .unwrap();
    cx.run_until_parked();
}

fn verified(destination: &str, store_id: &str) -> VerifiedServer {
    VerifiedServer {
        destination: destination.into(),
        channel: "stable".into(),
        store_id: store_id.into(),
        remote_bin: None,
        display_name: "build".into(),
        hostname: Some("build".into()),
    }
}

#[gpui::test]
fn a_paired_server_that_answers_again_is_connected_to(cx: &mut gpui::TestAppContext) {
    use rampant_client::Event;

    let reg = cx.update(HostRegistry::init_offline);
    register(&reg, verified("dev@build", "store-1"), cx);
    let host = reg.read_with(cx, |r, _| {
        HostId::Remote(r.remotes().next().unwrap().0.clone())
    });
    let hub = reg.read_with(cx, |r, _| r.entry(&host).unwrap().hub().clone());
    hub.update(cx, |h, cx| {
        h.apply_events(vec![Event::ConnectFailed("the key changed".into())], cx)
    });
    let state = |cx: &mut gpui::TestAppContext| {
        reg.read_with(cx, |r, cx| {
            let entry = r.entry(&host).unwrap();
            (entry.status(cx), entry.offline_reason(cx))
        })
    };
    assert_eq!(
        state(cx),
        (HostStatus::Unavailable, Some("the key changed".into()))
    );
    register(&reg, verified("dev@build", "store-1"), cx);
    assert_eq!(state(cx).1, None, "it tries again");
    assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 1);
}

#[gpui::test]
fn two_accounts_on_a_server_have_names_of_their_own(cx: &mut gpui::TestAppContext) {
    let reg = cx.update(HostRegistry::init_offline);
    register(&reg, verified("dev@build", "store-1"), cx);
    register(&reg, verified("ssh://ops@build:2222", "store-2"), cx);
    let mut names = reg.read_with(cx, |r, _| {
        (r.remotes().map(|(_, e)| e.display_name().to_owned())).collect::<Vec<_>>()
    });
    names.sort();
    assert_eq!(names, ["build", "ops@build:2222"]);
}

#[gpui::test]
fn a_changed_identity_stops_the_forwarded_ports(cx: &mut gpui::TestAppContext) {
    use rampant_client::{Event, IdentityMismatch};

    let reg = cx.update(HostRegistry::init_offline);
    let id = ServerId::parse("srv").unwrap();
    let forwards = Arc::new(crate::remote_ports::tests::FakeForwards::default());
    let hub = reg.update(cx, |r, cx| {
        let record = ServerRecord::new(id.clone(), "build", "dev@build", "store", "stable");
        let handle = r.attach_remote_offline(record, cx).unwrap();
        r.set_forwards(&id, forwards.clone());
        handle.hub().clone()
    });
    let calls = || forwards.calls.lock().unwrap().clone();
    let mismatch = Event::IdentityChanged(IdentityMismatch::MissingStoreId);
    hub.update(cx, |h, cx| h.apply_events(vec![mismatch], cx));
    cx.run_until_parked();
    assert_eq!(calls(), ["suspend"]);
    // Only the right server's answer opens them again.
    reg.update(cx, |r, cx| r.reconnect_remote(&id, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(calls(), ["suspend"]);
    let welcome = crate::sync::state::tests::welcome(rampant_protocol::DaemonPhase::Ready {});
    hub.update(cx, |h, cx| h.apply_events(vec![welcome], cx));
    cx.run_until_parked();
    assert_eq!(calls()[..2], ["suspend", "resume"]);
}

#[gpui::test]
fn modal_rolls_back_failed_install_without_registering(cx: &mut gpui::TestAppContext) {
    let (runner, calls) = FakeRunner::new(true);
    let reg = cx.update(HostRegistry::init_offline);
    let (modal, cx) = cx.add_window_view(|window, cx| {
        ServerSetupModal::new("stable".into(), runner, Some(reg.clone()), window, cx)
    });
    modal.update(cx, |m, cx| {
        m.dispatch(
            SetupEvent::Connect {
                destination: "dev@build".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    modal.update(cx, |m, cx| m.dispatch(SetupEvent::StartInstall, cx));
    cx.run_until_parked();
    assert_eq!(reg.read_with(cx, |r, _| r.remote_count()), 0);
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["preflight", "copy_binaries", "start_service", "rollback"]
    );
}

#[gpui::test]
fn a_suggested_host_is_picked_by_key_or_typed_past(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        init(cx);
    });
    let (runner, _) = FakeRunner::new(false);
    let (modal, cx) = cx.add_window_view(|window, cx| {
        ServerSetupModal::new("stable".into(), runner, None, window, cx)
    });
    cx.run_until_parked();
    modal.update(cx, |m, cx| {
        m.ssh_hosts = ["build", "buildbox", "staging"].map(str::to_owned).into();
        cx.notify();
    });
    cx.simulate_input("bui");
    let suggested = |cx: &mut gpui::VisualTestContext| modal.read_with(cx, |m, cx| m.suggested(cx));
    assert_eq!(suggested(cx), ["build", "buildbox"]);

    // Past the last host the highlight is off again: the field's own text.
    cx.simulate_keystrokes("down down down");
    modal.read_with(cx, |m, _| assert_eq!(m.highlighted, None));
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    let connected = |cx: &mut gpui::VisualTestContext| {
        modal.read_with(cx, |m, cx| {
            let SetupPhase::ConfirmInstall { target, .. } = m.phase() else {
                panic!("expected ConfirmInstall, got {:?}", m.phase());
            };
            (
                target.destination.clone(),
                m.input.read(cx).text().to_owned(),
            )
        })
    };
    assert_eq!(
        connected(cx),
        ("buildbox".to_owned(), "buildbox".to_owned())
    );

    // Any other address can still be typed.
    cx.simulate_keystrokes("escape");
    modal.update(cx, |m, cx| m.input.update(cx, |e, cx| e.set_text("", cx)));
    cx.simulate_input("dev@example.com");
    assert!(suggested(cx).is_empty());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(connected(cx).0, "dev@example.com");
}

#[gpui::test]
fn enter_retries_a_failed_install(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        init(cx);
    });
    let (runner, _) = FakeRunner::new(true);
    let (modal, cx) = cx.add_window_view(|window, cx| {
        ServerSetupModal::new("stable".into(), runner, None, window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("dev@build");
    // Connect, then install.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    modal.read_with(cx, |m, _| {
        assert!(
            matches!(
                m.phase(),
                SetupPhase::Installing {
                    error: Some(_),
                    rolling_back: false,
                    ..
                }
            ),
            "{:?}",
            m.phase()
        );
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    modal.read_with(cx, |m, _| {
        assert!(
            matches!(m.phase(), SetupPhase::ConfirmInstall { .. }),
            "{:?}",
            m.phase()
        );
    });
}
