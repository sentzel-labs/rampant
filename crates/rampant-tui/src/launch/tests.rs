//! The new agent flow in the app: a new agent tab's blank session gets
//! the launch sheet, the prompt written there starts the agent where the
//! sheet says, and the commands that carry a session on.

use crossterm::event::{KeyCode, KeyModifiers};
use rampant_keymap::Cmd;
use rampant_model::{PaneId, WindowId};
use rampant_protocol::layout::{LayoutAction, Placed};
use rampant_protocol::{
    Action, Created, FetchBody, FetchReq, PromptSummary, Rejection, RewindFiles, RewindPreview,
    SessionStatus, TimelinePos,
};

use super::{env_line, invalid_name, sentence, typed_pull};
use crate::testing::{project, session, sid, worktree};
use crate::worktree::Do;
use crate::worktree::tests::{Harness, at, done, rejected};

const BLANK: u8 = 9;

/// Alpha with its main checkout and a feature worktree, an agent at work
/// in it, and the blank session a new agent tab would get.
fn harness() -> Harness {
    let mut blank = session(BLANK, Some(("p1", "/alpha")), "", SessionStatus::New {});
    if let rampant_protocol::Row::Session(s) = &mut blank {
        s.title = None;
        s.unprompted = true;
    }
    Harness::of(vec![
        project("p1", "alpha"),
        worktree("p1", "/alpha", Some("main"), true),
        worktree("p1", "/a", Some("feature"), false),
        session(1, Some(("p1", "/a")), "fix the bug", SessionStatus::Idle {}),
        blank,
    ])
}

/// A new agent tab in alpha's main checkout, `form` on, its blank session
/// placed: the sheet is over it.
fn opened(h: &mut Harness, form: bool) {
    h.run(Do::NewAgent {
        worktree: at("/alpha"),
        form,
    });
    let (id, action) = h.sent(|a| matches!(a, Action::Layout(LayoutAction::Place { .. })));
    assert!(
        matches!(
            &action,
            Action::Layout(LayoutAction::Place {
                resource: rampant_protocol::layout::PlaceResource::Agent { cwd: None, .. },
                ..
            })
        ),
        "{action:?}"
    );
    h.ack(
        id,
        done(Some(Created::Placed {
            window: "01JEB6Q8Z3M4N5P6Q7R8S9T301".parse::<WindowId>().unwrap(),
            pane: "01JEB6Q8Z3M4N5P6Q7R8S9T401".parse::<PaneId>().unwrap(),
            resource: Placed::Agent {
                session: sid(BLANK),
            },
            row: None,
        })),
    );
}

#[test]
fn helpers_read_names_and_pulls_as_the_desktop_does() {
    assert!(invalid_name("a b") && invalid_name("x..y") && invalid_name(".hidden"));
    assert!(!invalid_name("fix/login"));
    assert_eq!(typed_pull("#12").map(|t| t.number), Some(12));
    let url = typed_pull("https://github.com/o/r/pull/7/files").unwrap();
    assert_eq!((url.number, url.repo.as_deref()), (7, Some("o/r")));
    assert_eq!(sentence("it failed"), "It failed.");
    assert_eq!(
        env_line(&[".env".into(), ".env.local".into(), "a/.env".into()]),
        ".env, .env.local and 1 more won't be copied to the new worktree."
    );
    assert_eq!(
        env_line(&[".env".into(), ".env.local".into()]),
        ".env and .env.local won't be copied to the new worktree."
    );
}

#[test]
fn a_new_agent_tab_gets_the_launch_sheet() {
    let mut h = harness();
    opened(&mut h, false);
    let screen = h.screen();
    assert!(screen.contains("New agent"), "{screen}");
    assert!(
        screen.contains("The agent works in the main checkout."),
        "{screen}"
    );
    assert!(screen.contains("Claude Code"), "{screen}");
}

#[test]
fn a_prompt_in_the_form_creates_a_worktree_and_the_agent_takes_the_tab() {
    let mut h = harness();
    opened(&mut h, true);
    let screen = h.screen();
    assert!(screen.contains("New worktree"), "{screen}");
    assert!(
        screen.contains("The agent works in a new worktree."),
        "{screen}"
    );
    // The form asks which `.env` files a new worktree goes without.
    h.reply(
        |r| matches!(r, FetchReq::MissingEnv { .. }),
        FetchBody::MissingEnv {
            files: vec![".env".into()],
        },
    );
    assert!(
        h.screen()
            .contains(".env won't be copied to the new worktree.")
    );

    h.typed("add a login page");
    h.enter();
    let (id, action) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    match action {
        Action::CreateWorktree {
            project,
            name,
            base,
            pr,
            prompt,
            agent,
            harness,
            ..
        } => {
            assert_eq!(project, at("/alpha").project);
            assert_eq!((name.as_str(), base, pr), ("", None, None));
            assert_eq!(prompt.as_deref(), Some("add a login page"));
            assert!(agent);
            assert_eq!(harness, rampant_model::Harness::Claude);
        }
        other => panic!("{other:?}"),
    }
    assert!(h.screen().contains("Naming the worktree…"));

    h.ack(
        id,
        done(Some(Created::Worktree {
            path: "/alpha-login".into(),
            session: Some(sid(10)),
            existing: false,
        })),
    );
    assert!(h.app.overlay.is_none(), "the sheet closes");
}

#[test]
fn a_failed_create_puts_the_prompt_back() {
    let mut h = harness();
    opened(&mut h, true);
    h.typed("try it");
    h.enter();
    let (id, _) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    h.ack(id, rejected(Rejection::WorktreeBusy {}));
    let screen = h.screen();
    assert!(h.app.overlay.is_some(), "the sheet stays");
    assert!(screen.contains("try it"), "{screen}");
    assert!(
        screen.contains("The worktree is busy being created or removed."),
        "{screen}"
    );
}

#[test]
fn the_form_refuses_a_bad_branch_name_and_an_empty_prompt() {
    let mut h = harness();
    opened(&mut h, true);
    h.enter();
    assert!(h.screen().contains("Write a prompt to start with."));
    h.key(KeyCode::Char('n'), KeyModifiers::ALT);
    h.typed("a..b");
    h.enter();
    h.typed("do it");
    h.enter();
    assert!(
        !h.acts
            .iter()
            .any(|(_, a)| matches!(a, Action::CreateWorktree { .. }))
    );
    assert!(h.screen().contains("a..b isn't a valid branch name."));
}

#[test]
fn a_name_and_base_go_with_the_create() {
    let mut h = harness();
    opened(&mut h, true);
    h.key(KeyCode::Char('n'), KeyModifiers::ALT);
    h.typed("login");
    h.key(KeyCode::Char('b'), KeyModifiers::ALT);
    h.typed("develop");
    h.enter();
    h.typed("go");
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    assert!(
        matches!(&action, Action::CreateWorktree { name, base: Some(base), .. }
            if name == "login" && base == "develop"),
        "{action:?}"
    );
}

#[test]
fn the_new_agent_key_turns_the_form_on_and_off() {
    let mut h = harness();
    opened(&mut h, false);
    h.command(Cmd::NewAgentTab);
    assert!(h.screen().contains("The agent works in a new worktree."));
    h.command(Cmd::NewAgentTab);
    assert!(h.screen().contains("The agent works in the main checkout."));
}

#[test]
fn choosing_an_agent_sets_the_blank_sessions_harness() {
    let mut h = harness();
    opened(&mut h, false);
    h.key(KeyCode::Char('a'), KeyModifiers::ALT);
    let screen = h.screen();
    assert!(screen.contains("Codex"), "{screen}");
    // Down to the next agent, and Enter.
    h.key(KeyCode::Down, KeyModifiers::NONE);
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::SetHarness { .. }));
    assert!(matches!(action, Action::SetHarness { session, .. } if session == sid(BLANK)));
}

#[test]
fn escape_with_nothing_written_lets_the_blank_tab_go() {
    let mut h = harness();
    opened(&mut h, false);
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    assert!(h.app.overlay.is_none());
}

#[test]
fn fork_from_the_keymap_waits_for_an_idle_agent() {
    let mut h = Harness::new(SessionStatus::Working {});
    let mut out = crate::views::Out::default();
    assert_eq!(
        super::moving::fork_blocked(&h.app, sid(1)),
        Some("Available when the agent is idle.")
    );
    super::moving::move_command(&mut h.app, sid(1), &mut out);
    let _ = h.app.apply(out);
}

#[test]
fn the_hand_over_menu_leaves_out_the_own_agent() {
    let h = Harness::new(SessionStatus::Idle {});
    let menu = super::moving::handover_menu(&h.app, sid(1)).unwrap();
    let labels = menu.labels();
    assert!(!labels.contains(&"Claude Code"), "{labels:?}");
    assert!(labels.contains(&"Codex"), "{labels:?}");
}

#[test]
fn the_move_picker_offers_a_new_worktree_and_sends_the_move() {
    let mut h = Harness::new(SessionStatus::Idle {});
    let mut out = crate::views::Out::default();
    super::moving::move_command(&mut h.app, sid(1), &mut out);
    let effects = h.app.apply(out);
    h.take(effects);
    h.reply(
        |r| matches!(r, FetchReq::MoveOptions { .. }),
        FetchBody::MoveOptions {
            options: rampant_protocol::MoveOptions {
                blocked: None,
                from: "feature".into(),
                from_path: "/a".into(),
                base: Some("main".into()),
                changed: 0,
                files: Vec::new(),
                changes_blocked: None,
                tasks: Vec::new(),
                waits: false,
            },
        },
    );
    let screen = h.screen();
    assert!(screen.contains("Move to"), "{screen}");
    assert!(screen.contains("main checkout"), "{screen}");
    h.typed("next");
    assert!(h.screen().contains("next from main"), "{}", h.screen());
    h.enter();
    let (_, action) = h.sent(|a| matches!(a, Action::MoveSession { .. }));
    assert!(matches!(
        &action,
        Action::MoveSession {
            to: rampant_protocol::MoveTarget::NewBranch { name, .. },
            with_changes: false,
            ..
        } if name == "next"
    ));
}

#[test]
fn rewind_previews_a_prompt_and_rewinds_to_it() {
    let mut h = Harness::new(SessionStatus::Idle {});
    h.run(Do::Rewind(sid(1)));
    let prompt = PromptSummary {
        id: serde_json::from_value(serde_json::json!("u:1")).unwrap(),
        pos: TimelinePos(1),
        text: "first prompt".into(),
        at_ms: 0,
        reply_ms: None,
        attachments: Vec::new(),
        rewindable: true,
    };
    h.reply(
        |r| matches!(r, FetchReq::SessionPrompts { .. }),
        FetchBody::SessionPrompts {
            prompts: vec![prompt],
        },
    );
    let screen = h.screen();
    assert!(
        screen.contains("Choose where the conversation ends."),
        "{screen}"
    );
    assert!(screen.contains("The conversation as it is"), "{screen}");
    h.key(KeyCode::Up, KeyModifiers::NONE);
    h.reply(
        |r| matches!(r, FetchReq::RewindPreview { .. }),
        FetchBody::RewindPreview {
            preview: RewindPreview {
                prompts: 1,
                refused: None,
                files: RewindFiles::Available {
                    paths: vec![('M', "src/a.rs".into())],
                    changed: 1,
                    commits_since: 0,
                    sharing: Vec::new(),
                },
                tasks: Vec::new(),
                context: false,
                joined_turn: false,
            },
        },
    );
    let screen = h.screen();
    assert!(
        screen.contains("This prompt and its reply go; the prompt returns to the composer."),
        "{screen}"
    );
    assert!(screen.contains("Also restore files"), "{screen}");
    h.key(KeyCode::Tab, KeyModifiers::NONE);
    h.enter();
    let (id, action) = h.sent(|a| matches!(a, Action::Rewind { .. }));
    assert!(
        matches!(action, Action::Rewind { files: true, .. }),
        "{action:?}"
    );
    h.ack(id, rejected(Rejection::NotFound {}));
    assert!(h.screen().contains("Not rewound:"));
    // Done, its toast offers to undo it, which ⌃Z past the views takes.
    h.enter();
    let (id, _) = h.sent(|a| matches!(a, Action::Rewind { .. }));
    h.ack(id, crate::worktree::tests::done(None));
    let toast = h.app.shell.toasts.current().cloned().expect("a toast");
    assert_eq!(toast.text, "Rewound to before “first prompt”");
    assert!(h.screen().contains("Rewound to before “first prompt”"));
    h.key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    let (_, action) = h.sent(|a| matches!(a, Action::UndoRewind { .. }));
    assert_eq!(
        action,
        Action::UndoRewind {
            session: sid(1),
            rewind: id
        }
    );
}

#[test]
fn current_files_start_the_agent_on_a_server_through_the_transfer_sheet() {
    use crate::remote::tests::{record, serve, server_rows};
    let mut h = harness();
    let mut out = crate::views::Out::default();
    let add = crate::remote::Request::Add(Box::new(record("build")));
    crate::remote::request(&mut h.app, add, std::time::Instant::now(), &mut out);
    h.app.apply(out);
    serve(&mut h.app, server_rows());
    opened(&mut h, false);
    h.key(KeyCode::Char('l'), KeyModifiers::ALT);
    let screen = h.screen();
    assert!(screen.contains("Use current files"), "{screen}");
    // Here, a new worktree, from a branch, the other worktree, then it.
    for _ in 0..4 {
        h.key(KeyCode::Down, KeyModifiers::NONE);
    }
    h.enter();
    let screen = h.screen();
    assert!(
        screen.contains("on this worktree's files: they go there first"),
        "{screen}"
    );
    h.typed("port the parser");
    h.enter();
    let ctx = h.app.ctx(true, std::time::Instant::now());
    let title = h.app.overlay.as_ref().map(|o| o.title(&ctx));
    assert_eq!(
        title.as_deref(),
        Some("Start an agent on build with these files")
    );
}

#[test]
fn a_new_worktrees_fields_wait_for_the_sheet_to_open_again() {
    let mut h = harness();
    opened(&mut h, true);
    h.key(KeyCode::Char('n'), KeyModifiers::ALT);
    h.typed("login-fix");
    h.key(KeyCode::Char('b'), KeyModifiers::ALT);
    h.typed("develop");
    h.enter();
    h.typed("go");
    // Put away with a prompt written, the blank tab stays.
    h.key(KeyCode::Esc, KeyModifiers::NONE);
    assert!(h.app.overlay.is_none());
    // The sheet that opens over it next starts where this one left off.
    let launching = crate::worktree::Launching {
        form: false,
        prompt: None,
        prefill: None,
    };
    let sheet = super::Launch::with(sid(BLANK), launching);
    assert_eq!(sheet.spot, super::Spot::New);
    assert_eq!(sheet.branch.text(), "login-fix");
    assert_eq!(sheet.base.text(), "develop");
    // Taken up, it is the new sheet's alone.
    assert_eq!(crate::kept::take_form(sid(BLANK)), None);
}

/// Starts an agent on a GitHub item of alpha as `action` says, its blank
/// session placed with the action's harness.
fn started_on_github(h: &mut Harness, pr: bool, action: rampant_model::config::GithubAction) {
    let item = rampant_protocol::GithubItem {
        pr,
        number: 7,
        url: format!(
            "https://github.com/o/r/{}/7",
            if pr { "pull" } else { "issues" }
        ),
        title: "Login fails".into(),
        author: "someone".into(),
        created_ms: 0,
        draft: false,
        checks: None,
        involves: None,
        new: false,
    };
    let start = crate::shell::Pick::StartOnGithub {
        project: rampant_protocol::ProjectId("p1".into()),
        prefill: Box::new(rampant_view::intent::Prefill::github(&item, &action)),
        seen: None,
    };
    h.ui(crate::views::Ui::Shell(start));
    let (id, action) = h.sent(|a| matches!(a, Action::Layout(LayoutAction::Place { .. })));
    assert!(
        matches!(
            &action,
            Action::Layout(LayoutAction::Place {
                resource: rampant_protocol::layout::PlaceResource::Agent {
                    harness: rampant_model::Harness::Codex,
                    last_picked: false,
                    ..
                },
                ..
            })
        ),
        "{action:?}"
    );
    h.ack(
        id,
        done(Some(Created::Placed {
            window: "01JEB6Q8Z3M4N5P6Q7R8S9T301".parse::<WindowId>().unwrap(),
            pane: "01JEB6Q8Z3M4N5P6Q7R8S9T401".parse::<PaneId>().unwrap(),
            resource: Placed::Agent {
                session: sid(BLANK),
            },
            row: None,
        })),
    );
}

fn github_action(main: bool, send: bool) -> rampant_model::config::GithubAction {
    rampant_model::config::GithubAction {
        name: "Fix".into(),
        prompt: "Fix {url}".into(),
        main,
        send,
        harness: Some(rampant_model::Harness::Codex),
        model: Some("gpt-5".into()),
        effort: None,
    }
}

#[test]
fn an_issue_sent_at_once_makes_a_worktree_for_it_with_the_actions_model() {
    let mut h = harness();
    started_on_github(&mut h, false, github_action(false, true));
    let (_, create) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    let Action::CreateWorktree {
        issue,
        issue_title,
        model,
        prompt,
        pr,
        ..
    } = create
    else {
        unreachable!()
    };
    assert_eq!(issue, Some(7));
    assert_eq!(issue_title.as_deref(), Some("Login fails"));
    assert_eq!(model.as_deref(), Some("gpt-5"));
    assert_eq!(
        prompt.as_deref(),
        Some("Fix https://github.com/o/r/issues/7")
    );
    assert_eq!(pr, None);
}

#[test]
fn a_pull_request_checks_it_out_and_waits_to_be_sent() {
    let mut h = harness();
    started_on_github(&mut h, true, github_action(false, false));
    h.sent(|a| matches!(a, Action::SetModel { model, picked: false, .. } if model == "gpt-5"));
    let screen = h.screen();
    assert!(screen.contains("#7"), "{screen}");
    assert!(
        !h.acts
            .iter()
            .any(|(_, a)| matches!(a, Action::CreateWorktree { .. })),
        "not sent"
    );
    h.enter();
    let (_, create) = h.sent(|a| matches!(a, Action::CreateWorktree { .. }));
    let Action::CreateWorktree { pr, issue, .. } = create else {
        unreachable!()
    };
    assert_eq!(pr.as_deref(), Some("https://github.com/o/r/pull/7"));
    assert_eq!(issue, None);
}

#[test]
fn in_the_main_checkout_the_prompt_goes_once_the_model_is_taken() {
    let mut h = harness();
    started_on_github(&mut h, true, github_action(true, true));
    let (id, _) = h.sent(|a| matches!(a, Action::SetModel { .. }));
    assert!(!h.acts.iter().any(|(_, a)| matches!(a, Action::Send { .. })));
    h.ack(id, done(None));
    h.sent(
        |a| matches!(a, Action::Send { text, .. } if text == "Fix https://github.com/o/r/pull/7"),
    );
}

/// [`harness`] where no agent can run: Claude and Codex aren't
/// installed, Pi isn't signed in, the others are turned off.
fn nothing_runs() -> Harness {
    use rampant_protocol::{Availability, HarnessRow, Row};
    let row = |harness, availability| HarnessRow {
        harness,
        availability,
        sign_in: String::new(),
    };
    let missing = || Availability::Missing {
        path: "/usr/bin".into(),
    };
    let off = || Availability::Unavailable {
        reason: "turned off".into(),
    };
    let mut daemon = crate::testing::daemon_row();
    if let Row::Daemon(d) = &mut daemon {
        d.harnesses = vec![
            row(rampant_model::Harness::Claude, missing()),
            row(rampant_model::Harness::Codex, missing()),
            row(rampant_model::Harness::Pi, Availability::SignedOut {}),
            row(rampant_model::Harness::Agy, off()),
            row(rampant_model::Harness::OpenCode, off()),
        ];
    }
    let mut blank = session(BLANK, Some(("p1", "/alpha")), "", SessionStatus::New {});
    if let rampant_protocol::Row::Session(s) = &mut blank {
        s.title = None;
        s.unprompted = true;
    }
    Harness::of(vec![
        daemon,
        project("p1", "alpha"),
        worktree("p1", "/alpha", Some("main"), true),
        blank,
    ])
}

#[test]
fn with_no_agent_to_run_the_sheet_lists_each_with_its_step() {
    let mut h = nothing_runs();
    opened(&mut h, false);
    let screen = h.screen();
    for want in [
        "Choose an agent to set up",
        "› Claude Code · install",
        "Codex · install",
        "Pi · sign in",
        "OpenCode · turned off",
        "alt-r check again",
    ] {
        assert!(screen.contains(want), "{want}:\n{screen}");
    }
    h.key(KeyCode::Char('r'), KeyModifiers::ALT);
    h.sent(|a| matches!(a, Action::RecheckHarnesses {}));
}

#[test]
fn what_is_typed_before_the_tab_is_there_goes_to_its_sheet() {
    let mut h = harness();
    h.run(Do::NewAgent {
        worktree: at("/alpha"),
        form: false,
    });
    let (id, _) = h.sent(|a| matches!(a, Action::Layout(LayoutAction::Place { .. })));
    // A `q` typed ahead doesn't quit.
    h.typed("quick fix");
    assert!(h.app.exit().is_none());
    assert!(h.app.overlay.is_none());
    h.ack(
        id,
        done(Some(Created::Placed {
            window: "01JEB6Q8Z3M4N5P6Q7R8S9T301".parse::<WindowId>().unwrap(),
            pane: "01JEB6Q8Z3M4N5P6Q7R8S9T401".parse::<PaneId>().unwrap(),
            resource: Placed::Agent {
                session: sid(BLANK),
            },
            row: None,
        })),
    );
    let screen = h.screen();
    assert!(screen.contains("New agent"), "{screen}");
    assert!(screen.contains("quick fix"), "{screen}");
}

#[test]
fn what_is_typed_for_a_tab_that_isnt_made_is_said() {
    let mut h = harness();
    h.run(Do::NewAgent {
        worktree: at("/alpha"),
        form: false,
    });
    let (id, _) = h.sent(|a| matches!(a, Action::Layout(LayoutAction::Place { .. })));
    h.typed("go");
    h.ack(id, rejected(Rejection::NotFound {}));
    let message = h.message().unwrap_or_default();
    assert!(
        message.contains("Nothing opened for what was typed: go"),
        "{message}"
    );
}
