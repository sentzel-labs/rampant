//! What the prefix's card of every key, the list of every key and the
//! strip of a sequence's keys say, as the keymap has the keys: their
//! groups, lines and keycaps, for a front end to lay out and draw.

use std::collections::BTreeMap;

use rampant_model::config::Popup;
use rampant_model::config::keys::{canonical, display_key, parse_key};

use crate::{Cmd, Keymap, Leader, Pressed, Step};

/// Where a row's keys do something: the card dims a row whose keys do
/// nothing where the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Always,
    /// A window of more than one pane.
    Panes,
    /// A worktree of more than one window.
    Windows,
    /// A pane to close.
    Closes,
}

/// A line of the card: the commands whose keys it shows and what they do.
/// The keys come from the keymap; `labels` are how the built-in keys are
/// shown, grouped, and `also` the built-in keys that do the same, shown
/// quieter under the text.
struct Row {
    commands: &'static [&'static str],
    labels: &'static [&'static str],
    also: &'static [&'static str],
    text: &'static str,
    needs: Needs,
}

const fn row(
    commands: &'static [&'static str],
    labels: &'static [&'static str],
    text: &'static str,
) -> Row {
    Row {
        commands,
        labels,
        also: &[],
        text,
        needs: Needs::Always,
    }
}

impl Row {
    const fn needs(self, needs: Needs) -> Self {
        Self { needs, ..self }
    }

    const fn also(self, also: &'static [&'static str]) -> Self {
        Self { also, ..self }
    }
}

/// The card's groups, in order; `Popups` follows them. tmux's own keys
/// (`%` `"` `&` `{` `}` `:`) and the sidebar's `(` `)` work but aren't
/// listed.
const GROUPS: &[(&str, &[Row])] = &[
    (
        "Panes",
        &[
            row(
                &["split-right", "split-down"],
                &["v", "s"],
                "split right / down",
            ),
            row(
                &["focus-left", "focus-down", "focus-up", "focus-right"],
                &["h", "j", "k", "l"],
                "focus pane",
            )
            .needs(Needs::Panes),
            row(
                &[
                    "swap-left",
                    "swap-down",
                    "swap-up",
                    "swap-right",
                    "swap-prev",
                    "swap-next",
                ],
                &["m"],
                "move pane…",
            )
            .needs(Needs::Panes),
            row(&["next-pane"], &["o"], "next pane").needs(Needs::Panes),
            row(&["toggle-zoom"], &["z"], "zoom").needs(Needs::Panes),
            row(
                &["resize-left", "resize-right", "resize-up", "resize-down"],
                &["r"],
                "resize…",
            )
            .needs(Needs::Panes),
            row(&["next-layout"], &["."], "next layout").needs(Needs::Panes),
            row(&["close-pane"], &["x"], "close pane").needs(Needs::Closes),
        ],
    ),
    (
        "Windows",
        &[
            row(&["new-shell-tab"], &["c"], "shell window"),
            row(&["new-shell-in"], &["⌃I"], "shell in…"),
            row(
                &["next-tab", "prev-tab"],
                &["n", "b"],
                "next / previous window",
            )
            .needs(Needs::Windows),
            row(
                &[
                    "tab-1", "tab-2", "tab-3", "tab-4", "tab-5", "tab-6", "tab-7", "tab-8", "tab-9",
                ],
                &["1–9"],
                "window by number",
            )
            .needs(Needs::Windows),
            row(&["last-tab"], &["⇥"], "last window"),
            row(&["choose-window"], &["w"], "choose a window…"),
            row(&["rename-tab"], &[","], "rename window"),
            row(&["close-tab"], &["q"], "close window"),
        ],
    ),
    (
        "Agents: a, then",
        &[
            row(&["new-agent-tab"], &["a c"], "agent window"),
            row(
                &["split-agent-right", "split-agent-down"],
                &["a v", "a s"],
                "agent split right / down",
            ),
            row(&["new-agent-in"], &["a i"], "agent in…"),
            row(&["new-worktree"], &["a n"], "agent in a new worktree"),
        ],
    ),
    (
        "Project",
        &[
            row(&["next-attention"], &["Space"], "next agent that needs you"),
            row(
                &["approve-request", "deny-request"],
                &["y", "u"],
                "allow / deny the request",
            ),
            row(&["copy-last-command"], &["⌃Y"], "copy last command"),
            row(
                &["previous-message", "next-message"],
                &[],
                "previous / next message",
            ),
            row(&["rename-session"], &["$"], "rename session"),
            row(&["archive-session"], &["⌃A"], "archive session"),
            row(&["open-branch"], &["g"], "open branch or PR…"),
            row(&["toggle-changes"], &["d"], "show changes"),
            row(&["toggle-sidebar"], &["⌃S"], "show / hide sidebar"),
            row(&["maximise-changes"], &["⌃E"], "maximise changes"),
            row(&["open-file"], &["f"], "open file…"),
            row(&["search-files"], &["/"], "search files…"),
            row(&["open-in-editor"], &["e"], "open in editor"),
            row(&["switch-project"], &["⌃J"], "switch project…"),
            row(&["last-project"], &["⌃L"], "last project"),
            row(
                &["move-project-up", "move-project-down"],
                &["m u", "m d"],
                "move project up / down",
            ),
            row(&["switch-profile"], &["⌃P"], "switch profile"),
            row(&["toggle-focus"], &["⌃O"], "focus on this project"),
            row(&["remove-worktree"], &["⌃X"], "remove worktree…"),
            row(&["clean-up-worktrees"], &["⌃W"], "clean up worktrees…"),
            row(&["select-theme"], &["t"], "select theme…"),
        ],
    ),
];

/// The card of every key's groups for the keys that run without the
/// prefix, which `show-keys` lists. `labels` are how the built-in keys
/// show, compactly; they stand for every built-in key of the commands.
const DIRECT_GROUPS: &[(&str, &[Row])] = &[
    (
        "Panes",
        &[
            row(
                &["split-right", "split-down"],
                &["⌘D", "⇧⌘D"],
                "split right / down",
            ),
            row(
                &["split-agent-right", "split-agent-down"],
                &["⌘\\", "⇧⌘\\"],
                "agent split right / down",
            ),
            row(
                &["focus-left", "focus-down", "focus-up", "focus-right"],
                &["⌃⌘←↓↑→"],
                "focus pane",
            )
            .also(&["⌥⌘←↓↑→", "⌃⌘HJKL"])
            .needs(Needs::Panes),
            row(
                &["next-pane", "prev-pane"],
                &["⌥⌘]", "⌥⌘["],
                "next / previous pane",
            )
            .needs(Needs::Panes),
            row(
                &["swap-left", "swap-down", "swap-up", "swap-right"],
                &["⌥⇧⌘←↓↑→"],
                "move pane",
            )
            .needs(Needs::Panes),
            row(
                &["resize-left", "resize-down", "resize-up", "resize-right"],
                &["⌃⇧⌘←↓↑→"],
                "resize",
            )
            .needs(Needs::Panes),
            row(&["toggle-zoom"], &["⌃⌘Z", "⇧⌘↩"], "zoom").needs(Needs::Panes),
            row(&["close-pane"], &["⌘W"], "close pane").needs(Needs::Closes),
            row(&["annotate-page"], &["⇧⌘M"], "annotate the local page"),
        ],
    ),
    (
        "Windows",
        &[
            row(
                &["navigate-back", "navigate-forward"],
                &["⌘[", "⌘]"],
                "back / forward",
            ),
            row(&["new-agent-tab"], &["⌘T"], "agent window"),
            row(&["new-shell-tab"], &["⌥⌘T"], "shell window"),
            row(&["reopen-side-chat"], &["⇧⌘T"], "reopen side chat"),
            row(&["new-agent-in"], &["⌘I"], "agent in…"),
            row(&["new-shell-in"], &["⇧⌘I"], "shell in…"),
            row(
                &["next-tab", "prev-tab"],
                &["⇧⌘]", "⇧⌘["],
                "next / previous window",
            )
            .also(&["⌃⌘N", "⌃⌘P"])
            .needs(Needs::Windows),
            row(
                &[
                    "tab-1", "tab-2", "tab-3", "tab-4", "tab-5", "tab-6", "tab-7", "tab-8", "tab-9",
                ],
                &["⌘1–9"],
                "window by number",
            )
            .needs(Needs::Windows),
            row(&["choose-window"], &["⌘P"], "choose a window…"),
            row(&["rename-tab"], &["⇧⌘R"], "rename window"),
            row(&["close-tab"], &["⇧⌘W"], "close window"),
        ],
    ),
    (
        "Project",
        &[
            row(&["new-worktree"], &["⌘N"], "new worktree"),
            row(&["open-branch"], &["⇧⌘N"], "open branch or PR…"),
            row(
                &[
                    "line-1", "line-2", "line-3", "line-4", "line-5", "line-6", "line-7", "line-8",
                    "line-9",
                ],
                &["⌥⌘1–9"],
                "sidebar line by number",
            ),
            row(
                &["next-line", "prev-line"],
                &["⌥⌘J", "⌥⌘K"],
                "next / previous sidebar line",
            ),
            row(&["next-attention"], &["⇧⌘A"], "next agent that needs you"),
            row(
                &["approve-request", "deny-request"],
                &[],
                "allow / deny the request",
            ),
            row(&["copy-last-command"], &[], "copy last command"),
            row(
                &["previous-message", "next-message"],
                &["⌥PageUp", "⌥PageDown"],
                "previous / next message",
            ),
            row(&["rename-session"], &["⌃⌘R"], "rename session"),
            row(&["archive-session"], &["⌃⌘A"], "archive session"),
            row(&["toggle-changes"], &["⌘B"], "show changes"),
            row(&["toggle-sidebar"], &["⌃⌘S"], "show / hide sidebar"),
            row(&["maximise-changes"], &["⇧⌘B"], "maximise changes"),
            row(&["open-project"], &["⌘O"], "open project…"),
            row(&["open-file"], &["⌘E"], "open file…"),
            row(&["search-files"], &["⇧⌘F"], "search files…"),
            row(&["open-in-editor"], &["⇧⌘O"], "open in editor"),
            row(&["switch-project"], &["⌘J"], "switch project…"),
            row(
                &["move-project-up", "move-project-down"],
                &["⌥⇧⌘K", "⌥⇧⌘J"],
                "move project up / down",
            ),
            row(&["switch-profile"], &["⇧⌘U"], "switch profile"),
            row(&["last-profile"], &["⇧⌘J"], "last profile"),
        ],
    ),
    (
        "App",
        &[
            row(&["command-palette"], &["⇧⌘P"], "commands"),
            row(&["show-history"], &[], "history"),
            row(&["show-usage"], &[], "usage"),
            row(&["search"], &["⌘K"], "search past sessions"),
            row(&["find"], &["⌘F"], "find"),
            row(
                &["find-next", "find-prev"],
                &["⌘G", "⇧⌘G"],
                "next / previous match",
            ),
            row(
                &["text-larger", "text-smaller"],
                &["⌘+", "⌘-"],
                "larger / smaller text",
            ),
            row(&["text-reset"], &["⌘0"], "actual text size"),
            row(&["show-keys"], &["⌘/"], "all keys"),
            row(&["show-settings"], &["⌘,"], "settings"),
            row(&["open-config"], &[], "open config file"),
        ],
    ),
];

/// What the strip says of the keys after a sequence's first, by the
/// commands they run; `labels` are how the built-in ones show, grouped.
/// A key after it that runs none of these shows its command's name.
const AFTER: &[Row] = &[
    row(&["new-agent-tab"], &["c"], "agent window"),
    row(
        &["split-agent-right", "split-agent-down"],
        &["v", "s"],
        "agent split right / down",
    ),
    row(&["new-agent-in"], &["i"], "agent in…"),
    row(&["new-worktree"], &["n"], "in a new worktree"),
    row(
        &["resize-left", "resize-down", "resize-up", "resize-right"],
        &["h", "j", "k", "l"],
        "move the divider",
    ),
    row(
        &["swap-left", "swap-down", "swap-up", "swap-right"],
        &["h", "j", "k", "l"],
        "move",
    ),
    row(
        &["swap-next", "swap-prev"],
        &["n", "b"],
        "swap with next / previous",
    ),
    row(
        &["move-project-up", "move-project-down"],
        &["u", "d"],
        "move project up / down",
    ),
];

/// The most keycaps a line of the card shows beside its text; the rest of
/// its keys go under the text.
const MOST_KEYS: usize = 2;

/// A line's keys: the keycaps beside its text, then the keys that do the
/// same, shown quieter under it.
type Keys = (Vec<String>, Vec<String>);

/// The keys `commands` show as the keymap has them: `labels` and `also`,
/// the built-in keys' own grouping, while they are the built-in ones, else
/// the keys now bound, in order. Empty if none is bound.
fn shown(commands: &[&str], labels: &[&str], also: &[&str], keymap: &Keymap) -> Keys {
    let cmds: Vec<Cmd> = commands
        .iter()
        .filter_map(|name| Cmd::from_name(name))
        .collect();
    let bound: Vec<&str> = cmds.iter().flat_map(|cmd| keymap.keys_of(*cmd)).collect();
    let defaults = keymap.default_prefix();
    let defaults: Vec<&str> = (defaults.iter())
        .filter(|(_, name)| commands.contains(name))
        .map(|(key, _)| key.as_str())
        .collect();
    // Single prefix keys have no grouping to preserve.
    let labels = if cfg!(not(target_os = "macos")) && defaults.len() == 1 {
        &[][..]
    } else {
        labels
    };
    shown_keys(&bound, &defaults, labels, also)
}

/// Every key [`shown`] has for `commands`, for the strip.
pub fn strip_keys(commands: &[&str], labels: &[&str], keymap: &Keymap) -> Vec<String> {
    let (mut keys, also) = shown(commands, labels, &[], keymap);
    keys.extend(also);
    keys
}

/// `labels` and `also` while `bound` are the keys of `defaults`, else
/// `bound` as keycaps, in order, past [`MOST_KEYS`] of them under the
/// text.
fn shown_keys(bound: &[&str], defaults: &[&str], labels: &[&str], also: &[&str]) -> Keys {
    // Nothing bound, as when there is no prefix, shows nothing.
    if bound.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let same = |a: &[&str], b: &[&str]| {
        let set = |keys: &[&str]| -> std::collections::BTreeSet<String> {
            keys.iter().map(|k| canonical(k)).collect()
        };
        set(a) == set(b)
    };
    let owned = |keys: &[&str]| -> Vec<String> { keys.iter().map(|l| (*l).to_owned()).collect() };
    if !labels.is_empty() && same(bound, defaults) {
        return (owned(labels), owned(also));
    }
    let mut seen = Vec::new();
    for key in bound.iter().copied() {
        let label = display_key(key);
        if !seen.contains(&label) {
            seen.push(label);
        }
    }
    split_keys(seen)
}

/// `keys` as a line shows them: [`MOST_KEYS`] beside its text, the rest
/// under it.
fn split_keys(mut keys: Vec<String>) -> Keys {
    let also = keys.split_off(keys.len().min(MOST_KEYS));
    (keys, also)
}

/// The keys without the prefix that run `commands`, as [`shown`] has them.
fn shown_direct(commands: &[&str], labels: &[&str], also: &[&str], keymap: &Keymap) -> Keys {
    let cmds: Vec<Cmd> = commands
        .iter()
        .filter_map(|name| Cmd::from_name(name))
        .collect();
    // Show one key per command before listing alternative bindings.
    let mut bound = Vec::new();
    let mut aliases = Vec::new();
    for cmd in cmds {
        let mut keys = keymap
            .direct_keys()
            .filter(|(_, c)| *c == cmd)
            .map(|(key, _)| key);
        bound.extend(keys.next());
        aliases.extend(keys);
    }
    bound.extend(aliases);
    let defaults: Vec<&str> = (keymap.default_direct().iter())
        .filter(|(_, name)| commands.contains(name))
        .map(|(key, _)| key.as_str())
        .collect();
    // The compact direct labels describe the macOS defaults.
    let labels = if cfg!(target_os = "macos") {
        labels
    } else {
        &[][..]
    };
    shown_keys(&bound, &defaults, labels, also)
}

/// The lines of `rows` as `keys` shows each one's keys, the rows left
/// without keys dropped.
fn lines_of(rows: &[Row], here: &Here, keys: impl Fn(&Row) -> Keys) -> Vec<Line> {
    rows.iter()
        .filter_map(|r| {
            let (keys, also) = keys(r);
            (!keys.is_empty()).then(|| Line {
                keys,
                also,
                text: r.text.into(),
                args: None,
                dim: (!here.has(r.needs)).then_some(r.needs),
            })
        })
        .collect()
}

/// The groups of the keys without the prefix as the keymap has them, the
/// popups they open last. A row left without keys is dropped, and a group
/// without rows.
pub fn direct_groups(
    keymap: &Keymap,
    popups: &BTreeMap<String, Popup>,
    here: &Here,
) -> Vec<(&'static str, Vec<Line>)> {
    let mut out: Vec<(&'static str, Vec<Line>)> = (DIRECT_GROUPS.iter())
        .map(|(name, rows)| {
            let lines = lines_of(rows, here, |r| {
                shown_direct(r.commands, r.labels, r.also, keymap)
            });
            (*name, lines)
        })
        .collect();
    out.push(("Scripts", script_lines(keymap, false)));
    out.push(("Popups", popup_lines(keymap, popups, false)));
    out.retain(|(_, lines)| !lines.is_empty());
    out
}

/// Where the keyboard is when the card opens, which its heading names and
/// its dimming follows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Here {
    /// What the selected pane shows: a terminal's program, or "this chat".
    pub title: Option<String>,
    /// The panes of the active window.
    pub panes: usize,
    /// The active window's number, from 1, and how many the worktree has.
    pub window: Option<(usize, usize)>,
    /// Whether there is a pane for `x` to close.
    pub closes: bool,
}

impl Here {
    fn has(&self, needs: Needs) -> bool {
        match needs {
            Needs::Always => true,
            Needs::Panes => self.panes > 1,
            Needs::Windows => self.window.is_some_and(|(_, n)| n > 1),
            Needs::Closes => self.closes,
        }
    }

    /// The card's heading: "⌃F in zsh · 2 panes · window 1 of 4", or
    /// "Keys in zsh" for the list of every key, which `lead` is "Keys" for.
    pub fn heading(&self, lead: &str) -> String {
        let mut text = match &self.title {
            Some(title) => format!("{lead} in {title}"),
            None => lead.to_owned(),
        };
        if self.panes > 1 {
            text.push_str(&format!(" · {} panes", self.panes));
        }
        if let Some((at, n)) = self.window.filter(|(_, n)| *n > 1) {
            text.push_str(&format!(" · window {at} of {n}"));
        }
        text
    }
}

/// A line of the card as it shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The keycaps beside its text.
    pub keys: Vec<String>,
    /// More keys that do the same, under its text.
    pub also: Vec<String>,
    pub text: String,
    /// A popup binding's arguments, shown in mono after its text.
    pub args: Option<String>,
    /// What its keys need that isn't here, when they do nothing here.
    pub dim: Option<Needs>,
}

/// The card's groups of the prefix's keys as the keymap has them, the
/// popups they open last, the rows whose keys do nothing `here` dimmed. A
/// row without keys left is dropped, and a group without rows.
pub fn groups(
    keymap: &Keymap,
    popups: &BTreeMap<String, Popup>,
    here: &Here,
) -> Vec<(&'static str, Vec<Line>)> {
    let mut out: Vec<(&'static str, Vec<Line>)> = (GROUPS.iter())
        .map(|(name, rows)| {
            let lines = lines_of(rows, here, |r| shown(r.commands, r.labels, r.also, keymap));
            (*name, lines)
        })
        .collect();
    out.push(("Scripts", script_lines(keymap, true)));
    out.push(("Popups", popup_lines(keymap, popups, true)));
    out.retain(|(_, lines)| !lines.is_empty());
    out
}

fn script_lines(keymap: &Keymap, prefix: bool) -> Vec<Line> {
    keymap
        .scripts
        .iter()
        .enumerate()
        .filter_map(|(i, (_, script))| {
            let keys: Vec<_> = keymap
                .bound_to(Cmd::Script(i))
                .into_iter()
                .filter(|b| b.direct != prefix)
                .map(|b| display_key(&b.key))
                .collect();
            if keys.is_empty() {
                return None;
            }
            let (keys, also) = split_keys(keys);
            Some(Line {
                keys,
                also,
                text: script.title.clone(),
                args: None,
                dim: None,
            })
        })
        .collect()
}

/// The popups the prefix's keys open, when `prefix`, else those the keys
/// without it do: the popup shell first, for the prefix, then a line for
/// each distinct popup call bound, with every key bound to it, sorted by
/// popup, then arguments, so a popup's variants sit together. A popup
/// reads as its `title`, else its name.
fn popup_lines(keymap: &Keymap, popups: &BTreeMap<String, Popup>, prefix: bool) -> Vec<Line> {
    let mut calls: BTreeMap<(&str, &str), Vec<String>> = BTreeMap::new();
    let bound: Vec<(&str, Cmd)> = if prefix {
        keymap.prefix_keys().collect()
    } else {
        keymap.direct_keys().collect()
    };
    for (key, cmd) in bound {
        let Some(call) = keymap.call(cmd) else {
            continue;
        };
        let keys = calls.entry((&call.name, &call.args)).or_default();
        let key = display_key(key);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    // A plain key before a chord.
    for keys in calls.values_mut() {
        keys.sort_by(|a, b| (a.chars().count(), a).cmp(&(b.chars().count(), b)));
    }
    let shell = if prefix {
        shown(&["toggle-popup"], &["p"], &[], keymap)
    } else {
        Default::default()
    };
    let shell = (!shell.0.is_empty()).then(|| Line {
        keys: shell.0,
        also: shell.1,
        text: "shell".into(),
        args: None,
        dim: None,
    });
    shell
        .into_iter()
        .chain(calls.into_iter().map(|((name, args), keys)| {
            let title = (popups.get(name).and_then(|p| p.title.as_deref())).unwrap_or(name);
            let (keys, also) = split_keys(keys);
            Line {
                keys,
                also,
                text: title.to_owned(),
                args: (!args.is_empty()).then(|| args.to_owned()),
                dim: None,
            }
        }))
        .collect()
}

/// The key that opens the card while the prefix stays armed, unless the
/// keymap binds it.
const CARD_KEY: &str = "?";

/// Whether `pressed` is [`CARD_KEY`], unbound, which opens the card.
pub fn asks_for_card(keymap: &Keymap, pressed: &Pressed) -> bool {
    keymap.step(None, pressed) == Step::None
        && parse_key(CARD_KEY).is_ok_and(|card| pressed.matches(&card))
}

/// [`CARD_KEY`], if the keymap leaves it to open the card.
pub fn card_key(keymap: &Keymap) -> Option<&'static str> {
    Pressed::parse(CARD_KEY)
        .is_some_and(|k| keymap.step(None, &k) == Step::None)
        .then_some(CARD_KEY)
}

/// What the strip after `leader` says: its name, the keys that may follow
/// with what they do, and what Escape does: "done" for one that stays on,
/// "cancel" for one that waits for one key.
pub fn after_leader(
    keymap: &Keymap,
    leader: &Leader,
) -> (String, Vec<(Vec<String>, String)>, &'static str) {
    let prefix = keymap.prefix_label();
    let after: Vec<(&str, Cmd)> = keymap.keys_after(leader).collect();
    let defaults: Vec<(&str, &str)> = keymap.defaults_after(leader).collect();
    let mut covered: Vec<Cmd> = Vec::new();
    let mut entries = Vec::new();
    for row in AFTER {
        let cmds: Vec<Cmd> = (row.commands.iter())
            .filter_map(|n| Cmd::from_name(n))
            .collect();
        let bound: Vec<&str> = (after.iter())
            .filter(|(_, c)| cmds.contains(c))
            .map(|(k, _)| *k)
            .collect();
        if bound.is_empty() {
            continue;
        }
        let built_in: Vec<&str> = (defaults.iter())
            .filter(|(_, n)| row.commands.contains(n))
            .map(|(k, _)| *k)
            .collect();
        covered.extend(cmds);
        let (mut keys, also) = shown_keys(&bound, &built_in, row.labels, row.also);
        keys.extend(also);
        entries.push((keys, row.text.into()));
    }
    for (key, cmd) in after.iter().filter(|(_, c)| !covered.contains(c)) {
        entries.push((vec![display_key(key)], keymap.name_of(*cmd)));
    }
    let only = |is: fn(&Cmd) -> bool| after.iter().all(|(_, c)| is(c));
    let title: String = if leader.sticky && only(|c| matches!(c, Cmd::Resize(_))) {
        "Resize".into()
    } else if leader.sticky
        && only(|c| {
            matches!(
                c,
                Cmd::Swap(_) | Cmd::SwapCycle { .. } | Cmd::StepProject { .. }
            )
        })
    {
        "Move".into()
    } else {
        format!("{prefix} {}", display_key(&leader.key))
    };
    (
        title,
        entries,
        if leader.sticky { "done" } else { "cancel" },
    )
}

/// Splits groups `heights` tall, in order, into at most `n` columns,
/// keeping the tallest column as short as it can be.
pub fn columns(heights: &[usize], n: usize) -> Vec<std::ops::Range<usize>> {
    let len = heights.len();
    let n = n.clamp(1, len.max(1));
    // Each way to cut between groups, as bits, of which there are a few.
    let mut best: Option<(usize, Vec<usize>)> = None;
    for cuts in 0u32..1 << len.saturating_sub(1) {
        if cuts.count_ones() as usize != n - 1 {
            continue;
        }
        let bounds: Vec<usize> = std::iter::once(0)
            .chain((1..len).filter(|at| cuts & 1 << (at - 1) != 0))
            .chain(std::iter::once(len))
            .collect();
        let tallest = (bounds.windows(2))
            .map(|w| heights[w[0]..w[1]].iter().sum::<usize>())
            .max()
            .unwrap_or(0);
        if best.as_ref().is_none_or(|(t, _)| tallest < *t) {
            best = Some((tallest, bounds));
        }
    }
    let bounds = best.map_or_else(|| vec![0, len], |(_, b)| b);
    bounds.windows(2).map(|w| w[0]..w[1]).collect()
}

/// What the dimmed lines' keys need, as the card's foot says it: "Dimmed
/// keys do nothing here: they need a second pane or a second window."
pub fn dim_note(needs: &[Needs]) -> Option<String> {
    let mut words: Vec<&str> = Vec::new();
    for (need, word) in [
        (Needs::Panes, "a second pane"),
        (Needs::Windows, "a second window"),
        (Needs::Closes, "a pane to close"),
    ] {
        if needs.contains(&need) {
            words.push(word);
        }
    }
    let list = match words.as_slice() {
        [] => return None,
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    };
    Some(format!("Dimmed keys do nothing here: they need {list}."))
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
    #[cfg(target_os = "macos")]
    fn ks(s: &str) -> Pressed {
        Pressed::parse(s).unwrap()
    }

    /// The keymap and popups of a config file.
    fn configured(yaml: &str) -> (Keymap, BTreeMap<String, rampant_config::Popup>) {
        let parsed = rampant_config::parse(yaml, "", std::path::Path::new("/"));
        let config = parsed.config.unwrap();
        let interaction = rampant_protocol::Interaction {
            keys: config.keys,
            scripts: config.scripts,
            popups: config.popups,
            popup_sizes: config.popup_sizes,
            ..Default::default()
        };
        (Keymap::new(&interaction), interaction.popups)
    }

    fn line<'a>(groups: &'a [(&str, Vec<Line>)], text: &str) -> &'a Line {
        (groups.iter().flat_map(|(_, lines)| lines))
            .find(|l| l.text == text)
            .unwrap_or_else(|| panic!("no line {text:?}"))
    }

    /// A line's keys, those beside its text, then those under it.
    fn keys(line: &Line) -> Vec<&str> {
        line.keys.iter().chain(&line.also).map(|k| &**k).collect()
    }

    const SPLIT: Here = Here {
        title: None,
        panes: 2,
        window: Some((1, 3)),
        closes: true,
    };

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn shortcut_card_lists_linux_direct_keys_and_replacements() {
        let map = Keymap::default();
        let direct = direct_groups(&map, &BTreeMap::new(), &SPLIT);
        assert_eq!(
            line(&direct, "larger / smaller text").keys,
            ["Ctrl+=", "Ctrl+-"]
        );
        let caps: Vec<_> = direct
            .iter()
            .flat_map(|(_, lines)| lines.iter().flat_map(keys))
            .collect();
        for (key, _) in map.direct_keys() {
            assert!(caps.contains(&display_key(key).as_str()), "{key}");
        }
        let (map, popups) = configured("keys:\n  direct:\n    shift-ctrl-s: show-history\n");
        let direct = direct_groups(&map, &popups, &SPLIT);
        assert_eq!(
            keys(line(&direct, "history")),
            ["Ctrl+Shift+Y", "Ctrl+Shift+S"]
        );
        assert_eq!(map.shortcut(Cmd::Search), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn archive_keys_dispatch_and_follow_the_bindings_in_help() {
        let map = Keymap::default();
        let archive = Some(Cmd::ArchiveSession);
        assert_eq!(map.direct_command(&ks("ctrl-cmd-a")), archive);
        assert_eq!(
            map.direct_command(&ks("shift-cmd-a")),
            Some(Cmd::NextAttention)
        );
        assert_eq!(map.direct_command(&ks("alt-cmd-a")), Some(Cmd::ChooseAgent));
        assert_eq!(map.direct_command(&ks("cmd-a")), None);
        assert_eq!(map.shortcut(Cmd::ArchiveSession).as_deref(), Some("⌃⌘A"));

        let (map, popups) = configured(
            "keys:\n  prefix:\n    ctrl-a: none\n    y: archive-session\n  direct:\n    ctrl-cmd-a: none\n    cmd-y: archive-session\n",
        );
        assert_eq!(map.direct_command(&ks("ctrl-cmd-a")), None);
        assert_eq!(map.command(&ks("ctrl-a")), None);
        assert_eq!(map.direct_command(&ks("cmd-y")), archive);
        assert_eq!(map.command(&ks("y")), archive);
        let direct = direct_groups(&map, &popups, &SPLIT);
        let prefix = groups(&map, &popups, &SPLIT);
        assert_eq!(keys(line(&direct, "archive session")), ["⌘Y"]);
        assert_eq!(keys(line(&prefix, "archive session")), ["y"]);
    }

    #[test]
    fn a_rebound_row_shows_the_keys_now_bound() {
        let (keymap, popups) = configured(
            "keys:\n  prefix:\n    '|': split-right\n    v: none\n    '%': none\n    y: choose-window\n    p: none\n  direct:\n    cmd-b: none\n    ctrl-shift-b: none\n    cmd-e: toggle-changes\n",
        );
        let groups = groups(&keymap, &popups, &SPLIT);
        // Its commands lost their grouping: the keys bound now, in order,
        // two beside the text.
        let split = line(&groups, "split right / down");
        assert_eq!(keys(split), ["|", "s", "\""]);
        assert_eq!(split.also, ["\""]);
        assert_eq!(keys(line(&groups, "choose a window…")), ["w", "y"]);
        // Untouched rows keep their own grouping.
        assert_eq!(
            keys(line(&groups, "agent split right / down")),
            ["a v", "a s"]
        );
        // A row left without keys goes, and a group left without rows.
        assert!(groups.iter().all(|(name, _)| *name != "Popups"));

        for (_, rows) in DIRECT_GROUPS {
            for name in rows.iter().flat_map(|row| row.commands) {
                assert!(Cmd::from_name(name).is_some(), "{name}");
            }
        }
        let direct = direct_groups(&keymap, &popups, &SPLIT);
        assert_eq!(
            keys(line(&direct, "show changes")),
            [by_platform!("⌘E", "Super+E")]
        );
    }

    #[test]
    fn popup_rows_merge_keys_and_sort_by_popup_then_arguments() {
        let (keymap, popups) = configured(
            "popups:\n  notes: { command: n }\n  files: { command: f, title: files }\n  dirs: { command: d, title: dirs-zoxide }\n\
             keys:\n  prefix:\n    ctrl-n: popup notes\n    ctrl-r: popup files -d\n    f: popup files\n    ctrl-f: popup files\n    ctrl-y: popup files  --include-ignored\n    ctrl-d: popup dirs\n",
        );
        let groups = groups(&keymap, &popups, &SPLIT);
        let (name, lines) = groups.last().unwrap();
        assert_eq!(*name, "Popups");
        let shown: Vec<_> = lines
            .iter()
            .map(|l| (keys(l), &*l.text, l.args.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                (vec!["p"], "shell", None),
                (vec![by_platform!("⌃D", "Ctrl+D")], "dirs-zoxide", None),
                (vec!["f", by_platform!("⌃F", "Ctrl+F")], "files", None),
                (
                    vec![by_platform!("⌃Y", "Ctrl+Y")],
                    "files",
                    Some("--include-ignored")
                ),
                (vec![by_platform!("⌃R", "Ctrl+R")], "files", Some("-d")),
                (vec![by_platform!("⌃N", "Ctrl+N")], "notes", None),
            ]
        );
    }

    #[test]
    fn keys_that_do_nothing_here_are_dimmed() {
        let keymap = Keymap::default();
        let dim = |here: &Here, text: &str| {
            line(&groups(&keymap, &BTreeMap::new(), here), text)
                .dim
                .is_some()
        };
        let alone = Here {
            title: Some("this chat".into()),
            panes: 1,
            window: Some((1, 1)),
            closes: false,
        };
        for text in [
            "focus pane",
            "move pane…",
            "next pane",
            "zoom",
            "resize…",
            "next / previous window",
            "window by number",
            "close pane",
        ] {
            assert!(dim(&alone, text), "{text} alone");
            assert!(!dim(&SPLIT, text), "{text} in a split");
        }
        for text in [
            "split right / down",
            "shell window",
            "close window",
            "shell",
        ] {
            assert!(!dim(&alone, text), "{text}");
        }
    }

    #[test]
    fn groups_flow_into_the_fewest_columns_that_keep_the_tallest_short() {
        let heights = [10, 10, 8, 7];
        assert_eq!(columns(&heights, 8), [0..1, 1..2, 2..3, 3..4]);
        assert_eq!(columns(&heights, 2), [0..2, 2..4]);
        assert_eq!(columns(&heights, 3), [0..1, 1..2, 2..4]);
        assert_eq!(columns(&heights, 1), vec![0..4]);
    }

    #[test]
    fn the_foot_says_what_the_dimmed_keys_need() {
        assert_eq!(dim_note(&[Needs::Always]), None);
        assert_eq!(
            dim_note(&[Needs::Windows, Needs::Panes, Needs::Panes]).as_deref(),
            Some("Dimmed keys do nothing here: they need a second pane or a second window.")
        );
    }

    #[test]
    fn the_strip_after_a_sequence_s_first_key_names_what_follows() {
        let keymap = Keymap::default();
        let Step::Leader(r) = keymap.step(None, &Pressed::parse("r").unwrap()) else {
            panic!("r leads")
        };
        let (title, entries, end) = after_leader(&keymap, &r);
        assert_eq!((title.as_str(), end), ("Resize", "done"));
        assert_eq!(
            entries,
            [(
                vec!["h".into(), "j".into(), "k".into(), "l".into()],
                "move the divider".into()
            )]
        );
        let Step::Leader(a) = keymap.step(None, &Pressed::parse("a").unwrap()) else {
            panic!("a leads")
        };
        let (title, _, end) = after_leader(&keymap, &a);
        assert_eq!(
            (title.as_str(), end),
            (by_platform!("⌃F a", "Ctrl+F a"), "cancel")
        );
    }
}
