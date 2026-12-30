use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rampant_client::TopicHandle;
use rampant_keymap::Cmd;
use rampant_model::config::{Lock, Setting, Source};
use rampant_protocol::{
    ActResult, Action, AppConfig, Rejection, ServerMsg, SubId, Topic, TopicSnapshot,
};

use super::*;
use crate::app::{App, Effect, Setup};
use crate::event::Event;
use crate::views::Out;

pub(crate) fn set(key: &str, value: &str, source: Source) -> Setting {
    Setting {
        key: key.to_owned(),
        value: value.to_owned(),
        unset: false,
        source,
        line: (source == Source::File).then_some(3),
        lock: None,
    }
}

/// A config whose settings in force are `settings`.
pub(crate) fn config(settings: Vec<Setting>) -> AppConfig {
    AppConfig {
        settings,
        ..crate::testing::app_config()
    }
}

pub(crate) fn defaults() -> Vec<Setting> {
    vec![
        set("agents.idle_stop", "1h", Source::Default),
        set("agents.auto_continue", "false", Source::Default),
        set("power.keep_awake", "while_working", Source::File),
        set("titles.generate", "true", Source::Default),
        Setting {
            unset: true,
            ..set("terminal.shell", "your login shell", Source::Default)
        },
        set("ui.theme", "default", Source::Default),
        set("keys.prefix_key", "ctrl-f", Source::Default),
    ]
}

/// An app connected to a rampantd whose config is `config`.
pub(crate) fn connected(config: AppConfig) -> App {
    let (mut app, _) = App::new(Setup::default());
    app.subscribed(Topic::Index {}, TopicHandle(1));
    app.subscribed(Topic::Workspace {}, TopicHandle(2));
    let now = Instant::now();
    for event in crate::testing::connect(
        TopicHandle(1),
        TopicHandle(2),
        crate::app::tests::rows(),
        &["p1"],
        Some(config),
    ) {
        app.update(Event::Sync(event), now);
    }
    app.flush(now);
    app
}

/// rampantd publishes `config`, as after reading the file again.
pub(crate) fn publish(app: &mut App, config: AppConfig) -> Vec<Effect> {
    // Each publication is a newer snapshot than the last.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let now = Instant::now();
    let msg = ServerMsg::Snapshot {
        sub: SubId(2),
        seq: SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        body: TopicSnapshot::Workspace {
            ui_state: None,
            display: None,
            config: Some(Box::new(config)),
            profile: None,
            sidebar_projects: vec![rampant_protocol::ProjectId("p1".into())],
            rows: Vec::new(),
        },
    };
    let mut effects = app.update(
        Event::Sync(rampant_client::Event::Topic {
            handle: TopicHandle(2),
            msg,
        }),
        now,
    );
    effects.extend(app.flush(now));
    effects
}

pub(crate) fn ack(app: &mut App, action_id: rampant_model::ActionId, result: ActResult) {
    let now = Instant::now();
    app.update(
        Event::Sync(rampant_client::Event::Ack { action_id, result }),
        now,
    );
    app.flush(now);
}

pub(crate) fn run(app: &mut App, cmd: Cmd) -> Vec<Effect> {
    let mut out = Out::default();
    app.command(cmd, Instant::now(), &mut out);
    app.apply(out)
}

pub(crate) fn key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    let mut effects = app.update(
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
        Instant::now(),
    );
    effects.extend(app.flush(Instant::now()));
    effects
}

/// The config writes among `effects`: each key, value and action.
pub(crate) fn writes(effects: &[Effect]) -> Vec<(String, Option<String>, rampant_model::ActionId)> {
    (effects.iter())
        .filter_map(|e| match e {
            Effect::Act {
                id,
                action: Action::SetConfig { key, value },
            } => Some((key.clone(), value.clone(), *id)),
            _ => None,
        })
        .collect()
}

/// Tabs from the first section to `section`.
fn go_to(app: &mut App, section: Section) {
    while !screen(app).contains(&format!("Settings · {}", section.title())) {
        key(app, KeyCode::Tab);
    }
}

fn screen(app: &App) -> String {
    crate::screen(app, 120, 40)
}

#[test]
fn rows_only_a_window_draws_are_left_out() {
    let keys: Vec<&str> = rows(Section::Appearance).map(|r| r.key).collect();
    assert_eq!(keys, ["ui.theme", "ui.light_theme", "ui.dark_theme"]);
    let terminal: Vec<&str> = rows(Section::Terminal).map(|r| r.key).collect();
    for gone in [
        "terminal.font_family",
        "terminal.font_size",
        "terminal.line_height",
        "terminal.padding_color",
    ] {
        assert!(!terminal.contains(&gone), "{gone}");
    }
    assert!(terminal.contains(&"terminal.copy_on_select"));
    assert!(sections().contains(&Section::Servers));
    assert!(sections().contains(&Section::All));
}

#[test]
fn show_settings_opens_the_page_with_the_values_in_force() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    assert_eq!(app.focus, crate::app::Focus::Main);
    let text = screen(&app);
    assert!(text.contains("Settings · Agents"), "{text}");
    assert!(text.contains("Stop idle agents after"), "{text}");
    assert!(text.contains("1 hour"), "{text}");
    assert!(
        text.contains("Keep the machine awake while agents work"),
        "{text}"
    );
    // The cursor's row says what it does and where its value is from.
    assert!(text.contains("agents.idle_stop · default"), "{text}");
    assert!(text.contains("› Agents"), "{text}");
    assert!(text.contains("Appearance"), "{text}");
}

#[test]
fn a_switch_writes_its_key_and_shows_it_once_rampantd_reads_it_back() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    key(&mut app, KeyCode::Down);
    let effects = key(&mut app, KeyCode::Enter);
    let written = writes(&effects);
    assert_eq!(written.len(), 1, "{effects:?}");
    assert_eq!(written[0].0, "agents.auto_continue");
    assert_eq!(written[0].1.as_deref(), Some("true"));
    let text = screen(&app);
    assert!(text.contains("saving…"), "{text}");
    ack(
        &mut app,
        written[0].2,
        ActResult::Done {
            created: None,
            draft_rev: None,
        },
    );
    let mut settings = defaults();
    settings[1] = set("agents.auto_continue", "true", Source::File);
    publish(&mut app, config(settings));
    let text = screen(&app);
    assert!(!text.contains("saving…"), "{text}");
    // Read back before rampantd answers, it shows once it does.
    let written = writes(&key(&mut app, KeyCode::Right));
    let mut settings = defaults();
    settings[1] = set("agents.auto_continue", "false", Source::File);
    publish(&mut app, config(settings));
    assert!(screen(&app).contains("saving…"));
    ack(
        &mut app,
        written[0].2,
        ActResult::Done {
            created: None,
            draft_rev: None,
        },
    );
    let text = screen(&app);
    assert!(!text.contains("saving…"), "{text}");
    assert!(text.contains("set in the file at line 3"), "{text}");
    // Right flips it.
    let written = writes(&key(&mut app, KeyCode::Right));
    assert_eq!(written[0].1.as_deref(), Some("true"));
}

#[test]
fn a_menu_chooses_one_of_the_values() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    key(&mut app, KeyCode::Enter);
    let text = screen(&app);
    assert!(text.contains("● 1 hour"), "{text}");
    assert!(text.contains("○ Never"), "{text}");
    key(&mut app, KeyCode::Down);
    let written = writes(&key(&mut app, KeyCode::Enter));
    assert_eq!(written[0].0, "agents.idle_stop");
    assert_eq!(written[0].1.as_deref(), Some("2h"));
    // Escape leaves a menu without writing.
    key(&mut app, KeyCode::Enter);
    assert!(writes(&key(&mut app, KeyCode::Esc)).is_empty());
}

#[test]
fn reset_takes_a_key_set_in_the_file_out_of_it() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    // A default stays as it is.
    assert!(writes(&key(&mut app, KeyCode::Char('r'))).is_empty());
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    let written = writes(&key(&mut app, KeyCode::Char('r')));
    assert_eq!(written[0].0, "power.keep_awake");
    assert_eq!(written[0].1, None);
}

#[test]
fn a_refused_write_says_why_and_a_locked_row_writes_nothing() {
    let mut settings = defaults();
    settings[0].lock = Some(Lock::Channel);
    let mut app = connected(config(settings));
    run(&mut app, Cmd::ShowSettings);
    assert!(writes(&key(&mut app, KeyCode::Enter)).is_empty());
    let text = screen(&app);
    assert!(text.contains("read-only"), "{text}");
    assert!(text.contains("This channel's entry"), "{text}");
    key(&mut app, KeyCode::Down);
    let written = writes(&key(&mut app, KeyCode::Enter));
    ack(
        &mut app,
        written[0].2,
        ActResult::Rejected {
            reason: Rejection::CannotWriteConfig {
                reason: "the file is read-only".into(),
            },
        },
    );
    let text = screen(&app);
    assert!(text.contains("Rampant couldn't write it"), "{text}");
    assert!(!text.contains("saving…"), "{text}");
}

#[test]
fn a_fixed_value_is_typed_in() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    go_to(&mut app, Section::Terminal);
    // Colours, copy on select, cursor blink, scrollback, shell.
    let shell = (super::rows(Section::Terminal).position(|r| r.key == "terminal.shell")).unwrap();
    for _ in 0..shell {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    // The field starts empty: the shell is the default's.
    for c in "/bin/zsh".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    let text = screen(&app);
    assert!(text.contains("✎ /bin/zsh"), "{text}");
    let written = writes(&key(&mut app, KeyCode::Enter));
    assert_eq!(written[0].0, "terminal.shell");
    assert_eq!(written[0].1.as_deref(), Some("/bin/zsh"));
}

#[test]
fn the_theme_row_opens_the_picker_and_listed_settings_open_the_file() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    go_to(&mut app, Section::Appearance);
    key(&mut app, KeyCode::Enter);
    assert!(app.overlay.is_some());
    assert!(screen(&app).contains("Theme · All"));
    key(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());
    // Keys list the prefix as it is in force; Enter opens it in the file.
    go_to(&mut app, Section::Keys);
    let text = screen(&app);
    assert!(text.contains("keys.prefix_key: ctrl-f"), "{text}");
    let effects = key(&mut app, KeyCode::Enter);
    let run = effects.iter().find_map(|e| match e {
        Effect::Run(run) => Some(run),
        _ => None,
    });
    let run = run.unwrap_or_else(|| panic!("{effects:?}"));
    assert!(run.wait);
    assert_eq!(
        run.args.last().map(String::as_str),
        Some("/tmp/config.yaml")
    );
}

#[test]
fn nothing_is_written_while_rampantd_is_away() {
    let mut app = connected(config(defaults()));
    run(&mut app, Cmd::ShowSettings);
    app.update(
        Event::Sync(rampant_client::Event::State(
            rampant_client::ConnState::Disconnected,
        )),
        Instant::now(),
    );
    app.flush(Instant::now());
    let text = screen(&app);
    assert!(text.contains("read-only"), "{text}");
    assert!(writes(&key(&mut app, KeyCode::Down)).is_empty());
    assert!(writes(&key(&mut app, KeyCode::Enter)).is_empty());
}

#[test]
fn the_servers_section_lists_them_and_opens_one_s_menu() {
    let mut app = connected(config(defaults()));
    let record = rampant_remote::hosts::ServerRecord::new(
        crate::remote::ServerId::parse("server-1").unwrap(),
        "build",
        "dev@build",
        "store-1",
        "stable",
    );
    let mut out = Out::default();
    let request = crate::remote::Request::Add(Box::new(record));
    crate::remote::request(&mut app, request, Instant::now(), &mut out);
    app.apply(out);
    app.update(Event::Tick, Instant::now());
    run(&mut app, Cmd::ShowSettings);
    go_to(&mut app, Section::Servers);
    let text = screen(&app);
    assert!(text.contains("build"), "{text}");
    assert!(text.contains("dev@build"), "{text}");
    assert!(text.contains("+ Add a server…"), "{text}");
    key(&mut app, KeyCode::Enter);
    let text = screen(&app);
    assert!(text.contains("Rename build…"), "{text}");
}
