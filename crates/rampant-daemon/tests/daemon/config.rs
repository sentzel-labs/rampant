//! The config file against a real rampantd: what the app is published as it
//! is saved, by rename or in place, broken and fixed.

use crate::support;

use std::fs;

use rampant_client::View;
use rampant_config::Severity;
use rampant_protocol::{AppConfig, Topic};
use support::app::App;
use support::live::Live;

/// The config the app holds, once it has a `Workspace` snapshot.
fn config(app: &App, handle: rampant_client::TopicHandle) -> Option<AppConfig> {
    match &app.store.get(handle)?.view {
        View::Workspace(view) => view.config.clone(),
        _ => None,
    }
}

fn wait_for(
    app: &mut App,
    handle: rampant_client::TopicHandle,
    what: &str,
    cond: impl Fn(&AppConfig) -> bool,
) -> AppConfig {
    app.wait(what, |app| config(app, handle).is_some_and(|c| cond(&c)));
    config(app, handle).unwrap()
}

#[test]
fn saves_are_published_and_a_broken_one_keeps_the_last_good_config() {
    let live = Live::with_config(
        &[],
        &[],
        "editor: zed\nui: { project_icons: false, project_icon_size: 22 }\nterminal: { cursor_blink: true }\n\
         sidebar: { outside_processes: all, hide_project_chevrons: true }\n\
         notifications: { sound: { needs_you: glass.wav, finished: ping.wav, shell: pop.wav } }\n",
    );
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Workspace {});
    let first = wait_for(&mut app, handle, "the config", |c| {
        c.editor.command.as_deref() == Some("zed")
    });
    assert!(first.diagnostics.is_empty(), "{first:?}");
    assert_eq!(first.path, live.env.config_path().display().to_string());
    assert!(first.cursor_blink);
    assert!(!first.hide_older_codex_models);
    assert!(!first.hide_older_claude_models);
    assert_eq!(
        first.outside_processes,
        rampant_config::OutsideProcesses::All
    );
    assert!(first.hide_project_chevrons);
    assert!(!first.project_icons);
    assert_eq!(first.project_icon_size, 22);
    assert_eq!(
        first.notification_sounds,
        rampant_config::NotificationSounds {
            needs_you: Some("glass.wav".parse().unwrap()),
            finished: Some("ping.wav".parse().unwrap()),
            shell: Some("pop.wav".parse().unwrap()),
        }
    );

    // A save by rename with a bad value: the rest applies.
    live.env.write_config(
        "editor: code\nretention: { keep: soon }\nagents: { hide_older_models: { codex: true, claude: true } }\n",
    );
    let bad = wait_for(&mut app, handle, "the bad value", |c| {
        c.editor.command.as_deref() == Some("code")
    });
    assert_eq!(bad.diagnostics.len(), 1, "{bad:?}");
    assert!(bad.hide_older_codex_models);
    assert!(bad.hide_older_claude_models);
    assert_eq!(bad.notification_sounds, Default::default());
    assert_eq!(bad.diagnostics[0].key.as_deref(), Some("retention.keep"));
    assert_eq!(bad.diagnostics[0].line, Some(2));

    // A save in place that isn't YAML: the last config stays in force.
    fs::write(live.env.config_path(), "editor: [vim\n").unwrap();
    let broken = wait_for(&mut app, handle, "the syntax error", |c| {
        c.diagnostics.iter().any(|d| d.key.is_none())
    });
    assert_eq!(broken.editor.command.as_deref(), Some("code"));
    assert_eq!(broken.diagnostics[0].severity, Severity::Error);

    // Fixed, with a typo: a warning.
    live.env.write_config("editr: vim\n");
    let fixed = wait_for(&mut app, handle, "the fixed file", |c| {
        c.editor.command.is_none()
    });
    assert_eq!(fixed.diagnostics.len(), 1, "{fixed:?}");
    assert!(!fixed.hide_older_codex_models);
    assert!(!fixed.hide_older_claude_models);
    assert!(!fixed.hide_project_chevrons);
    assert!(fixed.project_icons);
    assert_eq!(fixed.project_icon_size, 18);
    assert_eq!(fixed.diagnostics[0].severity, Severity::Warning);

    // Removed: every default, no problems.
    fs::remove_file(live.env.config_path()).unwrap();
    let removed = wait_for(&mut app, handle, "the removed file", |c| {
        c.diagnostics.is_empty()
    });
    assert!(removed.project_icons);
    assert_eq!(removed.editor.command, None);
}

#[test]
fn a_broken_file_at_startup_leaves_the_defaults() {
    let live = Live::with_config(&[], &[], "editor: 'unterminated\n");
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Workspace {});
    let config = wait_for(&mut app, handle, "the config", |c| {
        !c.diagnostics.is_empty()
    });
    assert_eq!(config.editor, rampant_config::Editor::default());
    assert_eq!(config.diagnostics[0].severity, Severity::Error);
}

/// Making a mode the default writes it into the file, the rest kept as it
/// was; the app is published it, and the next new session starts in it,
/// the agent reporting it before its first turn.
#[test]
fn a_default_mode_is_written_and_new_sessions_start_in_it() {
    use rampant_model::{AgentMode, Harness};
    use rampant_protocol::{ActResult, Action, Rejection};
    let live = Live::with_config(&["### respond"], &[], "# mine\neditor: zed  # the editor\n");
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Workspace {});
    wait_for(&mut app, handle, "the config", |c| {
        c.editor.command.is_some()
    });
    let set = |mode| Action::SetDefaultMode {
        harness: Harness::Claude,
        mode,
    };
    assert!(matches!(
        app.act(set(AgentMode::Bypass)),
        ActResult::Done { .. }
    ));
    assert_eq!(
        fs::read_to_string(live.env.config_path()).unwrap(),
        "# mine\neditor: zed  # the editor\nagents:\n  default_mode:\n    claude: bypassPermissions\n"
    );
    wait_for(&mut app, handle, "the default mode", |c| {
        c.default_modes.get(&Harness::Claude) == Some(&AgentMode::Bypass)
    });
    let (session, _) = live.new_session();
    support::wait_until("the agent in the default mode", || {
        live.live_state(&session).mode.as_deref() == Some("bypassPermissions")
    });

    // One chosen for the session wins, with its model and effort.
    let start = |model: &str| Action::NewSession {
        parent: None,
        harness: Harness::Claude,
        cwd: live.env.home.path().to_str().unwrap().to_owned(),
        resume: None,
        fork: false,
        ask_approvals: true,
        model: Some(model.to_owned()),
        effort: Some("low".to_owned()),
        mode: Some(AgentMode::Auto),
        last_picked: false,
    };
    let ActResult::Done {
        created: Some(rampant_protocol::Created::Session { session }),
        ..
    } = app.act(start("haiku"))
    else {
        panic!("no session");
    };
    let row: (String, String, String) = (live.env.db())
        .query_row(
            "SELECT model, effort, mode FROM sessions WHERE session_id = ?1",
            [session.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("haiku".into(), "low".into(), "auto".into()));
    assert_eq!(
        app.act(start(" ")),
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        }
    );

    // A harness without the mode, and a file whose channel entry wins.
    let pi = Action::SetDefaultMode {
        harness: Harness::Pi,
        mode: AgentMode::Plan,
    };
    assert_eq!(
        app.act(pi),
        ActResult::Rejected {
            reason: Rejection::Unsupported {}
        }
    );
    let channel = live.env.paths.channel.to_string();
    let overridden = format!(
        "channels:\n  {channel}:\n    agents:\n      default_mode:\n        claude: plan\n"
    );
    live.env.write_config(&overridden);
    wait_for(&mut app, handle, "the channel's mode", |c| {
        c.default_modes.get(&Harness::Claude) == Some(&AgentMode::Plan)
    });
    assert!(matches!(
        app.act(set(AgentMode::Bypass)),
        ActResult::Rejected {
            reason: Rejection::CannotWriteConfig { .. }
        }
    ));
    assert_eq!(
        fs::read_to_string(live.env.config_path()).unwrap(),
        overridden
    );
}

/// A setting written from the settings page changes its line, is
/// published with where the file sets it, and is taken out again by a
/// reset; a wrong value and a file that doesn't read are refused.
#[test]
fn a_setting_is_written_published_and_reset() {
    use rampant_config::Source;
    use rampant_protocol::{ActResult, Action, Rejection};
    let live = Live::with_config(&[], &[], "# mine\nui:\n  project_icons: true # icons\n");
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Workspace {});
    let first = wait_for(&mut app, handle, "the settings", |c| !c.settings.is_empty());
    let row = |c: &AppConfig, key: &str| c.settings.iter().find(|s| s.key == key).cloned();
    let icons = row(&first, "ui.project_icons").unwrap();
    assert_eq!((icons.source, icons.line), (Source::File, Some(3)));
    let set = |key: &str, value: Option<&str>| Action::SetConfig {
        key: key.to_owned(),
        value: value.map(str::to_owned),
    };
    let read = || fs::read_to_string(live.env.config_path()).unwrap();

    assert!(matches!(
        app.act(set("ui.project_icons", Some("false"))),
        ActResult::Done { .. }
    ));
    assert_eq!(read(), "# mine\nui:\n  project_icons: false # icons\n");
    wait_for(&mut app, handle, "no icons", |c| !c.project_icons);

    assert!(matches!(
        app.act(set("agents.idle_stop", Some("off"))),
        ActResult::Done { .. }
    ));
    let off = wait_for(&mut app, handle, "idle stop off", |c| {
        c.idle_stop_secs.is_none()
    });
    let idle = row(&off, "agents.idle_stop").unwrap();
    assert_eq!(
        (idle.value.as_str(), idle.source, idle.line),
        ("off", Source::File, Some(5))
    );

    assert!(matches!(
        app.act(set("ui.project_icons", None)),
        ActResult::Done { .. }
    ));
    assert_eq!(read(), "# mine\nagents:\n  idle_stop: off\n");
    let reset = wait_for(&mut app, handle, "the default icons", |c| c.project_icons);
    assert_eq!(
        row(&reset, "ui.project_icons").unwrap().source,
        Source::Default
    );

    let refused = |result| {
        matches!(
            result,
            ActResult::Rejected {
                reason: Rejection::CannotWriteConfig { .. }
            }
        )
    };
    assert!(refused(app.act(set("ui.project_icons", Some("99")))));
    assert!(refused(app.act(set("keys.prefix_key", Some("ctrl-a")))));
    live.env.write_config("ui: [\n");
    wait_for(&mut app, handle, "the broken file", |c| {
        !c.diagnostics.is_empty()
    });
    assert!(refused(app.act(set("ui.project_icons", Some("false")))));
    assert_eq!(read(), "ui: [\n");
}

#[test]
fn theme_settings_are_projected_and_set_config_round_trips_them() {
    use rampant_config::{Source, ThemeId, ThemeSetting};
    use rampant_protocol::{ActResult, Action, Rejection};

    let live = Live::with_config(
        &[],
        &[],
        "ui:\n  theme: catppuccin-mocha\n  light_theme: default\n  dark_theme: catppuccin-macchiato\n",
    );
    let mut app = App::new(&live);
    let handle = app.subscribe(Topic::Workspace {});
    let first = wait_for(&mut app, handle, "initial theme config", |c| {
        c.theme == ThemeSetting::Fixed(ThemeId::CatppuccinMocha)
    });
    assert!(first.diagnostics.is_empty(), "{first:?}");
    assert_eq!(first.light_theme, ThemeId::Default);
    assert_eq!(first.dark_theme, ThemeId::CatppuccinMacchiato);

    let set = |key: &str, value: Option<&str>| Action::SetConfig {
        key: key.to_owned(),
        value: value.map(str::to_owned),
    };
    let row = |c: &AppConfig, key: &str| c.settings.iter().find(|s| s.key == key).cloned();

    assert!(matches!(
        app.act(set("ui.theme", Some("system"))),
        ActResult::Done { .. }
    ));
    assert!(matches!(
        app.act(set("ui.light_theme", Some("catppuccin-latte"))),
        ActResult::Done { .. }
    ));
    assert!(matches!(
        app.act(set("ui.dark_theme", Some("catppuccin-frappe"))),
        ActResult::Done { .. }
    ));
    let updated = wait_for(&mut app, handle, "updated theme config", |c| {
        c.theme == ThemeSetting::System
            && c.light_theme == ThemeId::CatppuccinLatte
            && c.dark_theme == ThemeId::CatppuccinFrappe
    });
    assert_eq!(row(&updated, "ui.theme").unwrap().value, "system");
    assert_eq!(row(&updated, "ui.theme").unwrap().source, Source::File);
    assert_eq!(
        row(&updated, "ui.light_theme").unwrap().value,
        "catppuccin-latte"
    );
    assert_eq!(
        row(&updated, "ui.dark_theme").unwrap().value,
        "catppuccin-frappe"
    );

    // Invalid theme values are rejected via SetConfig.
    let refused = |result| {
        matches!(
            result,
            ActResult::Rejected {
                reason: Rejection::CannotWriteConfig { .. }
            }
        )
    };
    assert!(refused(app.act(set("ui.light_theme", Some("system")))));
    assert!(refused(app.act(set("ui.dark_theme", Some("system")))));
    assert!(refused(app.act(set("ui.theme", Some("nope")))));

    // Resetting removes all three keys and restores defaults.
    assert!(matches!(
        app.act(set("ui.theme", None)),
        ActResult::Done { .. }
    ));
    assert!(matches!(
        app.act(set("ui.light_theme", None)),
        ActResult::Done { .. }
    ));
    assert!(matches!(
        app.act(set("ui.dark_theme", None)),
        ActResult::Done { .. }
    ));
    let reset = wait_for(&mut app, handle, "reset theme config", |c| {
        c.theme == ThemeSetting::Fixed(ThemeId::Default)
            && c.light_theme == ThemeId::CatppuccinLatte
            && c.dark_theme == ThemeId::Default
    });
    assert_eq!(row(&reset, "ui.theme").unwrap().source, Source::Default);
    assert_eq!(
        row(&reset, "ui.light_theme").unwrap().source,
        Source::Default
    );
    assert_eq!(
        row(&reset, "ui.dark_theme").unwrap().source,
        Source::Default
    );
    assert_eq!(fs::read_to_string(live.env.config_path()).unwrap(), "");
}
