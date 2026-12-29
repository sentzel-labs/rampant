//! Keys: crossterm's key events as the keymap's [`Pressed`] keys, and the
//! prefix, as the desktop app has it: the prefix key arms it, the next key
//! runs one command of the keymap ([`Keymap::step`]) or leads a sequence,
//! and `?` opens the card of every key. Direct keys
//! ([`Keymap::direct_command`]) run theirs without it.
//!
//! What no binding takes goes to the focused pane, then to the TUI's own
//! keys ([`Local`]).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use rampant_keymap::{Cmd, Keymap, Leader, Pressed, Step, card};
use rampant_model::config::keys::Canonical;

/// `event` as the keymap matches keys; `None` for a release, and for a
/// key the keymap has no name for (media keys, lone modifiers).
///
/// A terminal sends what a key types, not which key it is, so a symbol is
/// the key itself, without Shift, and types itself, as `?` does; an upper
/// case letter is Shift and the letter.
pub fn pressed(event: &KeyEvent) -> Option<Pressed> {
    if event.kind == KeyEventKind::Release {
        return None;
    }
    let m = event.modifiers;
    let mut key = Canonical {
        ctrl: m.contains(KeyModifiers::CONTROL),
        alt: m.intersects(KeyModifiers::ALT | KeyModifiers::META),
        shift: m.contains(KeyModifiers::SHIFT),
        cmd: m.contains(KeyModifiers::SUPER),
        fn_: false,
        key: String::new(),
    };
    let mut typed = None;
    key.key = match event.code {
        KeyCode::Char(' ') => {
            typed = (!key.ctrl && !key.cmd).then(|| " ".to_owned());
            "space".to_owned()
        }
        KeyCode::Char(c) if c.is_alphabetic() => {
            let lower: String = c.to_lowercase().collect();
            // Shift is held when the letter is upper case, whatever the
            // terminal says of it: Ctrl+Shift+F often arrives as Ctrl+F.
            key.shift = c.is_uppercase() || (key.shift && key.ctrl);
            if !key.ctrl && !key.cmd {
                typed = Some(c.to_string());
            }
            lower
        }
        KeyCode::Char(c) => {
            // The symbol carries its Shift.
            key.shift = false;
            if !key.ctrl && !key.cmd {
                typed = Some(c.to_string());
            }
            c.to_string()
        }
        KeyCode::BackTab => {
            key.shift = true;
            "tab".to_owned()
        }
        KeyCode::F(n) => format!("f{n}"),
        code => named(code)?.to_owned(),
    };
    Some(Pressed { key, typed })
}

/// The keymap's name for a key that types nothing.
fn named(code: KeyCode) -> Option<&'static str> {
    Some(match code {
        KeyCode::Enter => "enter",
        KeyCode::Esc => "escape",
        KeyCode::Tab => "tab",
        KeyCode::Backspace => "backspace",
        KeyCode::Delete => "delete",
        KeyCode::Insert => "insert",
        KeyCode::Up => "up",
        KeyCode::Down => "down",
        KeyCode::Left => "left",
        KeyCode::Right => "right",
        KeyCode::Home => "home",
        KeyCode::End => "end",
        KeyCode::PageUp => "pageup",
        KeyCode::PageDown => "pagedown",
        _ => return None,
    })
}

/// Whether `pressed` is `key`, as the config spells one, matched as a
/// binding is.
pub fn is(pressed: &Pressed, key: &str) -> bool {
    rampant_model::config::keys::parse_key(key).is_ok_and(|k| pressed.matches(&k))
}

/// The prefix's state between keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefix {
    armed: bool,
    /// The first key of a sequence, pressed: the prefix waits for the key
    /// after it.
    leader: Option<Leader>,
    /// The card of every key is open.
    card: bool,
}

/// What a key did to the prefix and the keymap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Runs this command.
    Run(Cmd),
    /// The prefix is armed now, or still is: a sequence's first key, or the
    /// card opened.
    Armed,
    /// The armed prefix took the key and let go: Escape, or a key that
    /// runs nothing after it, which is never typed.
    Disarmed { unbound: Option<String> },
    /// No binding takes the key: it goes to the focused pane.
    Unbound,
}

impl Prefix {
    pub fn is_armed(&self) -> bool {
        self.armed
    }

    /// The sequence the armed prefix waits in, if any.
    pub fn leader(&self) -> Option<&Leader> {
        self.leader.as_ref().filter(|_| self.armed)
    }

    /// Whether the armed prefix shows the card of every key.
    pub fn card_open(&self) -> bool {
        self.armed && self.card
    }

    /// Arms the prefix with the card open, as `show-keys` does.
    pub fn open_card(&mut self) {
        self.armed = true;
        self.leader = None;
        self.card = true;
    }

    pub fn disarm(&mut self) {
        *self = Self::default();
    }

    /// What `pressed` does, with the prefix as it stands; arms, leads or
    /// disarms the prefix as the key says.
    pub fn resolve(&mut self, keymap: &Keymap, pressed: &Pressed) -> Resolved {
        if !self.armed {
            let prefix = keymap.prefix_key.as_deref();
            if prefix.is_some_and(|k| is(pressed, k)) {
                self.armed = true;
                return Resolved::Armed;
            }
            return match keymap.direct_command(pressed) {
                Some(cmd) => Resolved::Run(cmd),
                None => Resolved::Unbound,
            };
        }
        let escape = is(pressed, "escape");
        if let Some(leader) = self.leader.clone() {
            return match keymap.step(Some(&leader), pressed) {
                // One that stays on runs and waits for more.
                Step::Run(cmd) if leader.sticky => Resolved::Run(cmd),
                Step::Run(cmd) => {
                    self.disarm();
                    Resolved::Run(cmd)
                }
                _ => {
                    self.disarm();
                    Resolved::Disarmed {
                        unbound: (!escape && !leader.sticky).then(|| describe(pressed)),
                    }
                }
            };
        }
        if !self.card && card::asks_for_card(keymap, pressed) {
            self.card = true;
            return Resolved::Armed;
        }
        match keymap.step(None, pressed) {
            Step::Run(cmd) => {
                self.disarm();
                Resolved::Run(cmd)
            }
            Step::Leader(leader) => {
                self.card = false;
                self.leader = Some(leader);
                Resolved::Armed
            }
            Step::None => {
                self.disarm();
                Resolved::Disarmed {
                    unbound: (!escape).then(|| describe(pressed)),
                }
            }
        }
    }
}

/// How a key is shown in a message: as the keymap shows keys.
pub fn describe(pressed: &Pressed) -> String {
    if let Some(typed) = pressed.typed.as_ref().filter(|t| t.trim() == t.as_str()) {
        return typed.clone();
    }
    let k = &pressed.key;
    let mut spelled = String::new();
    for (on, name) in [
        (k.ctrl, "ctrl-"),
        (k.alt, "alt-"),
        (k.shift, "shift-"),
        (k.cmd, "cmd-"),
    ] {
        if on {
            spelled.push_str(name);
        }
    }
    spelled.push_str(&k.key);
    rampant_model::config::keys::display_key(&spelled)
}

/// The TUI's own keys, which run when neither a binding nor the focused
/// pane takes a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local {
    Quit,
    Up,
    Down,
    Top,
    Bottom,
    Open,
    /// Gives the keyboard to the other side: the sidebar or the pane.
    SwapFocus,
    /// Back to the sidebar, closing what is open over it.
    Back,
}

/// The TUI's own meaning of `pressed`, if it has one.
pub fn local(pressed: &Pressed) -> Option<Local> {
    let keys: &[(&str, Local)] = &[
        ("ctrl-c", Local::Quit),
        ("q", Local::Quit),
        ("up", Local::Up),
        ("k", Local::Up),
        ("down", Local::Down),
        ("j", Local::Down),
        ("home", Local::Top),
        ("g", Local::Top),
        ("end", Local::Bottom),
        ("shift-g", Local::Bottom),
        ("enter", Local::Open),
        ("tab", Local::SwapFocus),
        ("escape", Local::Back),
    ];
    (keys.iter())
        .find(|(key, _)| is(pressed, key))
        .map(|(_, l)| *l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventState;
    use rampant_protocol::layout::Direction;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn canonical(key: &str) -> Canonical {
        rampant_model::config::keys::parse_key(key).unwrap()
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Pressed {
        pressed(&key(code, modifiers)).unwrap()
    }

    #[test]
    fn a_control_letter_is_the_key_with_control_typing_nothing() {
        let p = press(KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert_eq!(p.key, canonical("ctrl-f"));
        assert_eq!(p.typed, None);
    }

    #[test]
    fn a_letter_types_itself_and_upper_case_is_shift() {
        let p = press(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(p.key, canonical("j"));
        assert_eq!(p.typed.as_deref(), Some("j"));
        let p = press(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(p.key, canonical("shift-g"));
        assert!(is(&p, "shift-g"));
        // Some terminals send no Shift with the upper case letter.
        let p = press(KeyCode::Char('G'), KeyModifiers::NONE);
        assert_eq!(p.key, canonical("shift-g"));
    }

    #[test]
    fn a_symbol_is_itself_without_shift() {
        let p = press(KeyCode::Char('?'), KeyModifiers::SHIFT);
        assert_eq!(p.key, canonical("?"));
        assert_eq!(p.typed.as_deref(), Some("?"));
        assert!(is(&p, "?"));
        let p = press(KeyCode::Char('%'), KeyModifiers::SHIFT);
        assert!(is(&p, "%"));
    }

    #[test]
    fn named_keys_have_the_keymap_s_names() {
        for (code, name) in [
            (KeyCode::Enter, "enter"),
            (KeyCode::Esc, "escape"),
            (KeyCode::Tab, "tab"),
            (KeyCode::Up, "up"),
            (KeyCode::PageDown, "pagedown"),
            (KeyCode::F(5), "f5"),
            (KeyCode::Char(' '), "space"),
        ] {
            assert_eq!(press(code, KeyModifiers::NONE).key, canonical(name));
        }
        assert_eq!(
            press(KeyCode::BackTab, KeyModifiers::SHIFT).key,
            canonical("shift-tab")
        );
        assert_eq!(
            press(KeyCode::Left, KeyModifiers::ALT | KeyModifiers::CONTROL).key,
            canonical("ctrl-alt-left")
        );
        assert_eq!(
            press(KeyCode::Char('k'), KeyModifiers::SUPER).key,
            canonical("cmd-k")
        );
    }

    #[test]
    fn releases_and_unnamed_keys_are_none() {
        let mut release = key(KeyCode::Char('a'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert_eq!(pressed(&release), None);
        assert_eq!(pressed(&key(KeyCode::CapsLock, KeyModifiers::NONE)), None);
    }

    fn keymap() -> Keymap {
        Keymap::default()
    }

    fn p(key: &str) -> Pressed {
        let mut pressed = Pressed::parse(key).unwrap();
        let k = &pressed.key;
        if !k.ctrl && !k.cmd && !k.alt && k.key.chars().count() == 1 {
            pressed.typed = Some(k.key.clone());
        }
        pressed
    }

    #[test]
    fn the_prefix_arms_and_its_next_key_runs_a_command() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        assert_eq!(prefix.resolve(&keymap, &p("ctrl-f")), Resolved::Armed);
        assert!(prefix.is_armed());
        assert_eq!(
            prefix.resolve(&keymap, &p("j")),
            Resolved::Run(Cmd::Focus(Direction::Down))
        );
        assert!(!prefix.is_armed());
        // Without the prefix the key is the pane's.
        assert_eq!(prefix.resolve(&keymap, &p("j")), Resolved::Unbound);
    }

    #[test]
    fn a_sequence_waits_for_its_second_key() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        prefix.resolve(&keymap, &p("ctrl-f"));
        assert_eq!(prefix.resolve(&keymap, &p("a")), Resolved::Armed);
        assert_eq!(prefix.leader().map(|l| l.key.as_str()), Some("a"));
        assert_eq!(
            prefix.resolve(&keymap, &p("c")),
            Resolved::Run(Cmd::NewAgentTab)
        );
        assert!(!prefix.is_armed());
    }

    #[test]
    fn a_sticky_sequence_stays_on_until_another_key() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        prefix.resolve(&keymap, &p("ctrl-f"));
        prefix.resolve(&keymap, &p("r"));
        assert_eq!(
            prefix.resolve(&keymap, &p("h")),
            Resolved::Run(Cmd::Resize(Direction::Left))
        );
        assert_eq!(
            prefix.resolve(&keymap, &p("l")),
            Resolved::Run(Cmd::Resize(Direction::Right))
        );
        assert!(prefix.is_armed());
        assert_eq!(
            prefix.resolve(&keymap, &p("escape")),
            Resolved::Disarmed { unbound: None }
        );
        assert!(!prefix.is_armed());
    }

    #[test]
    fn question_mark_opens_the_card_and_keeps_the_prefix() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        prefix.resolve(&keymap, &p("ctrl-f"));
        assert_eq!(prefix.resolve(&keymap, &p("?")), Resolved::Armed);
        assert!(prefix.card_open());
        assert_eq!(
            prefix.resolve(&keymap, &p("n")),
            Resolved::Run(Cmd::StepTab { forward: true })
        );
        assert!(!prefix.card_open());
    }

    #[test]
    fn an_unbound_key_disarms_and_is_named() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        prefix.resolve(&keymap, &p("ctrl-f"));
        assert_eq!(
            prefix.resolve(&keymap, &p("ctrl-q")),
            Resolved::Disarmed {
                unbound: Some(describe(&p("ctrl-q")))
            }
        );
        prefix.resolve(&keymap, &p("ctrl-f"));
        assert_eq!(
            prefix.resolve(&keymap, &p("escape")),
            Resolved::Disarmed { unbound: None }
        );
    }

    #[test]
    fn the_prefix_key_twice_sends_the_prefix() {
        let keymap = keymap();
        let mut prefix = Prefix::default();
        prefix.resolve(&keymap, &p("ctrl-f"));
        assert_eq!(
            prefix.resolve(&keymap, &p("ctrl-f")),
            Resolved::Run(Cmd::SendPrefix)
        );
    }

    #[test]
    fn the_tui_s_own_keys() {
        assert_eq!(local(&p("q")), Some(Local::Quit));
        assert_eq!(local(&p("ctrl-c")), Some(Local::Quit));
        assert_eq!(local(&p("k")), Some(Local::Up));
        assert_eq!(local(&p("down")), Some(Local::Down));
        assert_eq!(local(&p("shift-g")), Some(Local::Bottom));
        assert_eq!(local(&p("enter")), Some(Local::Open));
        assert_eq!(local(&p("x")), None);
    }
}
