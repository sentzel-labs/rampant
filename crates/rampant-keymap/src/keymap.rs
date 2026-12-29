//! The effective key bindings: the built-in tables with the config
//! file's `keys` over them, and what a key pressed does by them.
//!
//! The prefix's next key, or the key after a sequence's first, is looked
//! up here ([`Keymap::step`]), as is a direct key
//! ([`Keymap::direct_command`]). A key comes in as a [`Pressed`], which a
//! front end makes of its own key events.

use rampant_model::config::keys::{
    COMMAND_NAMES, COMPOSER_COMMAND_NAMES, Canonical, canonical, display_key, parse_key,
    terminal_direct,
};
use rampant_model::config::{KeyBinding, Keys, Script};
use rampant_protocol::{Interaction, SendMode};

use crate::Cmd;

/// A key as pressed: the key with its modifiers held, and the text it
/// types, if any, as the keyboard layout has it. `?` on a US layout is
/// Shift and `/`, typing `?`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pressed {
    pub key: Canonical,
    pub typed: Option<String>,
}

impl From<Canonical> for Pressed {
    /// The key alone, typing nothing.
    fn from(key: Canonical) -> Self {
        Self { key, typed: None }
    }
}

impl Pressed {
    /// `key`, as the config spells one, pressed and typing nothing.
    pub fn parse(key: &str) -> Option<Self> {
        parse_key(key).ok().map(Self::from)
    }

    /// Whether it is the key `bound`, as a binding matches what was
    /// pressed: by the key and its modifiers, or by the text it types
    /// with only Control and Command of them, so a symbol behind Shift or
    /// Option on some layout matches a binding of the symbol.
    pub fn matches(&self, bound: &Canonical) -> bool {
        if let Some(typed) = (self.typed.as_ref()).filter(|typed| **typed != self.key.key) {
            // Windows types the text with no modifier left over.
            let by_text = Canonical {
                ctrl: cfg!(not(windows)) && self.key.ctrl,
                alt: false,
                shift: false,
                cmd: cfg!(not(windows)) && self.key.cmd,
                fn_: false,
                key: typed.clone(),
            };
            if *bound == by_text {
                return true;
            }
        }
        *bound == self.key
    }
}

/// A popup a key runs: its name in `popups` and the arguments appended to
/// its command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub args: String,
}

/// A key that runs a command, and where the config file set it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    /// The key as written, which is after the prefix unless `direct`.
    pub key: String,
    pub direct: bool,
    /// The config line that set it; `None` for a built-in key.
    pub line: Option<u32>,
}

/// A built-in key of a command that the config file took away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub key: String,
    pub direct: bool,
    /// The line that took it.
    pub line: u32,
    /// What the key runs now: a command's name or `popup <name>`; `None`
    /// if the file unbound it.
    pub now: Option<String>,
    /// The file's key that took it, when it is another key: a sequence the
    /// key starts, or the first key of the key's sequence.
    pub by: Option<String>,
}

/// A key after the prefix: one key, or a sequence of two.
#[derive(Clone, Debug)]
struct Entry {
    /// As written: `x`, or `a c`.
    key: String,
    strokes: Vec<Canonical>,
    cmd: Cmd,
    /// The config line that set it; `None` for a built-in key.
    line: Option<u32>,
}

/// The first key of a sequence, pressed: the prefix waits for the key
/// after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leader {
    /// As the first sequence that starts with it writes it.
    pub key: String,
    /// Every command after it repeats, as resizing does, so it stays on
    /// for more until another key.
    pub sticky: bool,
}

/// What a key pressed after the prefix, or after a sequence's first key,
/// does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Run(Cmd),
    /// Waits for the key after it.
    Leader(Leader),
    None,
}

/// The keys of the window.
#[derive(Clone, Debug)]
pub struct Keymap {
    /// The key that arms the prefix, as written; `None` without a prefix.
    pub prefix_key: Option<String>,
    prefix: Vec<Entry>,
    /// The built-in keys after the prefix, with their commands' names.
    defaults: Vec<(String, &'static str)>,
    direct: Vec<(String, Cmd, Option<u32>)>,
    /// The built-in keys without the prefix, with their commands' names.
    default_direct: Vec<(String, &'static str)>,
    /// The keys the config's file binds without the prefix, canonical.
    file_direct: Vec<String>,
    /// What each key of the composer's text field does: a command of
    /// `keys.composer`, or `None` to give the key back to the editor.
    composer: Vec<(String, Option<&'static str>)>,
    /// The built-in keys the file took away, with the name of the
    /// command each was bound to.
    lost: Vec<(&'static str, Lost)>,
    /// What `Cmd::Popup(n)` runs, by `n`.
    pub calls: Vec<Call>,
    pub scripts: Vec<(String, Script)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new(&Interaction::default())
    }
}

impl Keymap {
    /// Hints use the same direct-key rules as the installed bindings.
    pub fn for_hints(&self, terminal: bool) -> Self {
        let mut map = self.clone();
        if terminal {
            map.direct.retain(|(key, _, _)| terminal_direct(key));
        }
        map
    }

    pub fn new(config: &Interaction) -> Self {
        let scripts: Vec<_> = config.scripts.clone().into_iter().collect();
        let mut calls = Vec::new();
        let mut cmd_of = |binding: &KeyBinding| match binding {
            KeyBinding::Command(name) => Cmd::from_name(name),
            KeyBinding::Script(name) => scripts
                .binary_search_by(|(n, _)| n.cmp(name))
                .ok()
                .map(Cmd::Script),
            KeyBinding::Popup { name, args } => {
                calls.push(Call {
                    name: name.clone(),
                    args: args.clone(),
                });
                u16::try_from(calls.len() - 1).ok().map(Cmd::Popup)
            }
            KeyBinding::None => None,
        };
        let strokes = |key: &str| -> Option<Vec<Canonical>> {
            (key.split(' ')).map(|k| parse_key(k).ok()).collect()
        };
        let mut prefix = Vec::new();
        for (key, binding) in config.keys.prefix_bindings() {
            let (Some(cmd), Some(strokes)) = (cmd_of(&binding), strokes(&key)) else {
                continue;
            };
            let line = config.keys.line_of(false, &key);
            prefix.push(Entry {
                key,
                strokes,
                cmd,
                line,
            });
        }
        let direct = config
            .keys
            .direct_bindings()
            .into_iter()
            .filter_map(|(key, binding)| {
                let line = config.keys.line_of(true, &key);
                Some((key, cmd_of(&binding)?, line))
            })
            .collect();
        let mut composer: Vec<_> = (config.keys.composer_bindings().into_iter())
            .filter_map(|(key, binding)| match binding {
                KeyBinding::Command(name) => Some((key, Some(composer_command(&name)?))),
                _ => None,
            })
            .chain(
                (config.keys.composer.iter())
                    .filter(|(_, b)| **b == KeyBinding::None)
                    .map(|(key, _)| (key.clone(), None)),
            )
            .collect();
        // Show Enter first, then explicit prompt bindings ahead of any
        // remaining defaults (such as ⌘Enter when ⌥Enter is rebound).
        composer.sort_by_key(|(key, command)| match command {
            Some("send" | "steer") if key == "enter" => 0,
            Some("send" | "steer") if config.keys.composer.contains_key(key) => 1,
            _ => 2,
        });
        Self {
            prefix_key: config.keys.prefix_key.clone(),
            prefix,
            defaults: config.keys.default_prefix(),
            direct,
            default_direct: config.keys.default_direct(),
            file_direct: config.keys.direct.keys().map(|k| canonical(k)).collect(),
            composer,
            lost: lost_keys(&config.keys),
            calls,
            scripts,
        }
    }

    /// The command the armed prefix's next key runs alone, if any, matched
    /// as a binding is, so a shifted symbol matches by the character it
    /// types.
    pub fn command(&self, pressed: &Pressed) -> Option<Cmd> {
        match self.step(None, pressed) {
            Step::Run(cmd) => Some(cmd),
            _ => None,
        }
    }

    /// What `pressed` does after the prefix, or after `leader` when a
    /// sequence's first key was pressed.
    ///
    /// A key that runs nothing as pressed, with every modifier of the
    /// prefix key still held, is tried again with only Control of them:
    /// Ctrl+Shift+Space then Ctrl+J, typed without letting go, arrives as
    /// Ctrl+Shift+J.
    pub fn step(&self, leader: Option<&Leader>, pressed: &Pressed) -> Step {
        match self.step_as_pressed(leader, pressed) {
            Step::None => match self.without_held_prefix_modifiers(pressed) {
                Some(released) => self.step_as_pressed(leader, &released),
                None => Step::None,
            },
            step => step,
        }
    }

    /// `pressed` without the modifiers of the prefix key other than
    /// Control, if it holds all of the prefix key's and there are such.
    fn without_held_prefix_modifiers(&self, pressed: &Pressed) -> Option<Pressed> {
        let all = parse_key(self.prefix_key.as_deref()?).ok()?;
        let down = &pressed.key;
        let holds = |prefix: bool, pressed: bool| !prefix || pressed;
        let all_held = holds(all.ctrl, down.ctrl)
            && holds(all.shift, down.shift)
            && holds(all.alt, down.alt)
            && holds(all.cmd, down.cmd)
            && holds(all.fn_, down.fn_);
        // The prefix's modifiers but Control.
        let held = (all.shift, all.alt, all.cmd, all.fn_);
        if held == (false, false, false, false) || !all_held {
            return None;
        }
        let mut released = pressed.clone();
        released.key.shift &= !all.shift;
        released.key.alt &= !all.alt;
        released.key.cmd &= !all.cmd;
        released.key.fn_ &= !all.fn_;
        Some(released)
    }

    fn step_as_pressed(&self, leader: Option<&Leader>, pressed: &Pressed) -> Step {
        let matches = |stroke: &Canonical| pressed.matches(stroke);
        if let Some(leader) = leader {
            return (self.after(leader))
                .find(|e| matches(&e.strokes[1]))
                .map_or(Step::None, |e| Step::Run(e.cmd));
        }
        if let Some(entry) =
            (self.prefix.iter()).find(|e| e.strokes.len() == 1 && matches(&e.strokes[0]))
        {
            return Step::Run(entry.cmd);
        }
        let Some(first) =
            (self.prefix.iter()).find(|e| e.strokes.len() == 2 && matches(&e.strokes[0]))
        else {
            return Step::None;
        };
        let key = first.key.split(' ').next().unwrap_or_default().to_owned();
        let sticky = self.after_key(&key).all(|e| e.cmd.repeats());
        Step::Leader(Leader { key, sticky })
    }

    /// The sequences that start with `leader`.
    fn after<'a>(&'a self, leader: &Leader) -> impl Iterator<Item = &'a Entry> {
        self.after_key(&leader.key)
    }

    fn after_key<'a>(&'a self, first: &str) -> impl Iterator<Item = &'a Entry> {
        let first = canonical(first);
        (self.prefix.iter()).filter(move |e| {
            e.strokes.len() == 2
                && e.key
                    .split(' ')
                    .next()
                    .is_some_and(|k| canonical(k) == first)
        })
    }

    /// The keys after `leader`, as written, with what each runs.
    pub fn keys_after(&self, leader: &Leader) -> impl Iterator<Item = (&str, Cmd)> {
        (self.after(leader)).map(|e| (e.key.split(' ').nth(1).unwrap_or_default(), e.cmd))
    }

    /// The built-in keys after the prefix, with their commands' names.
    pub fn default_prefix(&self) -> &[(String, &'static str)] {
        &self.defaults
    }

    /// The built-in keys without the prefix, with their commands' names.
    pub fn default_direct(&self) -> &[(String, &'static str)] {
        &self.default_direct
    }

    /// Every key bound without the prefix, as written, with its command.
    pub fn direct_keys(&self) -> impl Iterator<Item = (&str, Cmd)> {
        self.direct.iter().map(|(k, c, _)| (k.as_str(), *c))
    }

    /// Whether `key` is the prefix key or runs a direct command.
    pub fn takes(&self, key: &str) -> bool {
        let key = canonical(key);
        self.prefix_key
            .as_deref()
            .is_some_and(|k| canonical(k) == key)
            || Pressed::parse(&key).is_some_and(|pressed| self.direct_command(&pressed).is_some())
    }

    /// Whether the config's file itself binds `key` without the prefix,
    /// to a command or to `none`, or makes it the prefix key.
    pub fn file_binds(&self, key: &str) -> bool {
        let key = canonical(key);
        self.prefix_key
            .as_deref()
            .is_some_and(|k| canonical(k) == key)
            || self.file_direct.contains(&key)
    }

    /// The command a direct key runs, if `pressed` is one, matched as a
    /// binding is.
    pub fn direct_command(&self, pressed: &Pressed) -> Option<Cmd> {
        self.direct.iter().find_map(|(key, cmd, _)| {
            let stroke = parse_key(key).ok()?;
            pressed.matches(&stroke).then_some(*cmd)
        })
    }

    /// How a key that runs `cmd` is shown in a hint: the first direct
    /// chord, a ⌘ one before the rest, else the prefix and the first key
    /// after it, if there is a prefix. `None` when no key runs it.
    pub fn shortcut(&self, cmd: Cmd) -> Option<String> {
        self.direct_shortcut(cmd).or_else(|| self.prefixed(cmd))
    }

    /// How the first direct chord that runs `cmd` is shown, a ⌘ one
    /// before the rest; `None` when only the prefix or no key runs it.
    pub fn direct_shortcut(&self, cmd: Cmd) -> Option<String> {
        self.menu_key(cmd).map(display_key)
    }

    /// The first direct chord that runs `cmd`, a ⌘ one before the rest,
    /// as written: the key its menu item shows.
    pub fn menu_key(&self, cmd: Cmd) -> Option<&str> {
        let direct = || self.direct.iter().filter(|(_, c, _)| *c == cmd);
        let (key, _, _) = (direct().find(|(k, _, _)| parse_key(k).is_ok_and(|k| k.cmd)))
            .or_else(|| direct().next())?;
        Some(key)
    }

    fn prefixed(&self, cmd: Cmd) -> Option<String> {
        let prefix = self.prefix_key.as_deref()?;
        let key = self.keys_of(cmd).next()?;
        Some(format!("{} {}", display_key(prefix), display_key(key)))
    }

    fn composer_key(&self, name: &str) -> Option<&str> {
        let (key, _) = self.composer.iter().find(|(_, c)| *c == Some(name))?;
        Some(key)
    }

    /// How the composer shows the key of its command `name` (one of
    /// `keys.composer`'s): the first key bound to it, Return as `↵` and
    /// Escape as `esc` as the composer's keycaps spell them. `None` when no
    /// key runs it.
    pub fn composer_shortcut(&self, name: &str) -> Option<String> {
        self.composer_key(name).map(composer_cap)
    }

    /// The composer's primary prompt action and the keys for it and its
    /// opposite.
    pub fn prompt_keys(&self) -> PromptKeys {
        let send = self.composer_key("send");
        let steer = self.composer_key("steer");
        // The button follows Enter. If Enter does something else, prefer
        // a normal send unless only steer has a key.
        let (mode, primary, alternate) = match (steer, send) {
            (Some("enter"), _) | (Some(_), None) => (SendMode::Steer, steer, send),
            _ => (SendMode::Queue, send, steer),
        };
        PromptKeys {
            mode,
            primary: primary.map(composer_cap),
            alternate: alternate.map(composer_cap),
        }
    }

    /// The built-in keys after `leader`, with their commands' names.
    pub fn defaults_after<'a>(
        &'a self,
        leader: &Leader,
    ) -> impl Iterator<Item = (&'a str, &'static str)> {
        let first = canonical(&leader.key);
        (self.defaults.iter()).filter_map(move |(key, name)| {
            let (k, after) = key.split_once(' ')?;
            (canonical(k) == first).then_some((after, *name))
        })
    }

    /// The keys that run `cmd` after the prefix, as written.
    pub fn keys_of(&self, cmd: Cmd) -> impl Iterator<Item = &str> {
        self.prefix
            .iter()
            .filter(move |e| e.cmd == cmd)
            .map(|e| e.key.as_str())
    }

    /// Every key that runs `cmd`, the direct keys first.
    pub fn bound_to(&self, cmd: Cmd) -> Vec<Bound> {
        self.bound(|c| c == cmd)
    }

    /// Every key that runs the popup named `name`, the direct keys first.
    pub fn bound_to_popup(&self, name: &str) -> Vec<Bound> {
        self.bound(|c| self.call(c).is_some_and(|call| call.name == name))
    }

    fn bound(&self, is: impl Fn(Cmd) -> bool) -> Vec<Bound> {
        let direct = self
            .direct
            .iter()
            .filter(|(_, c, _)| is(*c))
            .map(|(key, _, line)| Bound {
                key: key.clone(),
                direct: true,
                line: *line,
            });
        let prefix = self.prefix.iter().filter(|e| is(e.cmd)).map(|e| Bound {
            key: e.key.clone(),
            direct: false,
            line: e.line,
        });
        direct.chain(prefix).collect()
    }

    /// The built-in keys of the command named `name` that the config file
    /// took away or gave to another command.
    pub fn lost_of(&self, name: &str) -> Vec<Lost> {
        (self.lost.iter())
            .filter(|(was, _)| *was == name)
            .map(|(_, lost)| lost.clone())
            .collect()
    }

    /// Every key bound after the prefix, with its command.
    pub fn prefix_keys(&self) -> impl Iterator<Item = (&str, Cmd)> {
        self.prefix.iter().map(|e| (e.key.as_str(), e.cmd))
    }

    /// What the config file calls `cmd`: its command's name, or `popup`
    /// and the popup's.
    pub fn name_of(&self, cmd: Cmd) -> String {
        if let Cmd::Script(i) = cmd
            && let Some((name, _)) = self.scripts.get(i)
        {
            return format!("script {name}");
        }
        if let Some(call) = self.call(cmd) {
            return format!("popup {}", call.name);
        }
        (COMMAND_NAMES.iter())
            .find(|name| Cmd::from_name(name) == Some(cmd))
            .map_or_else(|| format!("{cmd:?}"), |name| (*name).to_owned())
    }

    /// The popup `cmd` runs, if it is one.
    pub fn call(&self, cmd: Cmd) -> Option<&Call> {
        match cmd {
            Cmd::Popup(n) => self.calls.get(usize::from(n)),
            _ => None,
        }
    }

    /// What each key of the composer's text field does: a command of
    /// `keys.composer`, or `None` to give the key back to the editor.
    pub fn composer(&self) -> &[(String, Option<&'static str>)] {
        &self.composer
    }

    /// How the prefix key is named in the bar: `⌃F`; empty without one.
    pub fn prefix_label(&self) -> String {
        self.prefix_key
            .as_deref()
            .map_or_else(String::new, display_key)
    }
}

/// The built-in keys `keys` overrides, with what the file made of each.
fn lost_keys(keys: &Keys) -> Vec<(&'static str, Lost)> {
    let mut out = Vec::new();
    for (direct, defaults, set) in [
        (false, keys.default_prefix(), &keys.prefix),
        (true, keys.default_direct(), &keys.direct),
    ] {
        for (key, name) in defaults {
            // The file's same key, or a key that starts it or that it
            // starts.
            let Some((by, binding)) = Keys::replacing(set, &key) else {
                continue;
            };
            let now = match binding {
                KeyBinding::Command(now) if *now == name && canonical(by) == canonical(&key) => {
                    continue;
                }
                KeyBinding::Command(now) => Some(now.clone()),
                KeyBinding::Script(name) => Some(format!("script {name}")),
                KeyBinding::Popup { name, .. } => Some(format!("popup {name}")),
                KeyBinding::None => None,
            };
            let Some(line) = keys.line_of(direct, by) else {
                continue;
            };
            let by = (canonical(by) != canonical(&key)).then(|| by.clone());
            out.push((
                name,
                Lost {
                    key,
                    direct,
                    line,
                    now,
                    by,
                },
            ));
        }
    }
    out
}

fn composer_cap(key: &str) -> String {
    display_key(key).replace('↩', "↵").replace("Esc", "esc")
}

/// The composer's primary prompt action and the keys for it and its opposite.
#[derive(Debug, PartialEq, Eq)]
pub struct PromptKeys {
    pub mode: SendMode,
    pub primary: Option<String>,
    pub alternate: Option<String>,
}

/// The composer command `name` of `keys.composer`, as its `'static` name.
fn composer_command(name: &str) -> Option<&'static str> {
    COMPOSER_COMMAND_NAMES.iter().find(|n| **n == name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first on macOS, else the second.
    macro_rules! by_platform {
        ($macos:expr, $other:expr) => {
            if cfg!(target_os = "macos") {
                $macos
            } else {
                $other
            }
        };
    }

    /// `s`, a key as the config spells it, pressed alone.
    fn ks(s: &str) -> Pressed {
        Pressed::parse(s).unwrap()
    }

    /// A key that types `text`, as a keyboard layout reports it; `shift-`
    /// holds Shift, even over a symbol, which no binding may.
    fn typing(key: &str, text: &str) -> Pressed {
        let (shift, key) = key
            .strip_prefix("shift-")
            .map_or((false, key), |k| (true, k));
        let mut pressed = ks(key);
        pressed.key.shift |= shift;
        pressed.typed = Some(text.to_owned());
        pressed
    }

    /// The keymap of a config file.
    /// The keymap `yaml` makes, which must parse without a diagnostic.
    fn configured(yaml: &str) -> Keymap {
        let parsed = rampant_config::parse(yaml, "", std::path::Path::new("/"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let config = parsed.config.unwrap();
        Keymap::new(&Interaction {
            keys: config.keys,
            scripts: config.scripts,
            popups: config.popups,
            popup_sizes: config.popup_sizes,
            ..Default::default()
        })
    }

    #[test]
    fn every_config_command_name_is_a_command() {
        for name in COMMAND_NAMES {
            assert!(Cmd::from_name(name).is_some(), "{name}");
        }
        assert_eq!(Cmd::from_name("tab-0"), None);
        assert_eq!(Cmd::from_name("line-10"), None);
    }

    #[test]
    fn the_file_rebinds_the_prefix_keys() {
        let mut config = Interaction::default();
        config.keys.prefix.insert(
            "ctrl-f".into(),
            KeyBinding::Popup {
                name: "files".into(),
                args: "--zoxide".into(),
            },
        );
        config.keys.prefix.insert("x".into(), KeyBinding::None);
        config
            .keys
            .prefix
            .insert("f".into(), KeyBinding::Command("toggle-zoom".into()));
        config
            .keys
            .prefix
            .insert("a".into(), KeyBinding::Command("new-agent-in".into()));
        let keymap = Keymap::new(&config);
        let popup = keymap.command(&ks("ctrl-f")).unwrap();
        assert_eq!(
            keymap.call(popup),
            Some(&Call {
                name: "files".into(),
                args: "--zoxide".into()
            })
        );
        assert_eq!(keymap.command(&ks("x")), None);
        assert_eq!(keymap.command(&ks("f")), Some(Cmd::ToggleZoom));
        assert_eq!(keymap.command(&ks("a")), Some(Cmd::NewAgentIn));
        // The rest is as built in.
        assert_eq!(keymap.command(&ks("c")), Some(Cmd::NewShellTab));
    }

    #[test]
    fn double_prefix_wins_over_builtin_commands() {
        for key in ["ctrl-m", "ctrl-p"] {
            let map = configured(&format!("keys: {{ prefix_key: {key} }}"));
            assert_eq!(map.command(&ks(key)), Some(Cmd::SendPrefix));
        }
    }

    #[test]
    fn the_files_keys_win_over_open_files() {
        let direct = if cfg!(target_os = "macos") {
            "cmd-e"
        } else if cfg!(windows) {
            "ctrl-shift-u"
        } else {
            "ctrl-alt-e"
        };
        let map = Keymap::default();
        assert_eq!(map.command(&ks("f")), Some(Cmd::OpenFile));
        assert_eq!(map.direct_command(&ks(direct)), Some(Cmd::OpenFile));
        let map = configured(&format!(
            "keys:\n  prefix:\n    f: search\n  direct:\n    {direct}: toggle-changes\n"
        ));
        assert_eq!(map.command(&ks("f")), Some(Cmd::Search));
        assert_eq!(map.direct_command(&ks(direct)), Some(Cmd::ToggleChanges));
        let map = configured(&format!(
            "keys:\n  prefix:\n    f: none\n  direct:\n    {direct}: none\n    cmd-y: open-file\n"
        ));
        assert_eq!(map.command(&ks("f")), None);
        assert_eq!(map.direct_command(&ks(direct)), None);
        assert_eq!(map.direct_command(&ks("cmd-y")), Some(Cmd::OpenFile));
    }

    #[test]
    fn modifiers_held_over_from_the_prefix_are_dropped_but_control() {
        let keymap = configured(
            "keys:\n  prefix_key: ctrl-shift-space\n  prefix:\n    shift-j: last-profile\n",
        );
        assert_eq!(
            keymap.command(&ks("ctrl-shift-j")),
            Some(Cmd::SwitchProject)
        );
        assert_eq!(
            keymap.command(&ks("ctrl-shift-x")),
            Some(Cmd::RemoveWorktree)
        );
        let Step::Leader(m) = keymap.step(None, &ks("m")) else {
            panic!("m leads")
        };
        assert_eq!(
            keymap.step(Some(&m), &ks("ctrl-shift-u")),
            Step::None,
            "only ctrl-u, which nothing binds after m"
        );
        // Only with the whole prefix chord still down.
        assert_eq!(keymap.command(&ks("shift-c")), None);
        // A key bound as pressed keeps its binding.
        assert_eq!(keymap.command(&ks("shift-j")), Some(Cmd::LastProfile));
        // Without the prefix's modifiers nothing is dropped.
        assert_eq!(keymap.command(&ks("alt-j")), None);
        let plain = configured("keys:\n  prefix_key: ctrl-g\n");
        assert_eq!(plain.command(&ks("ctrl-shift-j")), None);
    }

    #[test]
    fn popups_bound_after_the_prefix_keep_working_and_ctrl_f_wins_over_sending_it() {
        let keymap = configured(
            "popups:\n  files: { command: f }\n  files-git-root: { command: g }\n  dirs-zoxide: { command: d }\n  files-zoxide: { command: z }\n  notes: { command: n }\n\
             keys:\n  prefix_key: ctrl-f\n  prefix:\n    f: popup files\n    ctrl-f: popup files\n    ctrl-y: popup files --include-ignored\n    ctrl-r: popup files -d\n    ctrl-g: popup files-git-root\n    ctrl-d: popup dirs-zoxide\n    ctrl-z: popup files-zoxide\n    ctrl-n: popup notes\n",
        );
        let popup = |key| {
            keymap
                .call(keymap.command(&ks(key)).unwrap())
                .cloned()
                .unwrap()
        };
        for (key, name, args) in [
            ("f", "files", ""),
            ("ctrl-f", "files", ""),
            ("ctrl-y", "files", "--include-ignored"),
            ("ctrl-r", "files", "-d"),
            ("ctrl-g", "files-git-root", ""),
            ("ctrl-d", "dirs-zoxide", ""),
            ("ctrl-z", "files-zoxide", ""),
            ("ctrl-n", "notes", ""),
        ] {
            assert_eq!(
                popup(key),
                Call {
                    name: name.into(),
                    args: args.into()
                },
                "{key}"
            );
        }
        // ⌃F ⌃F opens the popup, so nothing sends ⌃F on.
        assert!(keymap.bound_to(Cmd::SendPrefix).is_empty());
        let lost = keymap.lost_of("send-prefix");
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].key, "ctrl-f");
        assert_eq!(lost[0].now.as_deref(), Some("popup files"));
        // The rest is as built in.
        assert!(matches!(keymap.step(None, &ks("a")), Step::Leader(_)));
        assert_eq!(keymap.command(&ks("c")), Some(Cmd::NewShellTab));
    }

    #[test]
    fn a_key_over_a_built_in_sequence_takes_it() {
        let keymap = configured("keys:\n  prefix:\n    r: toggle-zoom\n    m n: none\n");
        assert_eq!(keymap.command(&ks("r")), Some(Cmd::ToggleZoom));
        let lost = keymap.lost_of("resize-left");
        assert_eq!(
            (
                lost.len(),
                lost[0].line,
                lost[0].now.as_deref(),
                lost[0].by.as_deref()
            ),
            (2, 3, Some("toggle-zoom"), Some("r")),
            "r h and r left"
        );
        let Step::Leader(m) = keymap.step(None, &ks("m")) else {
            panic!("m leads")
        };
        assert_eq!(keymap.step(Some(&m), &ks("n")), Step::None);
        assert_eq!(keymap.lost_of("swap-next")[0].key, "m n");
    }

    #[test]
    fn without_a_prefix_nothing_follows_it_and_hints_name_the_chord() {
        let keymap = configured("keys:\n  prefix_key: none\n");
        assert_eq!(keymap.prefix_key, None);
        assert_eq!(keymap.command(&ks("c")), None);
        // The reserved ⌃F f goes with the prefix.
        assert_eq!(keymap.command(&ks("f")), None);
        assert!(keymap.prefix_keys().next().is_none());
        assert_eq!(
            keymap.shortcut(Cmd::NewShellTab).as_deref(),
            Some(by_platform!("⌥⌘T", "Ctrl+Shift+N"))
        );
        assert_eq!(
            keymap.shortcut(Cmd::ReopenSideChat).as_deref(),
            by_platform!(Some("⇧⌘T"), None)
        );
        assert_eq!(
            keymap.shortcut(Cmd::NewAgentTab).as_deref(),
            Some(by_platform!("⌘T", "Ctrl+Shift+T"))
        );
        assert_eq!(
            keymap.shortcut(Cmd::OpenProject).as_deref(),
            Some(by_platform!("⌘O", "Ctrl+Shift+O"))
        );
        assert_eq!(
            keymap.shortcut(Cmd::OpenInEditor).as_deref(),
            by_platform!(Some("⇧⌘O"), None)
        );
        assert_eq!(
            keymap.shortcut(Cmd::ChooseWindow).as_deref(),
            Some(by_platform!("⌘P", "Ctrl+Shift+Space"))
        );
        assert_eq!(
            keymap.shortcut(Cmd::NewWorktree).as_deref(),
            if cfg!(windows) {
                None
            } else {
                Some(by_platform!("⌘N", "Ctrl+Alt+N"))
            }
        );
        // No key runs it: the hint is left out.
        assert_eq!(keymap.shortcut(Cmd::RotatePanes), None);
    }

    #[test]
    fn with_a_prefix_a_hint_falls_back_to_the_key_after_it() {
        let keymap = Keymap::default();
        assert_eq!(
            keymap.shortcut(Cmd::TogglePopup).as_deref(),
            Some(by_platform!("⌃F p", "Ctrl+F p"))
        );
        assert_eq!(
            keymap.shortcut(Cmd::LastTab).as_deref(),
            Some(by_platform!("⌃F ⇥", "Ctrl+F Tab"))
        );
        let keymap = configured("keys:\n  prefix_key: ctrl-space\n");
        assert_eq!(
            keymap.shortcut(Cmd::LastTab).as_deref(),
            Some(by_platform!("⌃Space ⇥", "Ctrl+Space Tab"))
        );
    }

    #[test]
    fn navigation_can_give_brackets_back_to_panes_and_the_editor() {
        let map = configured(
            "keys:\n  direct:\n    'cmd-[': prev-pane\n    'cmd-]': none\n    cmd-e: navigate-back\n    cmd-y: navigate-forward\n",
        );
        assert_eq!(
            map.direct_command(&ks("cmd-[")),
            Some(Cmd::Cycle { forward: false })
        );
        assert_eq!(map.direct_command(&ks("cmd-]")), None);
        assert_eq!(
            map.shortcut(Cmd::Navigate { forward: false }).as_deref(),
            Some(by_platform!("⌘E", "Super+E"))
        );
        assert_eq!(
            map.shortcut(Cmd::Navigate { forward: true }).as_deref(),
            Some(by_platform!("⌘Y", "Super+Y"))
        );
    }

    #[test]
    fn direct_keys_are_found_by_what_was_typed() {
        let keymap = Keymap::default();
        assert_eq!(
            keymap.direct_command(&ks(by_platform!("cmd-/", "ctrl-shift-i"))),
            Some(Cmd::ShowKeys)
        );
        if cfg!(target_os = "macos") {
            assert_eq!(keymap.direct_command(&ks("cmd-1")), Some(Cmd::Tab(1)));
            assert_eq!(keymap.direct_command(&ks("alt-cmd-1")), Some(Cmd::Line(1)));
        }
        assert_eq!(keymap.direct_command(&ks("alt-1")), None);
        assert_eq!(
            keymap.direct_command(&ks(by_platform!("cmd-f", "ctrl-shift-f"))),
            Some(Cmd::Find)
        );
    }

    #[test]
    fn composer_keys_are_the_file_s_over_the_built_ins() {
        let keymap = Keymap::default();
        assert!(
            keymap
                .composer
                .contains(&("enter".to_owned(), Some("steer")))
        );
        let keymap = configured(
            "keys:\n  composer:\n    enter: none\n    cmd-enter: send\n    alt-cmd-enter: steer\n",
        );
        let has = |key: &str, command| keymap.composer.contains(&(key.to_owned(), command));
        // `enter` is the editor's again; ⌘↩ sends and ⌥⌘↩ steers.
        assert!(has("enter", None));
        assert!(!has("enter", Some("steer")));
        assert!(has("cmd-enter", Some("send")) && has("alt-cmd-enter", Some("steer")));
        assert!(has("escape", Some("stop")));
    }

    #[test]
    fn composer_hints_show_the_keys_in_force() {
        let keymap = Keymap::default();
        assert_eq!(
            keymap.composer_shortcut("send").as_deref(),
            Some(by_platform!("⌥↵", "Alt+↵"))
        );
        assert_eq!(keymap.composer_shortcut("steer").as_deref(), Some("↵"));
        assert_eq!(keymap.composer_shortcut("stop").as_deref(), Some("esc"));
        assert_eq!(
            keymap.composer_shortcut("stash-draft").as_deref(),
            Some(by_platform!("⌘S", "Ctrl+S"))
        );
        let keymap = configured(
            "keys:\n  composer:\n    enter: none\n    cmd-enter: send\n    alt-cmd-enter: steer\n    escape: none\n",
        );
        assert_eq!(
            keymap.composer_shortcut("send").as_deref(),
            Some(by_platform!("⌘↵", "Super+↵"))
        );
        assert_eq!(
            keymap.composer_shortcut("steer").as_deref(),
            Some(by_platform!("⌥⌘↵", "Alt+Super+↵"))
        );
        // Unbound, it shows no key.
        assert_eq!(keymap.composer_shortcut("stop"), None);
    }

    #[test]
    fn prompt_keys_follow_enter_and_omit_unbound_alternatives() {
        let keys = |mode, primary: &str, alternate: Option<&str>| PromptKeys {
            mode,
            primary: Some(primary.into()),
            alternate: alternate.map(String::from),
        };
        assert_eq!(
            Keymap::default().prompt_keys(),
            keys(SendMode::Steer, "↵", Some(by_platform!("⌥↵", "Alt+↵")))
        );
        assert_eq!(
            configured(SWAPPED).prompt_keys(),
            keys(SendMode::Queue, "↵", Some(by_platform!("⌥↵", "Alt+↵")))
        );
        assert_eq!(
            configured("keys:\n  composer:\n    alt-enter: none\n").prompt_keys(),
            keys(SendMode::Steer, "↵", None)
        );
        assert_eq!(
            configured(by_platform!(
                "keys:\n  composer:\n    enter: none\n    cmd-enter: send\n",
                "keys:\n  composer:\n    enter: none\n    ctrl-enter: send\n"
            ))
            .prompt_keys(),
            keys(SendMode::Queue, by_platform!("⌘↵", "Ctrl+↵"), None)
        );
        assert_eq!(
            configured("keys:\n  composer:\n    enter: none\n    alt-enter: none\n").prompt_keys(),
            keys(SendMode::Steer, by_platform!("⌘↵", "Ctrl+↵"), None)
        );
    }

    const SWAPPED: &str = "keys:\n  composer:\n    enter: send\n    alt-enter: steer\n";

    #[test]
    fn last_profile_and_the_picker_bind_independently() {
        let map = Keymap::default();
        assert_eq!(
            map.direct_shortcut(Cmd::SwitchProfile).as_deref(),
            by_platform!(Some("⇧⌘U"), None)
        );
        assert_eq!(
            map.direct_shortcut(Cmd::SwitchProject).as_deref(),
            by_platform!(Some("⌘J"), None)
        );
        assert_eq!(
            map.shortcut(Cmd::LastProfile).as_deref(),
            by_platform!(Some("⇧⌘J"), None)
        );
        let map = configured(
            "keys:\n  prefix:\n    shift-p: switch-profile\n    shift-j: last-profile\n",
        );
        assert_eq!(
            map.step(None, &ks("shift-p")),
            Step::Run(Cmd::SwitchProfile)
        );
        assert_eq!(map.step(None, &ks("shift-j")), Step::Run(Cmd::LastProfile));
    }

    #[test]
    fn shortcut_names_a_direct_key_before_the_prefix_chord() {
        let keymap = Keymap::default();
        // macOS binds ⇧⌘I directly; Linux has only the prefix chord.
        assert_eq!(
            keymap.shortcut(Cmd::NewShellIn).as_deref(),
            Some(by_platform!("⇧⌘I", "Ctrl+F Ctrl+I"))
        );
        // A command with only a prefix key shows the chord everywhere.
        assert_eq!(
            keymap.shortcut(Cmd::LastProject).as_deref(),
            Some(by_platform!("⌃F ⌃L", "Ctrl+F Ctrl+L"))
        );
        // A direct key bound in the config wins over the chord.
        let keymap = configured(by_platform!(
            "keys:\n  direct:\n    alt-cmd-l: last-project\n",
            "keys:\n  direct:\n    ctrl-shift-y: last-project\n"
        ));
        assert_eq!(
            keymap.shortcut(Cmd::LastProject).as_deref(),
            Some(by_platform!("⌥⌘L", "Ctrl+Shift+Y"))
        );
        let keymap = configured("keys:\n  prefix_key: none\n");
        assert_eq!(
            keymap.shortcut(Cmd::NewShellIn).as_deref(),
            by_platform!(Some("⇧⌘I"), None)
        );
    }

    #[test]
    fn a_key_matches_by_what_it_types_with_control_and_command_kept() {
        let keymap = Keymap::default();
        // Shift+5 types `%` on a US layout, Shift+] types `}`.
        assert_eq!(
            keymap.step(None, &typing("shift-5", "%")),
            Step::Run(Cmd::Split {
                agent: false,
                axis: rampant_protocol::layout::Axis::LeftRight
            })
        );
        assert_eq!(
            keymap.step(None, &typing("shift-]", "}")),
            Step::Run(Cmd::SwapCycle { forward: true })
        );
        // `?` is Shift and `/`; plain `/` searches the files.
        let question = typing("shift-/", "?");
        assert!(question.matches(&parse_key("?").unwrap()));
        assert!(!question.matches(&parse_key("/").unwrap()));
        assert_eq!(
            keymap.step(None, &typing("/", "/")),
            Step::Run(Cmd::SearchFiles)
        );
        // What a key types is no match once Option or Shift is part of
        // the binding.
        assert!(!typing("alt-s", "ß").matches(&parse_key("alt-ß").unwrap()));
        // A key that types its own name matches as pressed.
        assert!(typing("c", "c").matches(&parse_key("c").unwrap()));
        assert!(!typing("c", "c").matches(&parse_key("shift-c").unwrap()));
    }

    #[test]
    fn every_built_in_key_is_one_the_keymap_matches() {
        let keys = Keys::default();
        for (key, name) in keys.default_prefix() {
            let parsed = rampant_model::config::keys::parse_sequence(&key);
            assert!(parsed.is_ok(), "{key}: {parsed:?}");
            assert!(Cmd::from_name(name).is_some(), "{name}");
        }
        for (key, name) in keys.default_direct() {
            assert!(parse_key(&key).is_ok(), "{key}");
            assert!(Cmd::from_name(name).is_some(), "{name}");
        }
        let keymap = Keymap::default();
        assert_eq!(keymap.prefix_keys().count(), keys.default_prefix().len());
        assert_eq!(keymap.direct_keys().count(), keys.default_direct().len());
    }

    #[test]
    fn a_leader_leads_only_to_its_own_sequences() {
        let keymap = Keymap::default();
        let Step::Leader(a) = keymap.step(None, &ks("a")) else {
            panic!("a leads")
        };
        assert_eq!(a.key, "a");
        assert!(!a.sticky, "a c runs once");
        assert_eq!(keymap.step(Some(&a), &ks("c")), Step::Run(Cmd::NewAgentTab));
        // A key that is a sequence's first is nothing after another's.
        assert_eq!(keymap.step(Some(&a), &ks("r")), Step::None);
        let after: Vec<Cmd> = keymap.keys_after(&a).map(|(_, cmd)| cmd).collect();
        assert!(after.contains(&Cmd::NewAgentIn) && !after.iter().any(|c| c.repeats()));
        let Step::Leader(r) = keymap.step(None, &ks("r")) else {
            panic!("r leads")
        };
        assert!(r.sticky, "resizing stays on");
        assert!(keymap.keys_after(&r).all(|(_, cmd)| cmd.repeats()));
        assert!(
            keymap
                .defaults_after(&r)
                .any(|(key, name)| key == "h" && name == "resize-left")
        );
    }
}
