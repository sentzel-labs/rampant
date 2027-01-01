use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

pub(super) const HOME: &str = "/home/u";

fn parse(text: &str) -> Parsed {
    super::parse(text, "dev-x", Path::new(HOME))
}

fn config(text: &str) -> Config {
    parse(text).config.unwrap()
}

fn rendered(parsed: &Parsed) -> Vec<String> {
    parsed
        .diagnostics
        .iter()
        .map(|d| d.render("config.yaml"))
        .collect()
}

#[cfg(not(target_os = "macos"))]
#[test]
fn linux_reserved_keys_are_refused() {
    {
        for yaml in [
            "keys: {prefix_key: ctrl-shift-q}",
            "keys: {direct: {shift-ctrl-q: search}}",
            "keys: {composer: {ctrl-Q: send}}",
        ] {
            assert!(parse(yaml).has_errors(), "{yaml}");
        }
    }
    {
        let parsed = parse("keys: {direct: {ctrl-shift-c: search}}");
        assert!(rendered(&parsed)[0].contains("while a terminal has focus"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_shifted_symbols_need_the_typed_symbol() {
    let parsed = parse("keys: {direct: {ctrl-shift-+: none}}");
    assert!(parsed.has_errors());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn no_text_is_every_default() {
    assert_eq!(parse(""), Parsed::defaults());
    assert_eq!(parse("# just a comment\n"), Parsed::defaults());
    // A lone null says nothing too, and leaves the line editor no
    // mapping to write a key into.
    let null = parse("~\n");
    assert_eq!(null.config, Parsed::defaults().config);
    assert!(null.sources.is_empty() && null.diagnostics.is_empty());
    assert!(null.unwritable.contains("ui.project_icons"));
}

#[test]
fn banners_show_for_everything_unless_told_otherwise() {
    use crate::BannerScope;
    assert_eq!(Config::default().banners, BannerScope::Everything);
    for (text, want) in [
        ("everything", BannerScope::Everything),
        ("needs_you", BannerScope::NeedsYou),
    ] {
        let config = config(&format!("notifications: {{ banners: {text} }}\n"));
        assert_eq!(config.banners, want);
        assert_eq!(config.notification_sounds, NotificationSounds::default());
    }
    let parsed = parse("notifications: { banners: off }\n");
    assert_eq!(
        rendered(&parsed),
        ["config.yaml:1: notifications.banners: expected everything or needs_you, not \"off\""]
    );
}

#[test]
fn notification_sounds_merge_and_validate_per_kind() {
    assert_eq!(
        config("").notification_sounds,
        NotificationSounds::default()
    );
    let [(a, _), (b, _), (c, _), (d, _), ..] = *SoundPlatform::CURRENT.built_in() else {
        panic!("too few built-in sounds");
    };
    let parsed = parse(&format!(
        "notifications:\n  sound: {{ needs_you: {a}, finished: {b}, shell: none }}\n\
         channels:\n  dev-x:\n    notifications:\n      sound: {{ needs_you: none, finished: Invalid, shell: {c} }}",
    ));
    assert_eq!(parsed.diagnostics.len(), 1);
    assert_eq!(
        parsed.diagnostics[0].key.as_deref(),
        Some("channels.dev-x.notifications.sound.finished")
    );
    let sounds = show(parsed.config.as_ref().unwrap(), &parsed);
    let rows: Vec<_> = sounds
        .iter()
        .filter(|s| s.key.starts_with("notifications.sound."))
        .map(|s| (s.value.as_str(), s.source))
        .collect();
    assert_eq!(
        rows,
        [
            ("none", Source::Channel),
            (b, Source::File),
            (c, Source::Channel)
        ]
    );

    for ext in SoundPlatform::CURRENT.extensions() {
        for file in [format!("Notify.{ext}"), format!("A short chime.{ext}")] {
            let sounds = config(&format!("notifications:\n  sound:\n    finished: {file}"))
                .notification_sounds;
            assert_eq!(sounds.finished.as_ref().unwrap().name(), file);
            let json = serde_json::to_string(&sounds).unwrap();
            assert_eq!(
                serde_json::from_str::<NotificationSounds>(&json).unwrap(),
                sounds
            );
        }
    }

    // Another platform's sound is refused with whose it is.
    let foreign = match SoundPlatform::CURRENT {
        SoundPlatform::MacOs => "message-new-instant",
        _ => "Glass",
    };
    let parsed = parse(&format!(
        "notifications:\n  sound:\n    needs_you: {foreign}"
    ));
    assert_eq!(parsed.diagnostics.len(), 1);
    assert!(
        parsed.diagnostics[0].message.contains(" sound; on "),
        "{}",
        parsed.diagnostics[0].message
    );

    for bad in [
        format!("../{a}"),
        "../test.wav".to_owned(),
        "/tmp/file.wav".to_owned(),
        "bad.mp3".to_owned(),
        ".wav".to_owned(),
        "''".to_owned(),
        format!("[{a}]"),
        "false".to_owned(),
    ] {
        let parsed = parse(&format!(
            "notifications:\n  sound: {{ needs_you: {bad}, shell: {d} }}"
        ));
        assert_eq!(parsed.diagnostics.len(), 1, "{bad}");
        assert_eq!(parsed.diagnostics[0].severity, Severity::Error);
        let sounds = parsed.config.unwrap().notification_sounds;
        assert_eq!(sounds.needs_you, None);
        assert_eq!(sounds.shell.as_ref().map(NotificationSound::name), Some(d));
    }
}

#[test]
fn every_key_is_read() {
    let shell = std::env::current_exe().unwrap();
    let c = config(&format!(
        "editor: zed --new-window\n\
         project_roots: [~/a]\n\
         retention:\n  keep: 1h 30m\n  prune_every: 45s\n\
         terminal:\n  shell: {}\n  shell_integration: false\n  scrollback: 500\n  cursor_blink: true\n  remain_on_exit: true\n  copy_on_select: false\n\
         worktree:\n  hook_timeout: 2m\n  cleanup:\n    idle_after: 3d\n    disposable: [target, .cache]\n\
         ui:\n  project_icons: false\n\
         status_bar:\n  usage: {{ style: stacked }}\n",
        serde_json::to_string(&shell).unwrap()
    ));
    assert_eq!(c.editor.command.as_deref(), Some("zed --new-window"));
    assert_eq!(c.project_roots, Some(vec![Path::new(HOME).join("a")]));
    assert_eq!(c.retention.keep, Duration::from_secs(5400));
    assert_eq!(c.retention.prune_every, Duration::from_secs(45));
    assert_eq!(c.terminal.shell.as_deref(), Some(shell.as_path()));
    assert!(!c.terminal.shell_integration);
    assert!(config("").terminal.shell_integration);
    assert_eq!(c.terminal.scrollback, Some(500));
    assert!(c.terminal.cursor_blink);
    assert!(c.terminal.remain_on_exit);
    assert!(!c.terminal.copy_on_select);
    assert!(config("").terminal.copy_on_select);
    assert_eq!(c.worktree.hook_timeout, Duration::from_secs(120));
    assert_eq!(
        c.worktree.cleanup_idle_after,
        Duration::from_secs(3 * 86_400)
    );
    assert_eq!(c.worktree.cleanup_disposable, ["target", ".cache"]);
    assert!(!c.ui.project_icons);
    assert_eq!(c.status_bar.usage_style, UsageMeters::Stacked);
    assert_eq!(config("").status_bar.usage_style, UsageMeters::Columns);
}

#[test]
fn a_bad_value_keeps_the_default_and_the_rest_apply() {
    let parsed = parse("editor: zed\nretention:\n  keep: soon\n  prune_every: 1m\n");
    let c = parsed.config.as_ref().unwrap();
    assert_eq!(c.retention.keep, Config::default().retention.keep);
    assert_eq!(c.retention.prune_every, Duration::from_secs(60));
    assert_eq!(c.editor.command.as_deref(), Some("zed"));
    assert_eq!(
        rendered(&parsed),
        ["config.yaml:3: retention.keep: expected a duration like 7d, 10m or 30s, not \"soon\""]
    );
    assert!(parsed.has_errors());
    assert_eq!(parsed.source("retention.keep"), Source::Default);
    assert_eq!(parsed.source("retention.prune_every"), Source::File);
}

#[test]
fn wrong_values_of_each_kind_are_errors() {
    for (text, message) in [
        ("editor: [a]", "editor: expected a command, not a list"),
        (
            "editor: '  '",
            "editor: expected a command, not an empty string",
        ),
        (
            "retention: { keep: 0s }",
            "retention.keep: must be longer than 0",
        ),
        (
            "retention: 5",
            "retention: expected a mapping, not a scalar",
        ),
        (
            "terminal: { scrollback: -1 }",
            "terminal.scrollback: expected a number of lines, not \"-1\"",
        ),
        (
            "terminal: { cursor_blink: yes }",
            "terminal.cursor_blink: expected true or false, not \"yes\"",
        ),
        (
            "terminal: { remain_on_exit: yes }",
            "terminal.remain_on_exit: expected true or false, not \"yes\"",
        ),
        (
            "terminal: { popup_size: 120% }",
            "terminal.popup_size: expected a size like 60% or 120 cells, not \"120%\"",
        ),
        (
            "terminal: { popup_size: { width: 90% } }",
            "terminal.popup_size: a size needs both width and height",
        ),
        (
            "terminal: { popup_scope: app }",
            "terminal.popup_scope: expected worktree or global, not \"app\"",
        ),
        (
            "terminal: { shell: sh }",
            "terminal.shell: expected an absolute path, not \"sh\"",
        ),
        (
            "terminal: { shell: /nonexistent/sh }",
            "terminal.shell: /nonexistent/sh: No such file or directory (os error 2)",
        ),
        (
            "terminal: { shell: /etc }",
            "terminal.shell: /etc is not an executable file",
        ),
        (
            "ui: { project_icon_size: 13 }",
            "ui.project_icon_size: expected an icon size from 14 to 28, not \"13\"",
        ),
        (
            "ui: { project_icon_size: [14] }",
            "ui.project_icon_size: expected an icon size from 14 to 28, not a list",
        ),
        (
            "status_bar: { usage: { style: rings } }",
            "status_bar.usage.style: expected columns or stacked, not \"rings\"",
        ),
    ] {
        let parsed = parse(text);
        assert_eq!(parsed.config, Some(Config::default()), "{text}");
        assert_eq!(
            rendered(&parsed),
            [format!("config.yaml:1: {message}")],
            "{text}"
        );
    }
}

#[test]
fn project_roots_are_absolute_directories() {
    let c = config("project_roots: [~/code, ~/work, ~/not/there]\n");
    assert_eq!(
        c.project_roots,
        Some(vec![
            Path::new(HOME).join("code"),
            Path::new(HOME).join("work"),
            Path::new(HOME).join("not/there"),
        ])
    );
    assert_eq!(config("project_roots: []\n").project_roots, Some(vec![]));
    for (text, message) in [
        (
            "project_roots: ~/code",
            "project_roots: expected a list of directories, not a scalar",
        ),
        (
            "project_roots: [code]",
            "project_roots: expected an absolute directory, not \"code\"",
        ),
    ] {
        let parsed = parse(text);
        assert_eq!(parsed.config, Some(Config::default()), "{text}");
        assert_eq!(rendered(&parsed), [format!("config.yaml:1: {message}")]);
    }
}

#[test]
fn a_malformed_file_or_null_value_applies_nothing() {
    {
        let parsed = parse("editor:\nretention: ~\n");
        let defaults = Parsed::defaults();
        assert_eq!(
            (parsed.config, parsed.sources, parsed.diagnostics),
            (defaults.config, defaults.sources, defaults.diagnostics)
        );
    }
    {
        let parsed = parse("editor: zed\nretention: [1d\n");
        assert_eq!(parsed.config, None);
        assert_eq!(parsed.diagnostics.len(), 1);
        let d = &parsed.diagnostics[0];
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.key, None);
        assert!(d.line.is_some(), "{d:?}");
    }
    {
        let parsed = parse("- editor\n");
        assert_eq!(parsed.config, None);
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:1: expected a mapping of keys, not a list"]
        );
    }
    {
        let parsed = parse("editor: zed\n---\neditor: code\n");
        assert_eq!(
            parsed.config.unwrap().editor.command.as_deref(),
            Some("zed")
        );
        assert_eq!(
            rendered(&parse("editor: zed\n---\neditor: code\n")),
            ["config.yaml: warning: only the first YAML document is read"]
        );
    }
}

#[test]
fn unknown_keys_warn_and_apply_the_rest() {
    let parsed = parse("editr: zed\nretention:\n  kep: 1d\n  keep: 2d\n");
    assert_eq!(
        parsed.config.as_ref().unwrap().retention.keep,
        Duration::from_secs(2 * 86_400)
    );
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:1: warning: editr: unknown key",
            "config.yaml:3: warning: retention.kep: unknown key",
        ]
    );
    assert!(!parsed.has_errors());
}

#[test]
fn a_channel_entry_overrides_and_is_checked_alone() {
    {
        let parsed = parse(
            "channels:\n  dev-x:\n    retention: { keep: 1h }\n  stable:\n    editor: code\n\
             retention:\n  keep: 3d\n  prune_every: 5m\neditor: zed\n",
        );
        let c = parsed.config.as_ref().unwrap();
        assert_eq!(c.retention.keep, Duration::from_secs(3600));
        assert_eq!(c.retention.prune_every, Duration::from_secs(300));
        assert_eq!(c.editor.command.as_deref(), Some("zed"));
        assert_eq!(parsed.source("retention.keep"), Source::Channel);
        assert_eq!(parsed.source("retention.prune_every"), Source::File);
        assert_eq!(parsed.source("terminal.shell"), Source::Default);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }
    {
        let parsed =
            parse("retention: { keep: 3d }\nchannels:\n  dev-x:\n    retention: { keep: x }\n");
        assert_eq!(
            parsed.config.unwrap().retention.keep,
            Duration::from_secs(3 * 86_400)
        );
        assert_eq!(parsed.diagnostics.len(), 1);
        assert_eq!(
            parsed.diagnostics[0].key.as_deref(),
            Some("channels.dev-x.retention.keep")
        );
        assert_eq!(parsed.diagnostics[0].line, Some(4));
    }
    {
        let parsed = parse("channels:\n  stable:\n    bogus: 1\n  dev-x:\n    channels: {}\n");
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:5: warning: channels.dev-x.channels: channels can't be set per channel"]
        );
        assert_eq!(
            rendered(&parse("channels: 3\n")),
            ["config.yaml:1: channels: expected a mapping of channel names, not a scalar"]
        );
    }
}

#[test]
fn paths_expand_home() {
    assert_eq!(
        expand_home("~/bin/sh", Path::new(HOME)),
        Path::new("/home/u/bin/sh")
    );
    assert_eq!(expand_home("~", Path::new(HOME)), Path::new(HOME));
    assert_eq!(expand_home("/x/~/y", Path::new(HOME)), Path::new("/x/~/y"));
    let home = tempfile::tempdir().unwrap();
    let shell = home.path().join("sh");
    fs::write(&shell, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
    let parsed = super::parse("terminal: { shell: ~/sh }", "x", home.path());
    assert_eq!(parsed.config.unwrap().terminal.shell, Some(shell));
}

#[test]
fn the_path_follows_rampant_config_then_xdg_then_home() {
    let home = Path::new(HOME);
    let vars = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    };
    assert_eq!(
        path(vars(&[]), home),
        home.join(".config/rampant/config.yaml")
    );
    assert_eq!(
        path(vars(&[("XDG_CONFIG_HOME", HOME)]), home),
        home.join("rampant/config.yaml")
    );
    assert_eq!(
        path(vars(&[("XDG_CONFIG_HOME", "rel")]), home),
        home.join(".config/rampant/config.yaml")
    );
    assert_eq!(
        path(
            vars(&[("XDG_CONFIG_HOME", HOME), (CONFIG_ENV, "/c.yaml")]),
            home
        ),
        Path::new("/c.yaml")
    );
}

#[test]
fn a_missing_file_is_every_default() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        load_with_env(
            &dir.path().join("config.yaml"),
            "x",
            dir.path(),
            &env(dir.path(), dir.path()),
            Themes::default()
        ),
        Parsed::defaults()
    );
    let unreadable = load(dir.path(), "x", dir.path());
    assert_eq!(unreadable.config, None);
    assert!(unreadable.has_errors());
}

#[test]
fn default_harness_and_mode_are_checked() {
    {
        let parsed = parse(
            "agents:\n  default_mode:\n    claude: bypassPermissions\n    agy: plan\n    \
             codex: plan\n    opencode: plan\n    pi: default\n    claude2: plan\n",
        );
        let c = parsed.config.as_ref().unwrap();
        assert_eq!(
            c.agents.default_mode,
            BTreeMap::from([(Harness::Claude, AgentMode::Bypass)])
        );
        // The removed agents' modes are ignored without a word.
        assert_eq!(
            rendered(&parsed),
            [
                "config.yaml:7: warning: agents.default_mode.pi: unknown key",
                "config.yaml:8: warning: agents.default_mode.claude2: unknown key",
            ]
        );
    }
    {
        // A removed agent as the default is as if not written.
        for name in ["opencode", "codex", "agy", "antigravity"] {
            let parsed = parse(&format!("agents: {{ default_harness: {name} }}\n"));
            assert_eq!(parsed.config.as_ref().unwrap().agents.default_harness, None);
            assert_eq!(rendered(&parsed), Vec::<String>::new(), "{name}");
        }
    }
    {
        assert_eq!(config("").agents.default_harness, None);
        assert_eq!(
            config("agents: { default_harness: pi }\n")
                .agents
                .default_harness,
            Some(Harness::Pi)
        );
        let parsed = parse("agents: { default_harness: gpt }\n");
        assert_eq!(parsed.config.unwrap().agents.default_harness, None);
        assert!(
            rendered(&parse("agents: { default_harness: gpt }\n"))
                .iter()
                .any(|d| d.contains("agents.default_harness") && d.contains("claude or pi")),
            "{:?}",
            rendered(&parse("agents: { default_harness: gpt }\n"))
        );
    }
}

#[test]
fn hiding_older_models_is_opt_in_per_harness() {
    let hidden = |yaml: &str| config(yaml).agents.hide_older_claude_models;
    let enabled = "agents:\n  hide_older_models:\n    claude: true\n";
    assert!(!hidden(""));
    assert!(hidden(enabled));
    let overridden = format!(
        "{enabled}channels:\n  dev-x:\n    agents: {{ hide_older_models: {{ claude: false }} }}\n"
    );
    assert!(!hidden(&overridden));
    let bad = parse("agents: { hide_older_models: { claude: sometimes } }");
    assert_eq!(
        rendered(&bad),
        [
            "config.yaml:1: agents.hide_older_models.claude: expected true or false, not \"sometimes\"",
        ]
    );
    // The removed Codex setting is ignored without a word.
    assert_eq!(
        rendered(&parse("agents: { hide_older_models: { codex: true } }")),
        Vec::<String>::new()
    );
}

#[test]
fn agent_presets_are_checked_against_their_harness() {
    let parsed = parse(
        "agents:\n  presets:\n    fast: { model: opus, effort: low }\n    \
         rev: { harness: codex }\n    bad: { harness: gpt, effort: max }\n    \
         odd: { harness: pi, model: nope }\n    \"a b\": {}\n    \
         new: { model: claude-mythos-6 }\n",
    );
    let presets = &parsed.config.as_ref().unwrap().agents.presets;
    // Claude's models are checked against those it lists when a preset
    // starts an agent; a name of the form it takes passes here.
    // A preset of a removed agent is left out without a word.
    assert_eq!(presets.keys().collect::<Vec<_>>(), ["fast", "new"]);
    assert_eq!(presets["fast"].model.as_deref(), Some("opus"));
    assert_eq!(rendered(&parsed).len(), 3, "{:?}", rendered(&parsed));
}

#[test]
fn editor_takes_a_file_template_and_where_it_runs() {
    let parsed = parse(
        "editor:\n  command: nvim\n  file: nvim +{line} {path}\n  in: split-right\n  keep: true\n  size: 90%\n",
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", rendered(&parsed));
    let editor = parsed.config.unwrap().editor;
    assert_eq!(editor.command.as_deref(), Some("nvim"));
    assert_eq!(editor.file.unwrap().words, ["nvim", "+{line}", "{path}"]);
    assert_eq!(editor.place, crate::Place::SplitRight);
    assert!(editor.keep);
    assert!(editor.size.is_some());

    // A channel's editor replaces the whole of it.
    let parsed = parse(
        "editor: { file: 'nvim {path}', in: split-down }\nchannels: { dev-x: { editor: zed } }\n",
    );
    let editor = parsed.config.unwrap().editor;
    assert_eq!(editor.command.as_deref(), Some("zed"));
    assert_eq!(editor.file, None);
    assert_eq!(editor.place, crate::Place::Auto);

    for (text, message) in [
        (
            "editor: { in: left }",
            "editor: in: expected one of auto, split-right, split-down, tab, popup, app, not \"left\"",
        ),
        (
            "editor: { file: 'nvim +{line}' }",
            "editor: file: the command needs {path} for the file",
        ),
        (
            "editor: { file: 'nvim {file}' }",
            "editor: file: unknown placeholder {file}",
        ),
        (
            "editor: { keep: 1 }",
            "editor: keep: expected true or false",
        ),
        ("editor: { wait: true }", "editor: wait: unknown key"),
    ] {
        let parsed = parse(text);
        let got = rendered(&parsed);
        assert!(
            got.len() == 1 && got[0].contains(message),
            "{text}: {got:?}"
        );
        // A wrong editor keeps the default.
        assert_eq!(parsed.config.unwrap().editor, crate::Editor::default());
    }
}

#[test]
fn show_writes_the_editor_as_set() {
    let row = |text: &str| {
        let parsed = parse(text);
        let shown = show(parsed.config.as_ref().unwrap(), &parsed);
        shown.into_iter().find(|s| s.key == "editor").unwrap().value
    };
    assert_eq!(row("editor: zed -n\n"), "zed -n");
    assert_eq!(
        row("editor: { file: 'nvim +{line} {path}', in: split-right }\n"),
        "{ file: \"nvim +{line} {path}\", in: split-right }"
    );
    assert!(row("").contains("$VISUAL or $EDITOR"), "{}", row(""));
    // What it writes reads back as the same editor.
    for text in [
        "editor: { file: 'nvim +{line} {path}', in: split-down, keep: true }\n",
        "editor: { command: 'code -n', file: \"e --x='a, b' \\\"#{path}\\\"\" }\n",
        "editor: { command: hx, size: big }\n",
    ] {
        let editor = config(text).editor;
        let again = config(&format!("editor: {}\n", row(text))).editor;
        assert_eq!(again, editor, "{text}");
    }
}

#[test]
fn the_status_bar_has_what_its_lists_name() {
    let layout = |text: &str| config(text).status_bar.layout();
    assert!(layout("").is_default());
    // No value is no list; an empty one is.
    assert!(layout("status_bar:\n  left:\n").is_default());
    assert_eq!(layout("status_bar: { left: [] }").left, []);

    let parsed = parse("status_bar:\n  left: [agents, 'my disk.py', ./clock]\n");
    assert_eq!(parsed.diagnostics, []);
    let config = parsed.config.as_ref().unwrap();
    let shown = show(config, &parsed);
    let value = |key| &shown.iter().find(|s| s.key == key).unwrap().value;
    assert_eq!(
        value("status_bar.left"),
        "[agents, \"my disk.py\", ./clock]"
    );
    assert_eq!(value("status_bar.right"), "[update, usage]");
    let not_a_list = parse("status_bar: { left: agents }\n");
    assert_eq!(
        rendered(&not_a_list),
        ["config.yaml:1: status_bar.left: expected a list, not a scalar"]
    );
    assert!(not_a_list.config.unwrap().status_bar.layout().is_default());
}

#[test]
fn a_wrong_name_in_the_status_bar_costs_only_itself() {
    let parsed = parse(
        "status_bar:\n  left:\n    - agents\n    - memroy\n    - a/b.sh\n    - disk.sh\n    \
         - agents\n  right:\n    - usage\n    - disk.sh\n    - [x]\n",
    );
    let layout = parsed.config.as_ref().unwrap().status_bar.layout();
    let names = |side: &[BarEntry]| show_entries(side);
    assert_eq!(names(&layout.left), "[agents, disk.sh]");
    assert_eq!(names(&layout.right), "[usage]");
    assert_eq!(parsed.source("status_bar.left"), Source::File);
    let problems = rendered(&parsed);
    assert_eq!(problems.len(), 5, "{problems:#?}");
    assert!(problems[0].starts_with(
        "config.yaml:4: status_bar.left: nothing is called \"memroy\": Rampant's own are connection,"
    ));
    assert!(problems[1].starts_with("config.yaml:5: status_bar.left: \"a/b.sh\" isn't"));
    assert_eq!(
        problems[2],
        "config.yaml:7: status_bar.left: agents is already in status_bar.left"
    );
    assert_eq!(
        problems[3],
        "config.yaml:10: status_bar.right: disk.sh is already in status_bar.left"
    );
    assert!(problems[4].starts_with("config.yaml:11: status_bar.right: expected a name such as"));

    // A channel's list replaces the file's for its side.
    let parsed = parse(
        "status_bar: { left: [a.sh], right: [b.sh] }\nchannels:\n  dev-x:\n    status_bar: { right: [a.sh] }\n",
    );
    assert_eq!(
        rendered(&parsed),
        ["config.yaml:4: channels.dev-x.status_bar.right: a.sh is already in status_bar.left"]
    );
}

#[test]
fn show_lists_every_key_with_its_source() {
    let parsed = parse("retention: { keep: 1h }\nchannels: { dev-x: { editor: zed } }\n");
    let shown = show(parsed.config.as_ref().unwrap(), &parsed);
    let line = |key: &str| shown.iter().find(|s| s.key == key).unwrap().clone();
    let documented = KEYS.iter().filter(|k| !UNDOCUMENTED.contains(&k.path));
    assert!(documented.zip(&shown).all(|(k, s)| k.path == s.key));
    assert_eq!(line("editor").value, "zed");
    assert_eq!(line("editor").source, Source::Channel);
    assert_eq!(line("retention.keep").value, "1h");
    assert_eq!(line("retention.keep").source, Source::File);
    assert_eq!(line("retention.prune_every").value, "10m");
    assert_eq!(line("ui.project_icons").value, "true");
    assert_eq!(line("ui.project_icons").source, Source::Default);
    assert_eq!(
        line("terminal.shell").value,
        "(the login shell, else /bin/zsh)"
    );
}

#[test]
fn show_lists_each_named_entry_with_its_source() {
    let parsed = parse(
        "popups:\n  p: { command: a }\n  q: { command: q, size: { width: 120, height: 30% } }\n\
         popup_sizes: { wide: { width: 100, height: 20 } }\n\
         keys:\n  prefix:\n    ctrl-y: popup p\n    ctrl-g: popup p --x\n    x: none\n\
         agents: { presets: { fast: { model: haiku } } }\n\
         profiles:\n  work: { env: { API_KEY: secret-value } }\n\
         channels:\n  dev-x:\n    popups:\n      p: { command: b }\n    keys:\n      prefix:\n        ctrl-y: none\n",
    );
    assert_eq!(parsed.diagnostics, []);
    let shown = show(parsed.config.as_ref().unwrap(), &parsed);
    let line = |key: &str| {
        let s = shown.iter().find(|s| s.key == key);
        let s = s.unwrap_or_else(|| panic!("no {key} in {shown:?}"));
        (s.value.as_str(), s.source)
    };
    assert_eq!(line("keys.prefix.ctrl-y"), ("none", Source::Channel));
    assert_eq!(line("keys.prefix.ctrl-g"), ("popup p --x", Source::File));
    assert_eq!(line("keys.prefix.x"), ("none", Source::File));
    assert_eq!(line("keys.prefix.c"), ("new-shell-tab", Source::Default));
    assert_eq!(
        line("keys.prefix_key"),
        (DEFAULT_PREFIX_KEY, Source::Default)
    );
    assert_eq!(
        line(if cfg!(not(target_os = "macos")) {
            "keys.direct.ctrl-shift-t"
        } else {
            "keys.direct.cmd-t"
        }),
        ("new-agent-tab", Source::Default)
    );
    assert_eq!(line("popups.p.command"), ("b", Source::Channel));
    assert_eq!(line("popups.p.size"), ("medium", Source::Channel));
    assert_eq!(line("popups.q.command"), ("q", Source::File));
    assert_eq!(
        line("popups.q.size"),
        ("{ width: 120, height: 30% }", Source::File)
    );
    assert_eq!(
        line("popup_sizes.wide"),
        ("{ width: 100, height: 20 }", Source::File)
    );
    assert_eq!(line("agents.presets.fast.model"), ("haiku", Source::File));
    assert_eq!(line("profiles.work.env"), ("[API_KEY]", Source::File));
    assert!(shown.iter().all(|s| !s.value.contains("secret-value")));
}

#[test]
fn durations_format_in_their_largest_whole_unit() {
    for (d, s) in [
        (Duration::from_secs(7 * 86_400), "7d"),
        (Duration::from_secs(5400), "90m"),
        (Duration::from_secs(90), "90s"),
        (Duration::from_millis(1500), "1500ms"),
        (Duration::ZERO, "0s"),
    ] {
        assert_eq!(format_duration(d), s);
    }
}

#[test]
fn keys_popups_and_sizes_are_read() {
    let parsed = parse(
        "popups:\n  files:\n    command: rampant-file-picker\n    size: 60%\n  add:\n    command: aven tui\n    size: { width: 120, height: 30% }\n    dir: worktree\n    paste: typed\n    title: add a task\n  big:\n    command: top\n    size: large\n\
         popup_sizes:\n  large: 70%\n  wide: { width: 100, height: 20 }\n\
         keys:\n  prefix_key: ctrl-space\n  prefix:\n    ctrl-f: popup files --zoxide\n    x: none\n    c: toggle-zoom\n  direct:\n    cmd-shift-e: popup add\n",
    );
    assert_eq!(rendered(&parsed), Vec::<String>::new());
    let c = parsed.config.unwrap();
    assert_eq!(c.keys.prefix_key.as_deref(), Some("ctrl-space"));
    assert_eq!(
        c.keys.prefix["ctrl-f"],
        KeyBinding::Popup {
            name: "files".into(),
            args: "--zoxide".into()
        }
    );
    assert_eq!(c.keys.prefix["x"], KeyBinding::None);
    assert_eq!(c.keys.direct.len(), 1);
    let files = &c.popups["files"];
    assert_eq!(files.size, SizeSpec::Dims(Dims::percent(60)));
    assert_eq!(files.dir, Dir::Pane);
    assert_eq!(files.paste, Paste::Paste);
    let add = &c.popups["add"];
    assert_eq!(
        add.size,
        SizeSpec::Dims(Dims {
            width: Dim::Cells(120),
            height: Dim::Percent(30)
        })
    );
    assert_eq!(add.dir, Dir::Worktree);
    assert_eq!(add.paste, Paste::Typed);
    assert_eq!(add.title.as_deref(), Some("add a task"));
    assert_eq!(files.title, None);
    assert_eq!(c.popups["big"].size, SizeSpec::Preset("large".into()));
    assert_eq!(c.popup_sizes["large"], Dims::percent(70));
}

#[test]
fn the_popup_shell_is_the_worktrees_or_globals_with_its_size() {
    {
        assert_eq!(
            config("").terminal.popup_size,
            SizeSpec::Preset(POPUP_SHELL_PRESET.into())
        );
        assert_eq!(
            config("terminal:\n  popup_size: large\n")
                .terminal
                .popup_size,
            SizeSpec::Preset("large".into())
        );
        assert_eq!(
            config("terminal: { popup_size: 90% }").terminal.popup_size,
            SizeSpec::Dims(Dims::percent(90))
        );
        assert_eq!(
            config("terminal: { popup_size: { width: 200, height: 85% } }")
                .terminal
                .popup_size,
            SizeSpec::Dims(Dims {
                width: Dim::Cells(200),
                height: Dim::Percent(85)
            })
        );
        // A channel's own size replaces the file's.
        let text = "terminal: { popup_size: 90% }\nchannels:\n  dev-x:\n    terminal: { popup_size: small }\n";
        assert_eq!(
            config(text).terminal.popup_size,
            SizeSpec::Preset("small".into())
        );
    }
    {
        assert_eq!(config("").terminal.popup_scope, PopupScope::Worktree);
        assert_eq!(
            config("terminal: { popup_scope: global }")
                .terminal
                .popup_scope,
            PopupScope::Global
        );
        // A channel's own scope replaces the file's.
        let text = "terminal: { popup_scope: global }\nchannels:\n  dev-x:\n    terminal: { popup_scope: worktree }\n";
        assert_eq!(config(text).terminal.popup_scope, PopupScope::Worktree);
    }
    {
        let c = config(
            "popups:\n  p: { command: a }\nkeys:\n  prefix:\n    ctrl-f: popup p\n    ctrl-y: popup p\n\
             channels:\n  dev-x:\n    popups:\n      p: { command: b }\n    keys:\n      prefix:\n        ctrl-f: none\n",
        );
        assert_eq!(c.popups["p"].command, "b");
        assert_eq!(c.keys.prefix["ctrl-f"], KeyBinding::None);
        assert!(c.keys.prefix.contains_key("ctrl-y"));
    }
}

#[test]
fn bad_keys_and_popups_are_errors_that_leave_the_default() {
    for (text, message) in [
        #[cfg(not(target_os = "macos"))]
        (
            "keys: { prefix_key: ctrl-v }",
            "keys.prefix_key: \"ctrl-v\" can't be the prefix: Rampant needs it",
        ),
        #[cfg(target_os = "macos")]
        (
            "keys: { prefix_key: cmd-v }",
            "keys.prefix_key: \"cmd-v\" can't be the prefix: Rampant needs it",
        ),
        (
            "keys: { prefix_key: f }",
            "keys.prefix_key: \"f\" would take a plain key as the prefix; use one with ctrl, alt or cmd",
        ),
        (
            "keys: { prefix: { x: bogus } }",
            "keys.prefix.x: expected a command, `popup <name>` or `none`, not \"bogus\"",
        ),
        (
            "keys: { prefix: { hyper-x: none } }",
            "keys.prefix.hyper-x: expected a key like ctrl-f or cmd-shift-e, not \"hyper-x\"",
        ),
        (
            "keys: { prefix: { ctrl-f: popup nope } }",
            "keys.prefix.ctrl-f: no popup named \"nope\"",
        ),
        (
            "popups: { a: { size: 60% } }",
            "popups.a: a popup needs a command",
        ),
        (
            "popups: { a: { command: null, size: 60% } }",
            "popups.a: a popup needs a command",
        ),
        (
            "popups: { a: { command: x, size: 120% } }",
            "popups.a.size: expected a size like 60% or 120 cells, not \"120%\"",
        ),
        (
            "popups: { a: { command: x, size: { width: 5 } } }",
            "popups.a.size: a size needs both width and height",
        ),
        (
            "popups: { a: { command: x, paste: sometimes } }",
            "popups.a.paste: expected paste or typed, not \"sometimes\"",
        ),
        ("popups: [a]", "popups: expected a mapping, not a list"),
    ] {
        let parsed = parse(text);
        let c = parsed.config.as_ref().unwrap();
        assert_eq!(c.keys, Keys::default(), "{text}");
        assert!(
            rendered(&parsed).iter().any(|d| d.ends_with(message)),
            "{text}: {:?}",
            rendered(&parsed)
        );
    }
}

#[test]
fn a_pane_key_warns_but_rebinding_a_built_in_is_quiet() {
    let paste = if cfg!(not(target_os = "macos")) {
        "ctrl-v"
    } else {
        "cmd-v"
    };
    let parsed = parse(&format!(
        "popups: {{ p: {{ command: x }} }}\nkeys:\n  direct:\n    {paste}: popup p\n    cmd-k: popup p\n    cmd-shift-e: popup p\n"
    ));
    let c = parsed.config.as_ref().unwrap();
    assert_eq!(c.keys.direct.len(), 3);
    assert!(!parsed.has_errors());
    let warnings = rendered(&parsed);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&format!("keys.direct.{paste}")));
}

#[test]
fn keys_report_lines_and_suggest_commands() {
    {
        let parsed = parse(
            "keys:\n  prefix:\n    y: choose-window\n    w: none\n  direct:\n    shift-cmd-e: toggle-changes\n",
        );
        let keys = parsed.config.unwrap().keys;
        assert_eq!(keys.line_of(false, "y"), Some(3));
        assert_eq!(keys.line_of(false, "w"), Some(4));
        // However the key is spelled.
        assert_eq!(keys.line_of(true, "cmd-shift-e"), Some(6));
        assert_eq!(keys.line_of(true, "cmd-d"), None);
        assert_eq!(keys.line_of(false, "n"), None);
    }
    {
        let parsed = parse("keys:\n  prefix:\n    b: toggle-chnages\n");
        assert_eq!(
            rendered(&parsed),
            [
                "config.yaml:3: keys.prefix.b: expected a command, `popup <name>` or `none`, \
                 not \"toggle-chnages\"; did you mean toggle-changes?"
            ]
        );
    }
    {
        // A command the terminal UI dropped is skipped without a word.
        let parsed =
            parse("keys:\n  prefix:\n    b: inspect-device\n  direct:\n    cmd-m: annotate-page\n");
        assert!(rendered(&parsed).is_empty());
        let keys = parsed.config.unwrap().keys;
        assert_eq!(keys.line_of(false, "b"), None);
        assert_eq!(keys.line_of(true, "cmd-m"), None);
    }
}

#[test]
fn a_direct_key_that_is_the_prefix_key_is_dropped() {
    let parsed = parse(
        "keys:\n  prefix_key: ctrl-f\n  direct:\n    ctrl-f: split-right\n    cmd-j: split-down\n",
    );
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:4: keys.direct.ctrl-f: is the prefix key; bind it under keys.prefix, \
          or change keys.prefix_key"
        ]
    );
    let keys = parsed.config.unwrap().keys;
    assert!(!keys.direct.contains_key("ctrl-f"));
    assert_eq!(keys.line_of(true, "ctrl-f"), None);
    assert!(keys.direct.contains_key("cmd-j"));
    // Under another prefix key, ctrl-f is free.
    let parsed = parse("keys:\n  prefix_key: ctrl-space\n  direct:\n    ctrl-f: split-right\n");
    assert!(!parsed.has_errors());
}

#[test]
fn a_direct_ctrl_or_alt_key_without_cmd_warns() {
    let parsed = parse(
        "keys:\n  direct:\n    ctrl-l: split-right\n    alt-x: split-down\n    ctrl-cmd-x: split-down\n    alt-cmd-x: split-down\n    ctrl-y: none\n    ctrl-alt-l: split-down\n",
    );
    assert!(!parsed.has_errors());
    if cfg!(not(target_os = "macos")) {
        assert_eq!(rendered(&parsed).len(), 3);
        assert!(
            rendered(&parsed)
                .iter()
                .all(|w| w.contains("while a terminal has focus"))
        );
        return;
    }
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:3: warning: keys.direct.ctrl-l: doesn't work while a terminal has \
             focus, which keeps ⌃ keys, and takes ⌃L from the composer; a key with cmd does \
             neither",
            "config.yaml:4: warning: keys.direct.alt-x: doesn't work while a terminal has \
             focus, which keeps ⌥ keys; a key with cmd does",
            "config.yaml:8: warning: keys.direct.ctrl-alt-l: doesn't work while a terminal has \
             focus, which keeps ⌃ keys, and takes ⌃⌥L from the composer; a key with cmd does \
             neither",
        ]
    );
}

#[test]
fn one_key_written_two_ways_warns_and_the_later_wins() {
    let parsed = parse(
        "keys:\n  direct:\n    cmd-shift-e: split-right\n    shift-cmd-e: split-down\n    cmd-j: none\n    cmd-j: none\n",
    );
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:4: warning: keys.direct.shift-cmd-e: is the same key as \
          keys.direct.cmd-shift-e (line 3); this line wins"
        ]
    );
    let keys = parsed.config.unwrap().keys;
    assert_eq!(keys.direct.len(), 2);
    assert_eq!(
        keys.direct["shift-cmd-e"],
        KeyBinding::Command("split-down".into())
    );
    assert_eq!(keys.line_of(true, "cmd-shift-e"), Some(4));
}

#[test]
fn problems_list_errors_first_then_by_line() {
    let parsed = parse(
        "keys:\n  direct:\n    ctrl-l: split-right\n    cmd-j: nope\n  prefix:\n    b: none\n    c: nah\n",
    );
    let lines: Vec<_> = parsed
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.line))
        .collect();
    assert_eq!(
        lines,
        [
            (Severity::Error, Some(4)),
            (Severity::Error, Some(7)),
            (Severity::Warning, Some(3)),
        ]
    );
}

/// Ghostty's files under `home` and `xdg` only, without bundled themes.
fn env(home: &Path, xdg: &Path) -> ghostty::Env {
    ghostty::Env {
        home: home.to_owned(),
        xdg: xdg.to_owned(),
        theme_dirs: Vec::new(),
    }
}

fn from_home(home: &Path) -> Parsed {
    load_with_env(
        &home.join("config.yaml"),
        "dev-x",
        home,
        &env(home, &home.join("xdg")),
        Themes::default(),
    )
}

#[test]
fn titles_default_to_haiku_or_take_a_harness_and_model() {
    {
        let c = Config::default();
        assert!(c.titles.generate);
        assert_eq!(c.titles.harness, None);
        assert_eq!(c.titles.candidates(), Titles::HARNESSES);
        assert_eq!(c.titles.model(Harness::Claude), Some("haiku"));
        assert_eq!(c.titles.model(Harness::Pi), None);
        let c = config("titles: { generate: false, model: claude-haiku-5-5 }\n");
        assert!(!c.titles.generate);
        assert_eq!(c.titles.model(Harness::Claude), Some("claude-haiku-5-5"));
        assert_eq!(
            config("titles: { model: '  ' }\n")
                .titles
                .model(Harness::Claude),
            Some("haiku")
        );
        assert_eq!(
            config("titles: { model: '--help' }\n")
                .titles
                .model(Harness::Claude),
            Some("haiku")
        );
    }
    {
        let c = config("titles: { harness: pi, model: gpt-6-luna }\n");
        assert_eq!(c.titles.model(Harness::Pi), Some("gpt-6-luna"));
        let c = config("titles: { harness: pi }\n");
        assert_eq!(c.titles.harness, Some(Harness::Pi));
        assert_eq!(c.titles.model(Harness::Pi), None);
        // A removed agent leaves it unset, without a word.
        let parsed = parse("titles: { harness: agy }\n");
        assert_eq!(parsed.config.as_ref().unwrap().titles.harness, None);
        assert_eq!(rendered(&parsed), Vec::<String>::new());
        let parsed = parse("titles: { harness: gpt }\n");
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:1: titles.harness: expected claude or pi, not \"gpt\""]
        );
    }
}

#[test]
fn idle_stop_auto_continue_and_keep_awake_are_on_by_default() {
    let c = Config::default();
    assert_eq!(c.agents.idle_stop, Some(Duration::from_secs(3600)));
    assert!(c.agents.auto_continue);
    assert_eq!(c.power.keep_awake, KeepAwake::WhileWorking);

    let c =
        config("agents: { idle_stop: off, auto_continue: false }\npower: { keep_awake: off }\n");
    assert_eq!(c.agents.idle_stop, None);
    assert!(!c.agents.auto_continue);
    assert_eq!(c.power.keep_awake, KeepAwake::Off);
    assert_eq!(
        config("agents: { idle_stop: 20m }\n").agents.idle_stop,
        Some(Duration::from_secs(1200))
    );

    let parsed = parse("agents: { idle_stop: soon }\npower: { keep_awake: always }\n");
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:1: agents.idle_stop: expected a duration like 7d, 10m or 30s, not \"soon\"",
            "config.yaml:2: power.keep_awake: expected while_working or off, not \"always\"",
        ]
    );
}

#[test]
fn the_sidebar_lists_no_outside_processes_by_default() {
    use crate::OutsideProcesses;
    let c = Config::default();
    assert_eq!(c.sidebar.outside_processes, OutsideProcesses::None);
    for (text, want) in [
        ("all", OutsideProcesses::All),
        ("none", OutsideProcesses::None),
    ] {
        let c = config(&format!("sidebar: {{ outside_processes: {text} }}\n"));
        assert_eq!(c.sidebar.outside_processes, want);
    }
    for text in ["some", "notable"] {
        let parsed = parse(&format!("sidebar: {{ outside_processes: {text} }}\n"));
        assert_eq!(
            rendered(&parsed),
            [format!(
                "config.yaml:1: sidebar.outside_processes: expected all or none, not \"{text}\""
            )]
        );
        assert_eq!(
            parsed.config.unwrap().sidebar.outside_processes,
            OutsideProcesses::None
        );
    }
}

#[test]
fn project_icons_have_a_size_within_bounds() {
    let size = |value: &str| {
        let parsed = parse(&format!("ui: {{ project_icon_size: {value} }}\n"));
        let size = parsed.config.as_ref().unwrap().ui.project_icon_size;
        (size, parsed.diagnostics)
    };
    assert_eq!(config("").ui.project_icon_size, 18);
    for good in [14, 22, 28] {
        assert_eq!(size(&good.to_string()), (good, vec![]));
    }
    for bad in ["13", "29", "300", "-1", "20.5", "big", "[20]"] {
        let (size, diagnostics) = size(bad);
        assert_eq!(size, 18, "{bad}");
        assert_eq!(diagnostics.len(), 1, "{bad}");
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert_eq!(
            diagnostics[0].key.as_deref(),
            Some("ui.project_icon_size"),
            "{bad}"
        );
        let expected = "expected an icon size from 14 to 28, not ";
        assert!(diagnostics[0].message.starts_with(expected), "{bad}");
    }
}

#[test]
fn an_undocumented_key_is_shown_only_where_the_file_sets_it() {
    for key in UNDOCUMENTED {
        assert!(KEYS.iter().any(|k| k.path == *key), "{key}");
    }
    let key = "ui.project_icon_size";
    let lists = |text: &str| {
        let parsed = parse(text);
        let config = parsed.config.as_ref().unwrap();
        (
            show(config, &parsed).iter().any(|s| s.key == key),
            settings(config, &parsed).iter().any(|s| s.key == key),
        )
    };
    assert_eq!(lists(""), (false, false));
    assert_eq!(lists("ui: { project_icon_size: 22 }\n"), (true, false));
}

#[test]
fn the_sidebar_sorts_manually_by_default() {
    use crate::SidebarSort;
    assert_eq!(Config::default().sidebar.sort, SidebarSort::Manual);
    for (text, want) in [
        ("manual", SidebarSort::Manual),
        ("activity", SidebarSort::Activity),
    ] {
        assert_eq!(
            config(&format!("sidebar: {{ sort: {text} }}\n"))
                .sidebar
                .sort,
            want
        );
    }
    let parsed = parse("sidebar: { sort: recent }\n");
    assert_eq!(
        rendered(&parsed),
        ["config.yaml:1: sidebar.sort: expected manual or activity, not \"recent\""]
    );
    assert_eq!(parsed.config.unwrap().sidebar.sort, SidebarSort::Manual);
}

#[test]
fn hidden_sources_default_to_consult_llm_and_read_both_harness_forms() {
    let home = Path::new(HOME);
    let none = |_: &str| None;
    let defaults = Config::default().history.hidden_sources(none, home);
    assert_eq!(
        defaults[0].path,
        Path::new(HOME).join(".local/state/consult-llm/sessions/history.jsonl")
    );
    assert!(!defaults[0].dir);
    assert_eq!(
        defaults[1].path,
        Path::new(HOME).join(".local/state/consult-llm/sessions/active")
    );
    assert!(defaults[1].dir);
    let state = |v: &str| (v == "XDG_STATE_HOME").then(|| OsString::from(HOME));
    let moved = Config::default().history.hidden_sources(state, home);
    assert_eq!(
        moved[0].path,
        home.join("consult-llm/sessions/history.jsonl")
    );
    assert_eq!(moved[1].path, home.join("consult-llm/sessions/active"));

    let c = config(
        "history:\n  hidden_sources:\n\
         \x20   - path: ~/a.jsonl\n      id_field: sid\n      harness: claude\n\
         \x20   - path: ~/b.jsonl\n      id_field: tid\n      harness_field: kind\n\
         \x20     harness_values: { cx: pi }\n\
         \x20   - path: ~/c.jsonl\n      id_field: tid\n      harness_field: h\n\
         \x20   - dir: ~/runs\n      id_field: sid\n      harness: pi\n",
    );
    let sources = c.history.hidden_sources(none, home);
    assert_eq!(sources.len(), 4);
    assert_eq!(sources[0].path, Path::new(HOME).join("a.jsonl"));
    assert!(!sources[0].dir);
    assert_eq!(sources[3].path, Path::new(HOME).join("runs"));
    assert!(sources[3].dir);
    assert_eq!(
        sources[3].render(),
        format!(
            "{{dir: {}, id_field: sid, harness: pi}}",
            home.join("runs").display()
        )
    );
    let line = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    assert_eq!(
        sources[0].session_of(&line(r#"{"sid":"abc"}"#)),
        Some((Harness::Claude, "abc".into()))
    );
    assert_eq!(
        sources[1].session_of(&line(r#"{"kind":"cx","tid":"t1"}"#)),
        Some((Harness::Pi, "t1".into()))
    );
    assert_eq!(
        sources[1].session_of(&line(r#"{"kind":"api","tid":"t1"}"#)),
        None
    );
    assert_eq!(
        sources[1].session_of(&line(r#"{"kind":"cx","tid":""}"#)),
        None
    );
    assert_eq!(sources[1].session_of(&line(r#"{"kind":"cx"}"#)), None);
    assert_eq!(
        sources[2].session_of(&line(r#"{"h":"pi","tid":"p"}"#)),
        Some((Harness::Pi, "p".into()))
    );
    assert_eq!(
        sources[2].session_of(&line(r#"{"h":"pi_cli","tid":"p"}"#)),
        None
    );
    assert!(
        config("history:\n  hidden_sources: []\n")
            .history
            .hidden_sources(none, home)
            .is_empty()
    );
}

#[test]
fn a_bad_hidden_source_is_an_error_that_keeps_the_default() {
    for (text, message) in [
        (
            "- {path: rel.jsonl, id_field: x, harness: claude}",
            "absolute path",
        ),
        ("- {path: ~/a, harness: claude}", "id_field is missing"),
        ("- {id_field: x, harness: claude}", "path or dir is missing"),
        (
            "- {path: ~/a, dir: ~/b, id_field: x, harness: claude}",
            "expected one path or dir",
        ),
        (
            "- {path: ~/a, id_field: x}",
            "expected harness or harness_field",
        ),
        (
            "- {path: ~/a, id_field: x, harness: gpt}",
            "expected one of",
        ),
        (
            "- {path: ~/a, id_field: x, harness: pi, harness_field: y}",
            "can't be set",
        ),
        (
            "- {path: ~/a, id_field: x, harness: pi, extra: 1}",
            "unknown key",
        ),
    ] {
        let parsed = parse(&format!("history:\n  hidden_sources:\n    {text}\n"));
        let out = rendered(&parsed).join("\n");
        assert!(out.contains(message), "{text}: {out}");
        assert!(out.contains("history.hidden_sources"), "{out}");
        assert_eq!(parsed.config.unwrap().history.hidden_sources, None);
    }
}

fn profiles(c: &Config) -> &[Profile] {
    c.profiles.as_deref().expect("profiles configured")
}

fn ids(c: &Config) -> Vec<&str> {
    profiles(c).iter().map(|p| p.id.as_str()).collect()
}

#[test]
fn profiles_are_read_with_defaults_and_home_expanded() {
    let parsed = parse(
        "profiles:\n  personal:\n    roots: [~/code]\n  work:\n    label: Acme Corp\n    color: '#AABBCC'\n    roots: [~/work, ~/w]\n    claude_dir: ~/.claude-work\n    pi_dir: ~/.pi-work/agent\n    codex_dir: ~/.codex-work\n    gh_config_dir: ~/.gh-work\n    env: { GEMINI_API_KEY: k, EMPTY: }\n    agy: false\n    codex: false\n    opencode: false\n    default: true\n",
    );
    let c = parsed.config.clone().unwrap();
    let [personal, work] = profiles(&c) else {
        panic!("{:?}", c.profiles)
    };
    assert_eq!(personal.id, "personal");
    assert_eq!(personal.label, "Personal");
    assert_eq!(personal.roots, [Path::new(HOME).join("code")]);
    assert_eq!(personal.claude_dir, Path::new(HOME).join(".claude"));
    assert_eq!(personal.pi_dir, Path::new(HOME).join(".pi/agent"));
    assert_eq!(personal.gh_config_dir, None);
    assert!(!personal.default);
    assert_eq!(work.label, "Acme Corp");
    assert_eq!(work.color, "#aabbcc");
    assert_ne!(personal.color, work.color);
    assert_eq!(
        work.roots,
        [Path::new(HOME).join("work"), Path::new(HOME).join("w")]
    );
    assert_eq!(work.claude_dir, Path::new(HOME).join(".claude-work"));
    assert_eq!(work.gh_config_dir, Some(Path::new(HOME).join(".gh-work")));
    assert_eq!(work.env["GEMINI_API_KEY"], "k");
    assert_eq!(work.env["EMPTY"], "");
    assert!(work.default);
    assert_eq!(default_profile(profiles(&c)).unwrap().id, "work");
    assert!(!parsed.has_errors(), "{:?}", rendered(&parsed));
    // Set directories that don't exist warn, on their own line; unset
    // ones are a harness not used.
    let shown = rendered(&parsed);
    assert!(
        shown.contains(&format!("config.yaml:8: warning: profiles.work.claude_dir: {} doesn't exist; sign in there once, rampant doesn't create it", work.claude_dir.display())),
        "{shown:?}"
    );
    assert!(
        !shown.iter().any(|d| d.contains("profiles.personal.")),
        "{shown:?}"
    );
    // The removed agents' keys are ignored without a word.
    assert!(!shown.iter().any(|d| d.contains("codex")), "{shown:?}");
    // Values stay out of debug output.
    assert!(!format!("{work:?}").contains("\"k\""));
}

#[test]
fn profile_capabilities_and_rule_of_two_are_read() {
    use crate::{Capabilities, RuleOfTwo, Secrets};
    let parsed = parse(
        "agents:\n  rule_of_two: refuse\nprofiles:\n  a:\n    capabilities: { untrusted_input: false, secrets: [GH_TOKEN], external_actions: true }\n  b:\n    capabilities: { secrets: false }\n  c: {}\n",
    );
    assert!(!parsed.has_errors(), "{:?}", rendered(&parsed));
    let c = parsed.config.clone().unwrap();
    assert_eq!(c.agents.rule_of_two, RuleOfTwo::Refuse);
    let [a, b, cc] = profiles(&c) else { panic!() };
    assert_eq!(
        a.capabilities,
        Capabilities {
            declared: true,
            untrusted_input: Some(false),
            secrets: Some(Secrets::Named(vec!["GH_TOKEN".into()])),
            external_actions: Some(true),
        }
    );
    assert_eq!(b.capabilities.secrets, Some(Secrets::Flag(false)));
    assert_eq!(cc.capabilities, Capabilities::default());
    assert!(b.capabilities.declared && !cc.capabilities.declared);
    assert_eq!(config("").agents.rule_of_two, RuleOfTwo::Warn);
    for bad in [
        "agents:\n  rule_of_two: maybe\n",
        "profiles:\n  a:\n    capabilities: { secret: true }\n",
        "profiles:\n  a:\n    capabilities: { secrets: some }\n",
    ] {
        assert!(parse(bad).has_errors(), "{bad}");
    }
}

#[test]
fn a_lone_profile_is_the_default_and_several_need_one() {
    let c = config("profiles:\n  solo:\n");
    assert!(profiles(&c)[0].default);
    let parsed = parse("profiles:\n  a: {}\n  b: {}\n");
    let c = parsed.config.clone().unwrap();
    assert!(profiles(&c)[0].default && !profiles(&c)[1].default);
    assert!(
        rendered(&parsed)
            .iter()
            .any(|d| d.contains("no profile has default: true; a is"))
    );
    let parsed = parse("profiles: { a: {}, b: { default: true }, c: { default: true } }\n");
    let c = parsed.config.clone().unwrap();
    let defaults: Vec<_> = profiles(&c)
        .iter()
        .filter(|p| p.default)
        .map(|p| &p.id)
        .collect();
    assert_eq!(defaults, ["b"]);
    assert!(parsed.has_errors());
}

#[test]
fn profiles_in_error_or_replaced_are_left_out() {
    {
        let parsed = parse(
            "profiles:\n  good: { default: true }\n  bad:\n    claude_dir: relative\n  env:\n    env: { CLAUDE_CONFIG_DIR: /x, OK: y }\n  rampant:\n    env: { RAMPANT_PROFILE: x }\n  'no way': {}\n  typo:\n    claud_dir: /x\n  nul:\n    env: { K: \"a\\0b\" }\n  good: {}\n",
        );
        let c = parsed.config.clone().unwrap();
        assert_eq!(ids(&c), ["good"]);
        let shown = rendered(&parsed);
        for expected in [
            "profiles.bad.claude_dir: expected an absolute directory",
            "profiles.bad: this profile isn't applied until its errors are fixed",
            "profiles.env.env.CLAUDE_CONFIG_DIR: is set with the profile's claude_dir",
            "profiles.rampant.env.RAMPANT_PROFILE: is rampant's own",
            "a profile's id is letters",
            "profiles.typo.claud_dir: unknown key",
            "profiles.nul.env.K: a variable can't hold a NUL",
            "profiles.good: is a profile already",
        ] {
            assert!(
                shown.iter().any(|d| d.contains(expected)),
                "{expected}: {shown:?}"
            );
        }
    }
    {
        let c = config("profiles:\n  bad:\n    claude_dir: relative\n");
        assert_eq!(c.profiles, Some(Vec::new()));
    }
    {
        let parsed = parse(
            "profiles:\n  a: { claude_dir: ~/nope }\n  b: { default: true }\nchannels:\n  dev-x:\n    profiles:\n      c: {}\n",
        );
        let c = parsed.config.clone().unwrap();
        assert_eq!(ids(&c), ["c"]);
        // The replaced profiles' directories aren't checked.
        assert!(parsed.diagnostics.is_empty(), "{:?}", rendered(&parsed));
    }
}

#[test]
fn profiles_can_share_default_and_explicit_directories_without_warnings() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("shared")).unwrap();
    let parsed = super::parse(
        "profiles:
  personal: { default: true, claude_dir: ~/shared }
  client: { claude_dir: ~/shared }
",
        "dev-x",
        home.path(),
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", rendered(&parsed));
}

#[test]
fn prefix_sequences_are_checked_and_replaced() {
    {
        let parsed =
            parse("keys:\n  prefix:\n    g d: toggle-zoom\n  direct:\n    cmd-g d: split-down\n");
        assert_eq!(
            rendered(&parsed),
            [
                "config.yaml:5: keys.direct.cmd-g d: a direct key is one key; sequences go under keys.prefix"
            ]
        );
        let keys = parsed.config.unwrap().keys;
        assert!(keys.prefix.contains_key("g d"));
        assert_eq!(keys.line_of(false, "g d"), Some(3));
        let parsed = parse("keys:\n  prefix:\n    g d x: toggle-zoom\n");
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:3: keys.prefix.g d x: expected one key or two, like a c, not \"g d x\""]
        );
    }
    {
        let parsed =
            parse("keys:\n  prefix:\n    g: toggle-zoom\n    g d: split-down\n    g x: none\n");
        assert_eq!(
            rendered(&parsed),
            [
                "config.yaml:4: keys.prefix.g d: never runs: g is bound alone (line 3), \
                 so it runs before a key can follow"
            ]
        );
        let keys = parsed.config.unwrap().keys;
        assert!(!keys.prefix.contains_key("g d"));
        assert!(keys.prefix.contains_key("g"));
        // A key dropped for another error leaves its sequences be.
        let parsed = parse("keys:\n  prefix:\n    g: popup nope\n    g d: split-down\n");
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:3: keys.prefix.g: no popup named \"nope\""]
        );
        assert!(parsed.config.unwrap().keys.prefix.contains_key("g d"));
    }
    {
        let c = config(
            "keys:\n  prefix:\n    g d: split-down\n    h: split-right\n\
             channels:\n  dev-x:\n    keys:\n      prefix:\n        g: toggle-zoom\n        h x: split-down\n",
        );
        let keys: Vec<&str> = c.keys.prefix.keys().map(String::as_str).collect();
        assert_eq!(keys, ["g", "h x"]);
    }
}

#[test]
fn a_prefix_key_of_none_unbinds_but_keeps_prefix_entries() {
    {
        let parsed = parse("keys:\n  prefix_key: none\n  prefix:\n    f: toggle-zoom\n");
        assert!(!parsed.has_errors());
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:4: warning: keys.prefix.f: has no effect while prefix_key is none"]
        );
    }
    {
        let parsed = parse("keys:\n  prefix_key: none\n  prefix:\n    x: toggle-zoom\n");
        let keys = parsed.config.unwrap().keys;
        assert_eq!(keys.prefix_key, None);
        assert!(keys.prefix_bindings().is_empty());
        assert!(keys.prefix.contains_key("x"));
        // A direct ctrl-f is free: nothing is armed by it.
        assert!(
            !parse("keys:\n  prefix_key: none\n  direct:\n    ctrl-f: split-right\n").has_errors()
        );
    }
}

#[test]
fn composer_keys_are_read_and_checked() {
    let parsed = parse(
        "keys:\n  composer:\n    enter: none\n    cmd-enter: send\n    alt-cmd-enter: steer\n",
    );
    assert_eq!(rendered(&parsed), Vec::<String>::new());
    let keys = parsed.config.unwrap().keys;
    let bound = keys.composer_bindings();
    let has = |k: &str, c: &str| bound.contains(&(k.to_owned(), KeyBinding::Command(c.to_owned())));
    assert!(!bound.iter().any(|(k, _)| k == "enter"));
    assert!(has("cmd-enter", "send") && has("alt-cmd-enter", "steer"));
    assert!(
        has(
            if cfg!(not(target_os = "macos")) {
                "ctrl-s"
            } else {
                "cmd-s"
            },
            "stash-draft"
        ) && has("escape", "stop")
    );
    for (text, message) in [
        (
            "keys:\n  composer:\n    x: send\n",
            "config.yaml:3: keys.composer.x: \"x\" types in the text field; use one with ctrl, alt or cmd",
        ),
        #[cfg(not(target_os = "macos"))]
        (
            "keys:\n  composer:\n    ctrl-v: send\n",
            "config.yaml:3: keys.composer.ctrl-v: \"ctrl-v\" can't be rebound: the text field needs it",
        ),
        #[cfg(target_os = "macos")]
        (
            "keys:\n  composer:\n    cmd-v: send\n",
            "config.yaml:3: keys.composer.cmd-v: \"cmd-v\" can't be rebound: the text field needs it",
        ),
        (
            "keys:\n  composer:\n    cmd-enter: split-right\n",
            "config.yaml:3: keys.composer.cmd-enter: expected send, steer, stash-draft, edit-queued, stop, cycle-agent, increase-effort, decrease-effort or `none`, not \"split-right\"",
        ),
    ] {
        assert_eq!(rendered(&parse(text)), [message], "{text}");
    }
}

#[test]
fn agent_order_lists_each_harness_once_or_is_left_unset() {
    assert_eq!(config("").agents.order, None);
    assert_eq!(
        config("agents: { order: [pi, claude] }\n").agents.order,
        Some(vec![Harness::Pi, Harness::Claude])
    );
    // Removed agents are skipped; a list of only them is left unset.
    assert_eq!(
        config("agents: { order: [codex, claude, agy] }\n")
            .agents
            .order,
        Some(vec![Harness::Claude])
    );
    let only_removed = parse("agents: { order: [codex, opencode] }\n");
    assert_eq!(only_removed.config.as_ref().unwrap().agents.order, None);
    assert_eq!(rendered(&only_removed), Vec::<String>::new());
    for (text, message) in [
        ("[pi, gpt]", "not \"gpt\""),
        ("[pi, pi]", "pi is listed twice"),
        ("[]", "expected at least one agent"),
        ("codex", "expected a list of claude or pi"),
    ] {
        let yaml = format!("agents: {{ order: {text} }}\n");
        let parsed = parse(&yaml);
        assert!(
            rendered(&parsed)
                .iter()
                .any(|d| d.contains("agents.order") && d.contains(message)),
            "{text}: {:?}",
            rendered(&parsed)
        );
        assert_eq!(parsed.config.unwrap().agents.order, None, "{text}");
    }
}

#[test]
fn scripts_bind_only_personal_names_without_arguments() {
    let parsed = parse(
        "scripts:\n  dev: {command: x}\n  bad: {command: ' '}\nkeys:\n  prefix:\n    d: script dev\n    b: script bad\n  direct:\n    cmd-d: script dev\n    cmd-y: script dev extra\nchannels:\n  dev-x:\n    scripts:\n      dev: {command: y}\n",
    );
    let issues = rendered(&parsed).join("\n");
    assert!(
        issues.contains("no script named")
            && issues.contains("script <name>")
            && issues.contains("empty string"),
        "{issues}"
    );
    let cfg = parsed.config.unwrap();
    assert_eq!(
        cfg.scripts["dev"],
        Script {
            title: "dev".into(),
            command: "y".into()
        }
    );
    assert_eq!(cfg.keys.prefix["d"], KeyBinding::Script("dev".into()));
    assert_eq!(cfg.keys.direct["cmd-d"], cfg.keys.prefix["d"]);
    assert!(!cfg.keys.prefix.contains_key("b"));
    assert!(!cfg.keys.direct.contains_key("cmd-y"));
}

#[test]
fn theme_types_parse_format_and_resolve() {
    let fold = |label: &str| {
        let label = label.to_lowercase().replace('é', "e");
        label.replace(' ', "-").replace('\'', "")
    };
    for (at, &id) in ThemeId::ALL.iter().enumerate() {
        let slug = id.as_str();
        if id == ThemeId::Default {
            assert_eq!((at, slug, id.label()), (0, "default", "Default Dark"));
        } else {
            assert_eq!(slug, fold(id.label()), "a theme is called by its name");
        }
        assert_eq!(id.to_string(), slug);
        assert_eq!(id.is_default(), id == ThemeId::Default);
        assert_eq!(ThemeId::parse(slug), Some(id));
        assert!(!id.is_custom());

        let setting = ThemeSetting::Fixed(id);
        assert_eq!(setting.as_str(), slug);
        assert_eq!(setting.to_string(), slug);
        assert_eq!(setting.label(), id.label());
        assert_eq!(setting.is_default(), id.is_default());
        assert_eq!(ThemeSetting::parse(slug), Some(setting));
        for dark in [false, true] {
            let resolved =
                setting.resolve(dark, ThemeId::CatppuccinLatte, ThemeId::CatppuccinMocha);
            assert_eq!(resolved, id);
        }
    }
    // By name after the default, which also has each only once.
    let names: Vec<_> = (ThemeId::ALL[1..].iter())
        .map(|id| fold(id.label()))
        .collect();
    assert!(names.is_sorted_by(|a, b| a < b), "{names:?}");
    assert!(ThemeId::CatppuccinMocha.is_dark());
    assert!(!ThemeId::CatppuccinLatte.is_dark());

    assert_eq!(ThemeId::default(), ThemeId::Default);
    assert_eq!(
        ThemeSetting::default(),
        ThemeSetting::Fixed(ThemeId::Default)
    );
    assert_eq!(ThemeSetting::ALL.len(), ThemeId::ALL.len() + 1);
    assert_eq!(
        ThemeSetting::ALL[..2],
        [ThemeSetting::default(), ThemeSetting::System]
    );
    let after = ThemeSetting::ALL[2..].iter().copied();
    assert!(after.eq(ThemeId::ALL[1..].iter().map(|&id| ThemeSetting::Fixed(id))));

    assert_eq!(ThemeSetting::System.as_str(), "system");
    assert_eq!(ThemeSetting::System.to_string(), "system");
    assert_eq!(ThemeSetting::System.label(), "Follow system");
    assert!(!ThemeSetting::System.is_default());
    assert_eq!(ThemeSetting::parse("system"), Some(ThemeSetting::System));
    assert_eq!(
        ThemeSetting::System.resolve(false, ThemeId::CatppuccinLatte, ThemeId::CatppuccinMocha),
        ThemeId::CatppuccinLatte
    );
    assert_eq!(
        ThemeSetting::System.resolve(true, ThemeId::CatppuccinLatte, ThemeId::CatppuccinMocha),
        ThemeId::CatppuccinMocha
    );

    for bad in [
        "",
        "unknown",
        "Default",
        "catppuccin-frappé",
        "mocha",
        "solarized",
        "github",
        "gruvbox",
        "rosé-pine",
    ] {
        assert_eq!(ThemeId::parse(bad), None, "{bad}");
        assert_eq!(ThemeSetting::parse(bad), None, "{bad}");
    }
    assert_eq!(ThemeId::parse("system"), None);
}

#[test]
fn theme_keys_parse_override_and_diagnose() {
    // Defaults
    let defaults = config("");
    assert_eq!(defaults.ui.theme, ThemeSetting::Fixed(ThemeId::Default));
    assert_eq!(defaults.ui.light_theme, ThemeId::CatppuccinLatte);
    assert_eq!(defaults.ui.dark_theme, ThemeId::Default);

    // All valid slugs for ui.theme
    for &expected in ThemeSetting::ALL {
        let slug = expected.as_str();
        let parsed = parse(&format!("ui:\n  theme: {slug}\n"));
        assert!(
            parsed.diagnostics.is_empty(),
            "{slug}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.config.unwrap().ui.theme, expected, "{slug}");
    }

    // All valid built-in slugs for ui.light_theme and ui.dark_theme
    for &id in ThemeId::ALL {
        let slug = id.as_str();
        let parsed = parse(&format!(
            "ui:\n  light_theme: {slug}\n  dark_theme: {slug}\n"
        ));
        assert!(
            parsed.diagnostics.is_empty(),
            "{slug}: {:?}",
            parsed.diagnostics
        );
        let cfg = parsed.config.unwrap();
        assert_eq!(cfg.ui.light_theme, id, "{slug}");
        assert_eq!(cfg.ui.dark_theme, id, "{slug}");
    }

    // Reject "system" for light_theme/dark_theme and unknown names, keeping other valid keys
    let parsed = parse(
        "ui:\n  theme: system\n  light_theme: system\n  dark_theme: unknown\n  project_icons: false\n",
    );
    let cfg = parsed.config.as_ref().unwrap();
    assert_eq!(cfg.ui.theme, ThemeSetting::System);
    assert_eq!(cfg.ui.light_theme, ThemeId::CatppuccinLatte);
    assert_eq!(cfg.ui.dark_theme, ThemeId::Default);
    assert!(!cfg.ui.project_icons);
    assert_eq!(parsed.source("ui.theme"), Source::File);
    assert_eq!(parsed.source("ui.light_theme"), Source::Default);
    assert_eq!(parsed.source("ui.dark_theme"), Source::Default);
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:3: ui.light_theme: expected a theme's name, not \"system\"; \
             Select theme… in the command palette lists them",
            "config.yaml:4: ui.dark_theme: expected a theme's name, not \"unknown\"; \
             Select theme… in the command palette lists them",
        ]
    );

    // A family's name and a misspelt one say what may be meant.
    let bad_theme = parse("ui:\n  theme: solarized\n  dark_theme: Tokio Night\n");
    assert_eq!(
        rendered(&bad_theme),
        [
            "config.yaml:2: ui.theme: expected a theme's name or system, not \"solarized\"; \
             did you mean solarized-dark or solarized-light?",
            "config.yaml:3: ui.dark_theme: expected a theme's name, not \"Tokio Night\"; \
             did you mean tokyo-night?",
        ]
    );

    // Non-scalar values are diagnosed cleanly
    let non_scalar = parse("ui:\n  theme: [default]\n  light_theme: { a: b }\n");
    assert_eq!(non_scalar.diagnostics.len(), 2);
    assert!(rendered(&non_scalar)[0].contains("not a list"));
    assert!(rendered(&non_scalar)[1].contains("not a mapping"));

    // Channel override precedence (and invalid channel value falls back to file value)
    let overridden = parse(
        "ui:\n  theme: catppuccin-mocha\n  light_theme: catppuccin-latte\n  dark_theme: catppuccin-frappe\n\
         channels:\n  dev-x:\n    ui:\n      theme: system\n      light_theme: default\n      dark_theme: catppuccin-macchiato\n",
    );
    assert!(
        overridden.diagnostics.is_empty(),
        "{:?}",
        overridden.diagnostics
    );
    let cfg = overridden.config.as_ref().unwrap();
    assert_eq!(cfg.ui.theme, ThemeSetting::System);
    assert_eq!(cfg.ui.light_theme, ThemeId::Default);
    assert_eq!(cfg.ui.dark_theme, ThemeId::CatppuccinMacchiato);
    assert_eq!(overridden.source("ui.theme"), Source::Channel);
    assert_eq!(overridden.source("ui.light_theme"), Source::Channel);
    assert_eq!(overridden.source("ui.dark_theme"), Source::Channel);

    let bad_channel = parse(
        "ui:\n  dark_theme: catppuccin-mocha\n\
         channels:\n  dev-x:\n    ui:\n      dark_theme: system\n",
    );
    assert_eq!(bad_channel.diagnostics.len(), 1);
    assert_eq!(
        bad_channel.diagnostics[0].key.as_deref(),
        Some("channels.dev-x.ui.dark_theme")
    );
    assert_eq!(
        bad_channel.config.as_ref().unwrap().ui.dark_theme,
        ThemeId::CatppuccinMocha
    );
    assert_eq!(bad_channel.source("ui.dark_theme"), Source::File);
}

#[test]
fn theme_keys_show_settings_and_with_setting_round_trip() {
    let home = Path::new(HOME);
    let defaults = Parsed::defaults();
    let default_cfg = defaults.config.as_ref().unwrap();

    let shown = show(default_cfg, &defaults);
    let shown_row = |key: &str| shown.iter().find(|r| r.key == key).unwrap();
    assert_eq!(
        (
            shown_row("ui.theme").value.as_str(),
            shown_row("ui.theme").source
        ),
        ("default", Source::Default)
    );
    assert_eq!(
        (
            shown_row("ui.light_theme").value.as_str(),
            shown_row("ui.light_theme").source
        ),
        ("catppuccin-latte", Source::Default)
    );
    assert_eq!(
        (
            shown_row("ui.dark_theme").value.as_str(),
            shown_row("ui.dark_theme").source
        ),
        ("default", Source::Default)
    );

    let rows = settings(default_cfg, &defaults);
    for (key, value) in [
        ("ui.theme", "default"),
        ("ui.light_theme", "catppuccin-latte"),
        ("ui.dark_theme", "default"),
    ] {
        let row = rows.iter().find(|r| r.key == key).unwrap();
        assert_eq!(row.value, value, "{key}");
        assert!(!row.unset, "{key}");
        assert_eq!(row.source, Source::Default, "{key}");
        assert_eq!(row.line, None, "{key}");
        assert_eq!(row.lock, None, "{key}");
    }

    // with_setting edits and resets for all three keys
    let mut text = "# top\nui:\n  project_icons: false # keep\n".to_owned();
    text = with_setting(&text, "stable", home, &[], "ui.theme", Some("system")).unwrap();
    text = with_setting(
        &text,
        "stable",
        home,
        &[],
        "ui.light_theme",
        Some("catppuccin-latte"),
    )
    .unwrap();
    text = with_setting(
        &text,
        "stable",
        home,
        &[],
        "ui.dark_theme",
        Some("catppuccin-mocha"),
    )
    .unwrap();
    assert_eq!(
        text,
        "# top\nui:\n  project_icons: false # keep\n  theme: system\n  light_theme: catppuccin-latte\n  dark_theme: catppuccin-mocha\n"
    );

    let parsed = super::parse(&text, "stable", home);
    let rows = settings(parsed.config.as_ref().unwrap(), &parsed);
    let row = |key: &str| rows.iter().find(|r| r.key == key).unwrap();
    assert_eq!(
        (
            row("ui.theme").value.as_str(),
            row("ui.theme").source,
            row("ui.theme").line
        ),
        ("system", Source::File, Some(4))
    );
    assert_eq!(
        (
            row("ui.light_theme").value.as_str(),
            row("ui.light_theme").source,
            row("ui.light_theme").line
        ),
        ("catppuccin-latte", Source::File, Some(5))
    );
    assert_eq!(
        (
            row("ui.dark_theme").value.as_str(),
            row("ui.dark_theme").source,
            row("ui.dark_theme").line
        ),
        ("catppuccin-mocha", Source::File, Some(6))
    );

    // Update in place, then reject invalid values
    text = with_setting(
        &text,
        "stable",
        home,
        &[],
        "ui.theme",
        Some("catppuccin-frappe"),
    )
    .unwrap();
    assert!(text.contains("  theme: catppuccin-frappe\n"));
    assert!(with_setting(&text, "stable", home, &[], "ui.light_theme", Some("system")).is_err());
    assert!(with_setting(&text, "stable", home, &[], "ui.dark_theme", Some("system")).is_err());
    assert!(with_setting(&text, "stable", home, &[], "ui.theme", Some("bogus")).is_err());

    // Reset all three keys
    text = with_setting(&text, "stable", home, &[], "ui.theme", None).unwrap();
    text = with_setting(&text, "stable", home, &[], "ui.light_theme", None).unwrap();
    text = with_setting(&text, "stable", home, &[], "ui.dark_theme", None).unwrap();
    assert_eq!(text, "# top\nui:\n  project_icons: false # keep\n");
}

/// A Ghostty config under `home/xdg/ghostty` with a theme of its own.
fn ghostty_fixture(home: &Path) -> PathBuf {
    let dir = home.join("xdg").join("ghostty");
    fs::create_dir_all(dir.join("themes")).unwrap();
    fs::write(
        dir.join("themes/Fixture"),
        "background = #202020\nforeground = c0c0c0\npalette = 1=#00ff00\npalette = 2=#0000ff\ncursor-color = #ff00ff\n",
    )
    .unwrap();
    fs::write(
        dir.join("config"),
        "theme = Fixture\npalette = 1=#ff0000\nbackground = \"#101010\"\n\
         config-file = ?extra\nconfig-file = ?absent\n",
    )
    .unwrap();
    fs::write(
        dir.join("extra"),
        "cursor-style-blink = false\nconfig-file = config\n",
    )
    .unwrap();
    dir
}

#[test]
fn terminals_follow_ghostty_under_explicit_keys() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let ghostty = ghostty_fixture(home);
    let rampant = home.join("config.yaml");
    fs::write(&rampant, "terminal: {theme: ghostty}\n").unwrap();
    let parsed = from_home(home);
    assert_eq!(parsed.diagnostics, []);
    let config = parsed.config.clone().unwrap();
    let found = config.terminal.ghostty.as_deref().unwrap();
    assert_eq!(
        found.files,
        [ghostty.join("config"), ghostty.join("extra")].map(|p| p.display().to_string())
    );
    assert_eq!(found.theme.as_deref(), Some("Fixture"));
    let colors = found.dark;
    assert_eq!(found.light, colors);
    assert_eq!(colors.background, [0x10; 3]);
    assert_eq!(colors.foreground, [0xc0; 3]);
    assert_eq!(colors.ansi[1], [0xff, 0, 0], "the config's palette wins");
    assert_eq!(colors.ansi[2], [0, 0, 0xff], "the theme's fills in");
    assert_eq!(colors.ansi[3], [0xf0, 0xc6, 0x74], "Ghostty's default");
    assert_eq!(colors.cursor, [0xff, 0, 0xff]);
    assert_eq!(colors.cursor_text, [0x10; 3]);
    assert_eq!(colors.bold, colors.foreground);
    assert!(!config.terminal.cursor_blink);
    assert_eq!(parsed.source("terminal.cursor_blink"), Source::Ghostty);
    for watched in [
        "config",
        "config.ghostty",
        "extra",
        "absent",
        "themes/Fixture",
    ] {
        assert!(parsed.watch.contains(&ghostty.join(watched)), "{watched}");
    }

    // An explicit key wins over Ghostty's.
    fs::write(&rampant, "terminal: {theme: ghostty, cursor_blink: true}\n").unwrap();
    let parsed = from_home(home);
    assert_eq!(parsed.source("terminal.cursor_blink"), Source::File);
    assert!(parsed.config.unwrap().terminal.cursor_blink);
    fs::write(&rampant, "terminal: {theme: ghostty}\n").unwrap();

    // Unset in Ghostty's config: Ghostty's defaults.
    fs::write(ghostty.join("config"), "theme = Fixture\n").unwrap();
    let config = from_home(home).config.unwrap();
    assert!(config.terminal.cursor_blink);
    assert_eq!(config.terminal.ghostty.unwrap().dark.background, [0x20; 3]);

    // `app` leaves every key and colour to rampant.
    fs::write(&rampant, "terminal: {theme: app}\n").unwrap();
    let parsed = from_home(home);
    assert_eq!(parsed.config.unwrap().terminal.ghostty, None);
    assert_eq!(parsed.watch, Vec::<PathBuf>::new());
}

#[test]
fn a_ghostty_theme_pair_gives_each_appearance_its_colours() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let ghostty = ghostty_fixture(home);
    let bundled = home.join("bundled");
    fs::create_dir_all(&bundled).unwrap();
    fs::write(
        bundled.join("Day"),
        "background=#eeeeee\nforeground=#111111",
    )
    .unwrap();
    fs::write(ghostty.join("config"), "theme = dark:Fixture, light:Day\n").unwrap();
    fs::write(home.join("config.yaml"), "terminal:\n  theme: ghostty\n").unwrap();
    let mut env = env(home, &home.join("xdg"));
    env.theme_dirs = vec![bundled.clone()];
    let parsed = load_with_env(
        &home.join("config.yaml"),
        "dev-x",
        home,
        &env,
        Themes::default(),
    );
    assert_eq!(parsed.diagnostics, []);
    let found = parsed.config.unwrap().terminal.ghostty.unwrap();
    assert_eq!(found.dark.background, [0x20; 3]);
    assert_eq!(found.light.background, [0xee; 3]);
    assert_eq!(found.light.foreground, [0x11; 3]);
    // A user theme of the same name would shadow the bundled one.
    assert!(parsed.watch.contains(&ghostty.join("themes/Day")));
    assert!(parsed.watch.contains(&bundled.join("Day")));
}

#[test]
fn ghostty_problems_are_warnings_on_terminal_theme() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::write(home.join("config.yaml"), "terminal:\n  theme: ghostty\n").unwrap();
    let parsed = from_home(home);
    let shown = rendered(&parsed);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(
        shown[0].starts_with("config.yaml:2: warning: terminal.theme: no Ghostty config in "),
        "{shown:?}"
    );
    assert!(shown[0].ends_with("; terminals use Rampant's theme colours"));
    let config = parsed.config.unwrap();
    assert_eq!(config.terminal.ghostty, None);
    assert!(!config.terminal.cursor_blink);
    assert!(parsed.watch.contains(&home.join("xdg/ghostty/config")));

    let ghostty = home.join("xdg").join("ghostty");
    fs::create_dir_all(&ghostty).unwrap();
    fs::write(
        ghostty.join("config"),
        "theme = Nowhere\nconfig-file = gone\n",
    )
    .unwrap();
    let parsed = from_home(home);
    assert_eq!(
        rendered(&parsed),
        [
            format!(
                "config.yaml:2: warning: terminal.theme: Ghostty: config-file {} not found",
                ghostty.join("gone").display()
            ),
            "config.yaml:2: warning: terminal.theme: Ghostty: theme \"Nowhere\" not found; using Ghostty's default colours".to_owned(),
        ]
    );
    let found = parsed.config.unwrap().terminal.ghostty.unwrap();
    assert_eq!(found.dark.background, [0x28, 0x2c, 0x34]);
}

#[test]
fn ci_is_project_only() {
    for text in [
        "ci: {notify_success: true}",
        "channels: {dev-x: {ci: {notify_success: true}}}",
    ] {
        let parsed = parse(text);
        assert!(
            rendered(&parsed)
                .iter()
                .any(|d| d.contains("ci") && d.contains("unknown")),
            "{:?}",
            rendered(&parsed)
        );
        assert!(
            !show(parsed.config.as_ref().unwrap(), &parsed)
                .iter()
                .any(|r| r.key.starts_with("ci."))
        );
    }
    for bad in [
        "ci: {notify_success: 'true'}",
        "ci: {notify_success: true, notify_success: false}",
        "worktree: {directory: foo}",
        "channels: {}",
        "worktree: {hooks: {pre_merge: foo}}",
    ] {
        assert!(
            worktree::parse_project(bad, &Default::default()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn shared_project_defaults_replace_lists_per_leaf() {
    let settings = parse(
        "worktree: {directory: ../trees, naming: basename, files: {copy: [.env]}, hooks: {post_create: [setup]}}\nchannels: {dev-x: {worktree: {files: {symlink: [history]}, rebase: false}}}",
    );
    assert!(settings.diagnostics.is_empty(), "{:?}", rendered(&settings));
    let c = settings.config.as_ref().unwrap();
    assert!(
        show(c, &settings)
            .iter()
            .any(|r| r.key == "worktree.rebase" && r.source == Source::Channel)
    );
    let selected=worktree::parse_project("worktree: {rebase: null, files: {copy: []}, hooks: {pre_merge: [check]}, panes: [{kind: agent}, {kind: terminal, command: claude, split: down, percent: 35, target: 0}]}",&c.worktree.defaults).unwrap();
    assert!(!selected.keys.contains("worktree.rebase"));
    let d = selected.defaults;
    assert_eq!(d.rebase, Some(false));
    assert!(d.copy.is_empty() && d.basename);
    assert_eq!(d.symlink, ["history"]);
    assert_eq!(d.post_create, ["setup"]);
    assert_eq!(d.pre_merge, ["check"]);
    assert_eq!(d.panes[1].kind, worktree::PaneKind::Terminal);
    for invalid in [
        "directory: trees",
        "hook_shell: [bash]",
        "cleanup: {}",
        "remove_on_merge: []",
        "rebase: true, rebase: false",
        "panes: [{kind: agent, command: bash}]",
        "panes: [{kind: terminal, target: 0}]",
        "panes: [{kind: agent},{kind: agent}]",
    ] {
        assert!(
            worktree::parse_project(&format!("worktree: {{{invalid}}}"), &d).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn project_input_is_bounded_and_globs_are_checked_before_planning() {
    let project = |text: &str| worktree::parse_project(text, &Default::default());
    for text in ["null", "~", "---", "worktree: {main_branch: inf}"] {
        project(text).unwrap();
    }
    for text in [
        "worktree: {files: {copy: ['[']}}",
        "worktree: {files: {copy: [../secret]}}",
        "worktree: {files: {copy: &list [a], symlink: *list}}",
    ] {
        assert!(project(text).is_err(), "{text}");
    }
    let deep = format!("{}a{}", "[".repeat(32), "]".repeat(32));
    assert!(project(&deep).unwrap_err().contains("shallow"));
}

#[test]
fn settings_of_the_desktop_app_are_unknown_keys() {
    let parsed = parse(
        "ui:\n  text_size: 16\n  inactive_pane_opacity: 0.8\n  spinner: pulse-bars\n  \
         spinner_color: cyan\n  window_decorations: server\n  project_icons: false\n\
         terminal:\n  font_family: Menlo\n  font_size: 13\n  line_height: 1.2\n  \
         padding_color: extend\n  option_as_meta: true\n  cursor_blink: true\n",
    );
    let config = parsed.config.as_ref().unwrap();
    assert!(!config.ui.project_icons);
    assert!(config.terminal.cursor_blink);
    assert!(!parsed.has_errors());
    assert_eq!(parsed.diagnostics.len(), 10, "{:?}", rendered(&parsed));
    assert!(
        (parsed.diagnostics.iter())
            .all(|d| d.severity == Severity::Warning && d.message.starts_with("unknown key")),
        "{:?}",
        rendered(&parsed)
    );
}

#[test]
fn github_levels_default_to_auto_and_are_read() {
    {
        let parsed = parse("");
        let config = parsed.config.as_ref().unwrap();
        assert_eq!(config.github, crate::Github::default());
        let shown = show(config, &parsed);
        let level = shown.iter().find(|s| s.key == "github.show_new").unwrap();
        assert_eq!(
            (level.value.as_str(), level.source),
            ("auto", Source::Default)
        );
    }
    {
        for (text, level) in [
            ("auto", None),
            ("everything", Some(GithubLevel::Everything)),
            ("for_me", Some(GithubLevel::ForMe)),
            ("off", Some(GithubLevel::Off)),
        ] {
            let parsed = parse(&format!("github: {{ show_new: {text} }}"));
            assert_eq!(parsed.diagnostics, [], "{text}");
            assert_eq!(parsed.config.unwrap().github.show_new, level, "{text}");
        }
        let bad = parse("github: { show_new: mine }");
        assert_eq!(
            rendered(&bad),
            [
                "config.yaml:1: github.show_new: expected auto, everything, for_me or off, not \"mine\""
            ]
        );
    }
}

#[test]
fn github_actions_keep_their_order_and_take_a_later_preset() {
    let parsed = parse(
        "github:\n  issue_actions:\n    - name: Triage\n      prompt: /triage {url}\n    \
         - name: Fix it\n      prompt: Fix {url}\n      agent: deep\n      send: true\n    \
         - name: Ask\n      prompt: Explain {url}\n      where: main\n  \
         pr_actions:\n    - { name: Review, prompt: 'Review {url}' }\n\
         agents:\n  presets:\n    deep: { harness: pi, model: openai/gpt-5.4, effort: high }\n",
    );
    assert_eq!(parsed.diagnostics, []);
    let github = &parsed.config.as_ref().unwrap().github;
    let names: Vec<_> = github.issue_actions.iter().map(|a| &a.name).collect();
    assert_eq!(names, ["Triage", "Fix it", "Ask"]);
    let fix = &github.issue_actions[1];
    assert_eq!(fix.harness, Some(Harness::Pi));
    assert_eq!(fix.model.as_deref(), Some("openai/gpt-5.4"));
    assert_eq!(fix.effort.as_deref(), Some("high"));
    assert!(fix.send && !fix.main);
    assert!(github.issue_actions[2].main);
    assert_eq!(github.pr_actions.len(), 1);

    let shown = show(parsed.config.as_ref().unwrap(), &parsed);
    let line = |key: &str| {
        let s = shown.iter().find(|s| s.key == key).unwrap();
        (s.value.as_str(), s.source)
    };
    assert_eq!(
        line("github.issue_actions.2.model"),
        ("openai/gpt-5.4", Source::File)
    );
    assert_eq!(line("github.issue_actions.3.where"), ("main", Source::File));
    assert_eq!(line("github.pr_actions.1.name"), ("Review", Source::File));
}

#[test]
fn a_bad_github_action_is_dropped_alone() {
    let parsed = parse(
        "github:\n  issue_actions:\n    - name: a\n      prompt: a\n      agent: nope\n    \
         - name: b\n      prompt: b\n      where: here\n    \
         - prompt: c\n    - name: d\n    - name: e\n      prompt: e\n",
    );
    let actions = &parsed.config.as_ref().unwrap().github.issue_actions;
    assert_eq!(actions.iter().map(|a| &a.name).collect::<Vec<_>>(), ["e"]);
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:5: github.issue_actions.1.agent: no preset \"nope\" in agents.presets",
            "config.yaml:8: github.issue_actions.2.where: expected worktree or main, not \"here\"",
            "config.yaml:9: github.issue_actions.3: an action needs a name",
            "config.yaml:10: github.issue_actions.4: an action needs a prompt",
        ]
    );
}

#[test]
fn a_channels_github_actions_replace_or_leave_the_files() {
    {
        let parsed = parse(
            "github:\n  issue_actions: [{ name: a, prompt: a }]\n  \
             pr_actions: [{ name: p, prompt: p }]\n\
             channels:\n  dev-x:\n    github:\n      issue_actions: [{ name: b, prompt: b }]\n",
        );
        assert_eq!(parsed.diagnostics, []);
        let github = parsed.config.unwrap().github;
        assert_eq!(github.issue_actions.len(), 1);
        assert_eq!(github.issue_actions[0].name, "b");
        assert_eq!(github.pr_actions[0].name, "p");
    }
    {
        let parsed = parse(
            "github:\n  issue_actions: [{ name: a, prompt: a }]\n\
             channels:\n  dev-x:\n    github:\n      issue_actions: nope\n",
        );
        assert_eq!(
            rendered(&parsed),
            ["config.yaml:6: channels.dev-x.github.issue_actions: expected a list, not a scalar"]
        );
        let github = parsed.config.unwrap().github;
        assert_eq!(github.issue_actions.len(), 1);
        assert_eq!(github.issue_actions[0].name, "a");
    }
    {
        let parsed =
            parse("github: { pr_actions: [{ name: r, prompt: '{number}: {url} {title}' }] }");
        let action = &parsed.config.unwrap().github.pr_actions[0];
        assert_eq!(
            action.prompt_for("https://github.com/o/r/pull/7", 7),
            "7: https://github.com/o/r/pull/7 {title}"
        );
    }
}

#[test]
fn a_theme_file_can_be_chosen_wherever_a_theme_can() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    fs::create_dir(dir.path().join("themes")).unwrap();
    let file = dir.path().join("themes/mine.yaml");
    let theme = "background: \"#1e2326\"\nforeground: \"#d3c6aa\"\naccent: \"#7fbbb3\"\n\
        red: \"#e67e80\"\ngreen: \"#a7c080\"\nyellow: \"#dbbc7f\"\npurple: \"#d699b6\"\n\
        cyan: \"#83c092\"\n";
    fs::write(&file, theme).unwrap();
    let text = "ui:\n  theme: mine\n  dark_theme: mine\n  light_theme: min\n";
    fs::write(&path, text).unwrap();
    let parsed = load(&path, "stable", dir.path());
    let ui = &parsed.config.as_ref().unwrap().ui;
    let mine = ui.custom_themes[0];
    assert_eq!(ui.theme, ThemeSetting::Fixed(mine));
    assert_eq!(ui.dark_theme, mine);
    // The names a theme can have include the user's.
    assert_eq!(parsed.diagnostics.len(), 1);
    assert!(parsed.diagnostics[0].message.contains("did you mean mine?"));
    assert!(parsed.watch.contains(&file));

    // Written by name, once its file is known.
    let set = |themes: &[ThemeId]| {
        with_setting("", "stable", dir.path(), themes, "ui.theme", Some("mine"))
    };
    assert_eq!(set(&[mine]).unwrap(), "ui:\n  theme: mine\n");
    assert!(set(&[]).is_err());

    // A broken file's problem comes before the setting it breaks.
    fs::write(&file, "background: [\n").unwrap();
    let broken = load(&path, "stable", dir.path());
    assert_eq!(
        broken.diagnostics[0].file.as_deref(),
        Some("themes/mine.yaml")
    );
    assert_eq!(broken.diagnostics.len(), 4);
    assert_eq!(broken.config.unwrap().ui.theme, ThemeSetting::default());
}

#[test]
fn devices_are_off_by_default_and_as_many_as_fit() {
    let c = Config::default();
    assert!(!c.devices.enabled);
    assert_eq!(c.devices.max, None);
    let c = config("devices: { enabled: true, max: 2 }\n");
    assert!(c.devices.enabled);
    assert_eq!(c.devices.max, Some(2));
    let c = config("devices: { max: auto }\n");
    assert_eq!(c.devices.max, None);
    let parsed = parse("devices: { max: 5 }\n");
    assert_eq!(parsed.config.unwrap().devices.max, None);
    assert_eq!(parsed.diagnostics.len(), 1);
}

#[test]
fn a_key_in_the_wrong_file_is_told_where_it_belongs() {
    let parsed = parse("devices: { enabled: true, probe: false, prob: false }\n");
    let said = rendered(&parsed);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("devices.probe") && said[0].contains(".rampant.yaml"));
    assert!(!said[1].contains(".rampant.yaml"), "{said:?}");
    assert!(parsed.config.unwrap().devices.enabled);

    let project = |text: &str| worktree::parse_project(text, &Default::default()).unwrap_err();
    for text in [
        "devices: { enabled: true }",
        "devices: { max: 2 }",
        "keys: {}",
    ] {
        assert!(project(text).contains("config.yaml"), "{}", project(text));
    }
    assert!(!project("devices: { enable: true }").contains("config.yaml"));
}

#[test]
fn a_project_keeps_features_of_its_devices_or_turns_slimming_off() {
    let project = |text: &str| worktree::parse_project(text, &Default::default());
    let devices = |text: &str| project(text).unwrap().devices;
    assert_eq!(devices(""), worktree::Devices::default());
    assert!(devices("").slim);
    let kept = devices("devices: { keep: [storekit, push, push] }");
    assert_eq!(Vec::from_iter(kept.keep), ["push", "storekit"]);
    assert!(!devices("devices: { slim: false }").slim);
    assert!(devices("devices: { slim: false }").probe);
    assert!(!devices("devices: { probe: false }").probe);
    assert!(!devices("").exact_lines);
    assert!(devices("devices: { exact_lines: true }").exact_lines);
    let unknown = project("devices: { keep: [pusch] }").unwrap_err();
    assert!(unknown.contains("pusch") && unknown.contains("universal-links"));
    assert!(project("devices: { slim: 'no' }").is_err());
}

#[test]
fn switches_keep_their_default_until_set() {
    type Get = fn(&Config) -> bool;
    let cases: [(&str, Get, bool); 4] = [
        ("updates: { check: false }", |c| c.updates.check, true),
        ("agents: { direnv: false }", |c| c.agents.direnv, true),
        ("ui: { project_icons: false }", |c| c.ui.project_icons, true),
        (
            "sidebar: { hide_project_chevrons: true }",
            |c| c.sidebar.hide_project_chevrons,
            false,
        ),
    ];
    for (yaml, get, default) in cases {
        assert_eq!(get(&config("")), default, "{yaml}");
        assert_eq!(get(&config(yaml)), !default, "{yaml}");
    }
}

#[test]
fn instruction_lines_defaults_to_100_and_0_turns_it_off() {
    assert_eq!(Config::default().agents.instruction_lines, 100);
    assert_eq!(
        config("agents: { instruction_lines: 0 }\n")
            .agents
            .instruction_lines,
        0
    );
    assert_eq!(
        config("agents: { instruction_lines: 250 }\n")
            .agents
            .instruction_lines,
        250
    );
    let parsed = parse("agents: { instruction_lines: lots }\n");
    assert_eq!(
        rendered(&parsed),
        [
            "config.yaml:1: agents.instruction_lines: expected a number of lines, or 0 for off, not \"lots\""
        ]
    );
}
