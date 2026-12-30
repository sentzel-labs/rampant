use rampant_model::{ApprovalMode, Harness};
use rampant_protocol::{
    Action, LaunchAgent, LaunchRequestId, ProjectId, RepoPairing, TransferAction,
    TransferDirection, TransferFileEntry, TransferId, TransferManifest, TransferMode,
    TransferPreview, TransferPreviewToken, TransferRecord, TransferState, WorktreeRef,
};

use super::machine::{
    ActionPurpose, BringBackContext, BringBackEvent, BringBackMachine, BringBackState, Effect,
    LocalGitProject, SeedContext, SeedEvent, SeedMachine, SeedState, TransferFailure,
    UseCurrentFilesContext, UseCurrentFilesEvent, UseCurrentFilesMachine, UseCurrentFilesState,
};
use super::origin::TransferOrigin;
use crate::hosts::{HostId, ServerId};

fn sid() -> ServerId {
    ServerId::parse("srv-build").unwrap()
}

fn sample_token(head: &str, mode: TransferMode) -> TransferPreviewToken {
    TransferPreviewToken {
        worktree_top: "/mac/ledger".to_owned(),
        head: head.to_owned(),
        index_tree: "idx111".to_owned(),
        work_tree: "wt222".to_owned(),
        mode,
        object_format: "sha1".to_owned(),
    }
}

fn sample_preview(head: &str, mode: TransferMode, total_bytes: u64) -> TransferPreview {
    TransferPreview {
        token: sample_token(head, mode),
        files: vec![
            TransferFileEntry {
                path: "src/lib.rs".to_owned(),
                status: 'M',
                size_bytes: 120,
                untracked: false,
                sensitive: false,
            },
            TransferFileEntry {
                path: ".env.local".to_owned(),
                status: '?',
                size_bytes: 40,
                untracked: true,
                sensitive: true,
            },
        ],
        omitted_files: 0,
        total_bytes,
        tracked_changes: 1,
        deletions: 0,
        untracked_count: 1,
        ignored_count: 2,
        sensitive_paths: vec![".env.local".to_owned()],
        committed: None,
        unpushed: 0,
    }
}

fn sample_manifest(id: &str, tip: &str, source_head: &str, bytes: u64) -> TransferManifest {
    TransferManifest {
        transfer_id: TransferId(id.to_owned()),
        ref_name: format!("refs/rampant/outgoing/{id}"),
        tip_oid: tip.to_owned(),
        source_head: source_head.to_owned(),
        tree_oid: "tree0000".to_owned(),
        is_wip: false,
        object_format: "sha1".to_owned(),
        prerequisites: Vec::new(),
        is_seed: true,
        bundle_bytes: bytes,
        bundle_sha256: "a".repeat(64),
        origin: None,
    }
}

fn sample_record(id: &str, project: &str, wt_path: Option<&str>) -> TransferRecord {
    TransferRecord {
        transfer_id: TransferId(id.to_owned()),
        direction: TransferDirection::Return {},
        state: TransferState::Completed {},
        project_id: ProjectId(project.to_owned()),
        pairing_id: None,
        branch: Some("fix-review".to_owned()),
        worktree_path: wt_path.map(str::to_owned),
        departure_transfer_id: None,
        departure_tip: Some("dep12345".to_owned()),
        source_head: Some("head1111".to_owned()),
        transport_tip: Some("tip2222".to_owned()),
        result_head: Some("res3333".to_owned()),
        is_wip: false,
        object_format: "sha1".to_owned(),
        expected_sha256: None,
        expected_bytes: 100,
        received_bytes: 100,
        ref_name: None,
        setup_step: None,
        launch_request_id: None,
        error_code: None,
        error: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

fn seed_ctx() -> SeedContext {
    SeedContext {
        server_id: sid(),
        host_name: "build".to_owned(),
        dest_store_id: "store-remote".to_owned(),
        dest_channel: "stable".to_owned(),
        source_store_id: "store-local".to_owned(),
        local_projects: vec![
            LocalGitProject {
                project: ProjectId("p-a".to_owned()),
                name: "ledger".to_owned(),
                main_root: "/Users/me/code/ledger".to_owned(),
                main_branch: Some("main".to_owned()),
            },
            LocalGitProject {
                project: ProjectId("p-b".to_owned()),
                name: "ledger".to_owned(),
                main_root: "/Users/me/work/ledger".to_owned(),
                main_branch: Some("main".to_owned()),
            },
        ],
        continuation: None,
    }
}

fn launch_ctx(origin_url: Option<&str>, prompt: &str) -> UseCurrentFilesContext {
    UseCurrentFilesContext {
        server_id: sid(),
        host_name: "build".to_owned(),
        dest_store_id: "store-remote".to_owned(),
        dest_channel: "stable".to_owned(),
        source_store_id: "store-local".to_owned(),
        local_project: ProjectId("p-local".to_owned()),
        local_project_name: "ledger".to_owned(),
        local_worktree: WorktreeRef {
            project: ProjectId("p-local".to_owned()),
            path: "/mac/ledger".to_owned(),
        },
        local_branch: Some("feat/csv".to_owned()),
        base: Some("main".to_owned()),
        origin_url: origin_url.map(str::to_owned),
        origin_session: None,
        prompt: prompt.to_owned(),
        attachments: Vec::new(),
        agent: LaunchAgent {
            harness: Harness::Claude,
            profile: None,
            model: None,
            effort: None,
            mode: None,
            approvals: Some(ApprovalMode::Ask),
            tier: None,
            confirm_tier: false,
        },
        again: None,
    }
}

fn return_ctx() -> BringBackContext {
    BringBackContext {
        server_id: sid(),
        host_name: "build".into(),
        dest_store_id: "store-remote".into(),
        dest_channel: "stable".into(),
        remote_project: ProjectId("r-proj".into()),
        remote_worktree: WorktreeRef {
            project: ProjectId("r-proj".into()),
            path: "/srv/ledger-csv".into(),
        },
        remote_branch: Some("feat/csv".into()),
        remote_agent_working: false,
        local_project: Some(ProjectId("l-proj".into())),
        local_project_name: "ledger".into(),
        local_projects: Vec::new(),
        origin: Some(TransferOrigin {
            transfer_id: TransferId("tr-dep".into()),
            departure_transfer_id: None,
            departure_tip: Some("dep-oid".into()),
            local_project: Some(ProjectId("l-proj".into())),
            local_branch: Some("main".into()),
            local_head_at_departure: Some("local-head-0".into()),
            return_transport_tip: None,
        }),
        base: Some("main".into()),
    }
}

/// Takes `m` to where changes can be brought back.
fn return_ready(m: &mut BringBackMachine) {
    let op_gen = m.op_gen;
    m.apply(BringBackEvent::PreviewReady {
        op_gen,
        result: Ok(sample_preview("h1", TransferMode::WorkingTree {}, 100)),
    });
    m.apply(BringBackEvent::LocalBranchesReady {
        op_gen,
        result: Ok(vec!["main".into()]),
    });
}

/// A seed with a project selected and its preview ready.
fn seed_confirming() -> SeedMachine {
    let mut m = SeedMachine::new(seed_ctx());
    m.apply(SeedEvent::SelectRepo {
        project: ProjectId("p-a".into()),
    });
    m.apply(SeedEvent::PreviewReady {
        op_gen: m.op_gen,
        result: Ok(sample_preview("h1", TransferMode::CommittedOnly {}, 0)),
    });
    m
}

/// A seed's destination, error and note.
fn dest(m: &SeedMachine) -> (&str, Option<&str>, Option<&str>) {
    match &m.state {
        SeedState::Confirming {
            dest_path,
            dest_error,
            dest_note,
            ..
        } => (dest_path, dest_error.as_deref(), dest_note.as_deref()),
        other => panic!("not confirming: {other:?}"),
    }
}

fn paired() -> RepoPairing {
    RepoPairing {
        pairing_id: "pair-1".into(),
        source_store_id: "store-local".into(),
        source_project_id: ProjectId("p-local".into()),
        dest_store_id: "store-remote".into(),
        dest_channel: "stable".into(),
        dest_project_id: ProjectId("r1".into()),
        dest_main_root: "/srv/r1".into(),
        dest_common_git_dir: None,
        origin_url: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

/// Takes `m` to where files can be sent.
fn preview_ready(m: &mut UseCurrentFilesMachine) {
    let op_gen = m.op_gen;
    m.apply(UseCurrentFilesEvent::PairingsLoaded {
        op_gen,
        result: Ok(vec![paired()]),
    });
    let op_gen = m.op_gen;
    m.apply(UseCurrentFilesEvent::PreviewReady {
        op_gen,
        result: Ok(sample_preview("h1", TransferMode::WorkingTree {}, 100)),
    });
    m.apply(UseCurrentFilesEvent::RemoteBranchesReady {
        op_gen,
        result: Ok(vec!["main".into()]),
    });
}

#[gpui::test]
fn transfer_sheet_escape_closes_without_reentry_panic(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let closed_c = closed.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::TransferSheet::new_seed(seed_ctx(), dir.path().to_path_buf(), window, cx)
    });
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &super::TransferSheetEvent, _| {
            if matches!(event, super::TransferSheetEvent::Close) {
                closed_c.set(true);
            }
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(closed.get());
}

#[gpui::test]
fn seed_sheet_fills_its_field_with_the_suggestion_until_edited(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::TransferSheet::new_seed(seed_ctx(), dir.path().to_path_buf(), window, cx)
    });
    // Enter takes the only project left, not one of several.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |sheet, cx| assert_eq!(sheet.primary_text(cx), ""));
    // A filter typed first must not count as an edited destination.
    cx.simulate_input("me/code");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let suggest = |cx: &mut gpui::VisualTestContext, root: &str| {
        view.update(cx, |sheet, cx| sheet.suggest_seed_root(root, cx));
        cx.run_until_parked();
        view.read_with(cx, |sheet, cx| sheet.primary_text(cx))
    };
    assert_eq!(suggest(cx, "/home/dev"), "/home/dev/ledger");
    // The field reporting the suggestion doesn't count as an edit either.
    assert_eq!(suggest(cx, "/srv/code"), "/srv/code/ledger");
    cx.simulate_input("-2");
    cx.run_until_parked();
    let edited = view.read_with(cx, |sheet, cx| sheet.primary_text(cx));
    assert_ne!(edited, "/srv/code/ledger");
    assert_eq!(suggest(cx, "/home/dev"), edited);
}

/// What a server couldn't answer while it was away is asked again once it is
/// back, with why the last try failed still there.
#[gpui::test]
fn a_sheet_goes_on_once_its_server_is_back(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let registry = cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
        crate::hosts::HostRegistry::init_offline(cx)
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let dir = dir.path().to_path_buf();
        super::TransferSheet::new_bring_back(return_ctx(), dir, window, cx)
    });
    let sheet = |cx: &mut gpui::VisualTestContext,
                 change: &mut dyn FnMut(&mut BringBackMachine)| {
        view.update(cx, |sheet, cx| sheet.with_bring_back(change, cx));
        cx.run_until_parked();
    };
    sheet(cx, &mut |m| {
        return_ready(m);
        m.apply(BringBackEvent::Confirm {
            transfer_id: TransferId("tr-1".into()),
        });
        let op_gen = m.op_gen;
        m.apply(BringBackEvent::Prepared {
            op_gen,
            result: Err(TransferFailure::Transport("lost".into())),
        });
        let op_gen = m.op_gen;
        m.apply(BringBackEvent::PreviewReady {
            op_gen,
            result: Err("lost".into()),
        });
    });
    let mut asked = 0;
    sheet(cx, &mut |m| asked = m.op_gen);
    let back = |cx: &mut gpui::VisualTestContext, id: &str| {
        let host = HostId::Remote(ServerId::parse(id).unwrap());
        registry.update(cx, |_, cx| {
            cx.emit(crate::hosts::HostChange::Reconnected {
                host,
                connection: 2,
            });
        });
        cx.run_until_parked();
    };
    back(cx, "another");
    sheet(cx, &mut |m| assert_eq!(m.op_gen, asked));
    back(cx, "srv-build");
    sheet(cx, &mut |m| {
        assert_eq!(m.op_gen, asked + 1);
        assert!(matches!(
            &m.state,
            BringBackState::Inspecting { error: Some(why), .. } if why == "lost"
        ));
    });
    // A preview that is there already isn't taken away.
    sheet(cx, &mut return_ready);
    back(cx, "srv-build");
    sheet(cx, &mut |m| assert_eq!(m.op_gen, asked + 1));

    let (mut m, _) = UseCurrentFilesMachine::new(launch_ctx(None, "Fix it"));
    preview_ready(&mut m);
    assert!(m.server_back().is_empty());
    let UseCurrentFilesState::Previewing { branch, .. } = &mut m.state else {
        panic!("{:?}", m.state);
    };
    branch.existing = super::machine::Load::Failed("lost".into());
    assert!(!m.can_send());
    assert!(matches!(
        m.server_back().as_slice(),
        [Effect::FetchRemoteBranches { .. }]
    ));
}

/// Files to use on a server that lacks their project say which one to copy.
#[gpui::test]
fn a_copy_for_current_files_starts_at_their_project(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let mut launch = launch_ctx(None, "Fix it");
    launch.local_project = ProjectId("p-b".into());
    let ctx = SeedContext {
        continuation: Some(Box::new(launch)),
        ..seed_ctx()
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::TransferSheet::new_seed(ctx, dir.path().to_path_buf(), window, cx)
    });
    view.update(cx, |sheet, cx| {
        sheet.with_seed(
            |m| {
                assert!(matches!(
                    &m.state,
                    SeedState::Confirming { repo, .. } if repo.project.0 == "p-b"
                ))
            },
            cx,
        )
    });
}

/// What is typed in the prompt goes on after what came from the chat, and
/// back to the chat when the sheet closes without sending.
#[gpui::test]
fn a_prompt_not_sent_goes_back_to_its_chat(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let registry = cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
        crate::hosts::HostRegistry::init_offline(cx)
    });
    let session: rampant_model::SessionId = "01JEB6Q8Z3M4N5P6Q7R8S9T007".parse().unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut ctx = launch_ctx(None, "Fix it");
        ctx.origin_session = Some(session);
        super::TransferSheet::new_use_current_files(ctx, dir.path().to_path_buf(), window, cx)
    });
    view.update(cx, |sheet, cx| {
        sheet.with_use_current_files(preview_ready, cx)
    });
    cx.run_until_parked();
    cx.simulate_input(" today");
    cx.simulate_click(gpui::point(gpui::px(2.), gpui::px(2.)), Default::default());
    cx.run_until_parked();
    let actions = registry.read_with(cx, |r, _| r.local().actions().clone());
    let kept = actions.read_with(cx, |a, _| a.draft(session).map(|d| d.text().to_owned()));
    assert_eq!(kept.as_deref(), Some("Fix it today"));
}

/// A copy that fails goes back to its form with the reason and the folder,
/// drops what it left on the server, and goes again as another transfer.
/// One the server has already only does the failed step again.
#[gpui::test]
fn a_failed_copy_can_be_tried_again_or_closed(cx: &mut gpui::TestAppContext) {
    let mut m = seed_confirming();
    m.apply(SeedEvent::SetDestPath("/srv/code/mine".into()));
    let start = |m: &mut SeedMachine, id: &str| {
        let op_gen = m.op_gen;
        m.apply(SeedEvent::PreviewReady {
            op_gen,
            result: Ok(sample_preview("h1", TransferMode::CommittedOnly {}, 0)),
        });
        m.apply(SeedEvent::Confirm {
            transfer_id: TransferId(id.into()),
        });
        let op_gen = m.op_gen;
        m.apply(SeedEvent::BundlePrepared {
            op_gen,
            result: Ok((
                Box::new(sample_record(id, "p-a", None)),
                sample_manifest(id, "tip1", "h1", 64),
            )),
        });
        let op_gen = m.op_gen;
        m.apply(SeedEvent::RemotePairingConfirmed {
            op_gen,
            result: Ok(paired()),
        });
    };
    start(&mut m, "tr-1");
    let op_gen = m.op_gen;
    let effects = m.apply(SeedEvent::StageBegan {
        op_gen,
        result: Err("There isn't enough space on build.".into()),
    });
    assert_eq!(dest(&m).0, "/srv/code/mine");
    assert!(matches!(
        &m.state,
        SeedState::Confirming { error: Some(e), .. } if e.contains("enough space")
    ));
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::ActRemote { action: Action::Transfer { action }, .. }
            if matches!(action.as_ref(), TransferAction::Cancel { transfer_id } if transfer_id.0 == "tr-1")
    )));

    start(&mut m, "tr-2");
    for step in 0..3 {
        let op_gen = m.op_gen;
        let record = Box::new(sample_record("tr-2", "p-remote", Some("/srv/code/mine")));
        m.apply(match step {
            0 => SeedEvent::StageBegan {
                op_gen,
                result: Ok(()),
            },
            1 => SeedEvent::UploadFinished {
                op_gen,
                result: Ok(()),
            },
            _ => SeedEvent::Imported {
                op_gen,
                result: Ok(record),
            },
        });
    }
    let op_gen = m.op_gen;
    m.apply(SeedEvent::Finalized {
        op_gen,
        result: Err("The copy didn't work.\nbusy".into()),
    });
    let effects = m.clone().apply(SeedEvent::Retry);
    assert!(matches!(
        effects.as_slice(),
        [Effect::ActRemote { purpose: ActionPurpose::Finalize, action: Action::Transfer { action }, .. }]
            if matches!(action.as_ref(), TransferAction::ReserveAndSetup { transfer_id, .. } if transfer_id.0 == "tr-2")
    ));

    // Without a field to type in, Esc still closes the sheet.
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::TransferSheet::new_seed(seed_ctx(), dir.path().to_path_buf(), window, cx)
    });
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let closed_c = closed.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &super::TransferSheetEvent, _| {
            if matches!(event, super::TransferSheetEvent::Close) {
                closed_c.set(true);
            }
        })
    });
    view.update(cx, |sheet, cx| sheet.with_seed(|seed| *seed = m, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(closed.get());
}

/// Why a try to send or bring back failed stays until something is typed:
/// the branch field being filled again as the sheet comes back is no edit.
#[gpui::test]
fn why_a_transfer_failed_stays_until_something_is_typed(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let ctx = launch_ctx(None, "Fix it");
        super::TransferSheet::new_use_current_files(ctx, dir.path().to_path_buf(), window, cx)
    });
    let sheet = |vcx: &mut gpui::VisualTestContext,
                 change: &dyn Fn(&mut UseCurrentFilesMachine)| {
        view.update(vcx, |sheet, cx| sheet.with_use_current_files(change, cx));
        vcx.run_until_parked();
    };
    sheet(vcx, &preview_ready);
    sheet(vcx, &|m| {
        m.apply(UseCurrentFilesEvent::Send {
            transfer_id: TransferId("tr-1".into()),
            request_id: LaunchRequestId(rampant_client::new_action_id()),
        });
        let op_gen = m.op_gen;
        m.apply(UseCurrentFilesEvent::CandidateCommitsReady {
            op_gen,
            candidates: Vec::new(),
        });
    });
    sheet(vcx, &|m| {
        let op_gen = m.op_gen;
        m.apply(UseCurrentFilesEvent::BundlePrepared {
            op_gen,
            result: Err(TransferFailure::Transport("the disk is full".into())),
        });
    });
    let why = |vcx: &mut gpui::VisualTestContext| {
        view.update(vcx, |sheet, cx| {
            let mut why = false;
            sheet.with_use_current_files(
                |m| match &m.state {
                    UseCurrentFilesState::Previewing { error, .. } => why = error.is_some(),
                    other => panic!("not back at the preview: {other:?}"),
                },
                cx,
            );
            why
        })
    };
    assert!(why(vcx));
    vcx.simulate_input("!");
    vcx.run_until_parked();
    assert!(!why(vcx));

    let (view, vcx) = cx.add_window_view(|window, cx| {
        let dir = dir.path().to_path_buf();
        super::TransferSheet::new_bring_back(return_ctx(), dir, window, cx)
    });
    let sheet = |vcx: &mut gpui::VisualTestContext, change: &dyn Fn(&mut BringBackMachine)| {
        view.update(vcx, |sheet, cx| sheet.with_bring_back(change, cx));
        vcx.run_until_parked();
    };
    sheet(vcx, &return_ready);
    sheet(vcx, &|m| {
        m.apply(BringBackEvent::Confirm {
            transfer_id: TransferId("tr-2".into()),
        });
    });
    sheet(vcx, &|m| {
        let op_gen = m.op_gen;
        m.apply(BringBackEvent::Prepared {
            op_gen,
            result: Err(TransferFailure::PreviewChanged("HEAD changed".into())),
        });
    });
    let why = |vcx: &mut gpui::VisualTestContext| {
        view.update(vcx, |sheet, cx| {
            let mut why = false;
            sheet.with_bring_back(
                |m| match &m.state {
                    BringBackState::Inspecting { error, .. } => why = error.is_some(),
                    other => panic!("not back at the preview: {other:?}"),
                },
                cx,
            );
            why
        })
    };
    assert!(why(vcx));
    vcx.simulate_input("x");
    vcx.run_until_parked();
    assert!(!why(vcx));
}

/// The sheet before sending files from a chat with nothing typed: a click
/// in the prompt's box types there, and Tab goes between the fields.
#[gpui::test]
fn use_current_files_sheet_takes_a_prompt(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        rampant_ui::theme::init(cx);
        rampant_editor::init(cx);
        super::sheet::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let ctx = launch_ctx(None, "");
        super::TransferSheet::new_use_current_files(ctx, dir.path().to_path_buf(), window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(1400.)));
    view.update(cx, |sheet, cx| {
        sheet.with_use_current_files(preview_ready, cx);
    });
    cx.run_until_parked();
    let fields = |cx: &mut gpui::VisualTestContext| {
        view.update(cx, |sheet, cx| {
            let (mut prompt, mut sendable) = (String::new(), false);
            sheet.with_use_current_files(
                |m| {
                    if let UseCurrentFilesState::Previewing { prompt: p, .. } = &m.state {
                        prompt = p.clone();
                    }
                    sendable = m.can_send();
                },
                cx,
            );
            (sheet.primary_text(cx), prompt, sendable)
        })
    };
    let (branch, prompt, sendable) = fields(cx);
    assert_eq!((prompt.as_str(), sendable), ("", false));

    // The prompt has the focus as the fields come, and says so.
    cx.simulate_input("Do");
    cx.run_until_parked();
    assert_eq!(fields(cx).1, "Do");
    cx.simulate_keystrokes("backspace backspace");

    // Near the box's edge, not on a line of text.
    let bounds = cx.debug_bounds("transfer-prompt").unwrap();
    let corner = bounds.bottom_right() - gpui::point(gpui::px(4.), gpui::px(4.));
    cx.simulate_click(corner, gpui::Modifiers::default());
    cx.simulate_input("Fix it");
    cx.run_until_parked();
    assert_eq!(fields(cx), (branch.clone(), "Fix it".to_owned(), true));

    // Enter breaks the line in the prompt only.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(fields(cx).1, "Fix it\n");
    cx.simulate_keystrokes("backspace");

    cx.simulate_keystrokes("tab");
    cx.simulate_input("x");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("!");
    cx.run_until_parked();
    let (other, prompt, _) = fields(cx);
    assert_eq!(prompt, "Fix it!");
    assert_eq!(other.replace('x', ""), branch.replace('x', ""));
    assert_ne!(other, branch);

    // In a window too low for all of it, the buttons are in view.
    let low = gpui::size(gpui::px(1000.), gpui::px(320.));
    cx.simulate_resize(low);
    cx.run_until_parked();
    let panel = cx.debug_bounds("sheet-panel").unwrap();
    let foot = cx.debug_bounds("transfer-foot").unwrap();
    assert!(panel.bottom() <= low.height, "{panel:?}");
    assert!(foot.bottom() <= panel.bottom(), "{foot:?} in {panel:?}");
    let prompt = cx.debug_bounds("transfer-prompt").unwrap();
    assert!(prompt.top() < foot.top(), "{prompt:?} above {foot:?}");
}
