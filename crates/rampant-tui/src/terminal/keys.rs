//! Keys from the terminal the TUI runs in, as the shim's key events, which
//! encode them for the program (legacy, application cursor, kitty).
//!
//! The rules are the desktop terminal's (`rampant-terminal-view`'s
//! keyboard), for what a terminal reports instead of a key-down and the
//! text it inserts:
//!
//! - A key that types text is sent as the key, unshifted, with that text:
//!   `A` is `a` with Shift, typing `A`, its shifted key `A`.
//! - Named keys and Ctrl chords are sent without text; so are Alt chords
//!   of named keys.
//! - An Alt chord of a character is Meta: the key with Alt, typing the
//!   character without it. The host terminal decides whether Option is
//!   Meta; what it composes instead arrives as the composed character.
//! - A symbol carries its own Shift (`!`, not Shift-1), as the desktop
//!   names keys by what they type.
//! - An upper case letter without Shift was shifted (German Shift-ö
//!   arrives as `Ö`), unless Caps Lock is on, which types it upper case
//!   without Shift.
//! - Super (⌘) chords are the host's and the TUI's, never the program's.
//!
//! Releases come only from terminals asked for them, which the TUI isn't;
//! a repeat is sent as one.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use rampant_shim_protocol::{InputEvent, Key, KeyKind, Mods};

/// `event` as the program reads it; `None` for keys the protocol has no
/// name for, and for chords that aren't the program's.
pub fn encode(event: &KeyEvent) -> Option<InputEvent> {
    let m = event.modifiers;
    if m.intersects(KeyModifiers::SUPER | KeyModifiers::HYPER) {
        return None;
    }
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.intersects(KeyModifiers::ALT | KeyModifiers::META);
    let mut shift = m.contains(KeyModifiers::SHIFT);
    let kind = match event.kind {
        KeyEventKind::Press => KeyKind::Press,
        KeyEventKind::Repeat => KeyKind::Repeat,
        KeyEventKind::Release => KeyKind::Release,
    };
    let mut text = None;
    let mut shifted_key = None;
    let key = match event.code {
        KeyCode::Char(c) => {
            let lower = c.to_lowercase().collect::<String>();
            if c.is_alphabetic() {
                let caps = event.state.contains(KeyEventState::CAPS_LOCK);
                // A terminal sends the upper case letter, Shift or not.
                shift = (shift && !c.is_lowercase()) || (c.is_uppercase() && !caps);
                if shift {
                    shifted_key = c.to_uppercase().next().filter(|s| lower.chars().ne([*s]));
                }
            } else if c != ' ' {
                // The symbol carries its Shift.
                shift = false;
            }
            if !ctrl {
                // With Alt, what the key types without it.
                text = Some(match (alt, shifted_key) {
                    (true, Some(s)) => s.to_string(),
                    (true, None) => lower.clone(),
                    (false, _) => c.to_string(),
                });
            }
            Key::Char(lower)
        }
        KeyCode::BackTab => {
            shift = true;
            Key::Tab
        }
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Esc => Key::Escape,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::F(n @ 1..=35) => Key::F(n),
        _ => return None,
    };
    let mut bits = 0;
    for (on, bit) in [(shift, Mods::SHIFT), (alt, Mods::ALT), (ctrl, Mods::CTRL)] {
        if on {
            bits |= bit;
        }
    }
    Some(InputEvent::Key {
        key,
        mods: Mods(bits),
        text,
        kind,
        shifted_key,
        base_layout_key: None,
    })
}

/// A key as the config spells one (`ctrl-f`), pressed, as the program
/// reads it: for `send-prefix`, which hands the program the prefix key.
pub fn spelled(key: &str) -> Option<InputEvent> {
    let k = rampant_model::config::keys::parse_key(key).ok()?;
    if k.cmd {
        return None;
    }
    let code = match k.key.as_str() {
        "space" => KeyCode::Char(' '),
        "enter" => KeyCode::Enter,
        "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        name if name.chars().count() == 1 => KeyCode::Char(name.chars().next()?),
        _ => return None,
    };
    let mut modifiers = KeyModifiers::NONE;
    for (on, m) in [
        (k.ctrl, KeyModifiers::CONTROL),
        (k.alt, KeyModifiers::ALT),
        (k.shift, KeyModifiers::SHIFT),
    ] {
        if on {
            modifiers |= m;
        }
    }
    encode(&KeyEvent::new(code, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rampant_client::terminal::fit;
    use rampant_shim_protocol::Features;

    fn ev(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn plain(code: KeyCode) -> KeyEvent {
        ev(code, KeyModifiers::NONE)
    }

    fn press(key: Key, mods: u8, text: Option<&str>) -> InputEvent {
        InputEvent::key(key, Mods(mods), text.map(Into::into))
    }

    fn char_key(c: &str) -> Key {
        Key::Char(c.into())
    }

    #[test]
    fn a_typed_key_is_sent_with_its_text() {
        assert_eq!(
            encode(&plain(KeyCode::Char('a'))),
            Some(press(char_key("a"), 0, Some("a")))
        );
        assert_eq!(
            encode(&plain(KeyCode::Char(' '))),
            Some(press(char_key(" "), 0, Some(" ")))
        );
    }

    #[test]
    fn shifted_letter_carries_its_alternate() {
        let Some(InputEvent::Key {
            key,
            mods,
            text,
            shifted_key,
            ..
        }) = encode(&ev(KeyCode::Char('A'), KeyModifiers::SHIFT))
        else {
            panic!()
        };
        assert_eq!(key, char_key("a"));
        assert_eq!(mods, Mods(Mods::SHIFT));
        assert_eq!(text.as_deref(), Some("A"));
        assert_eq!(shifted_key, Some('A'));
    }

    #[test]
    fn uppercase_letter_without_shift_was_shifted() {
        // German Shift-ö, from a terminal that drops Shift.
        let Some(InputEvent::Key {
            key,
            mods,
            shifted_key,
            ..
        }) = encode(&plain(KeyCode::Char('Ö')))
        else {
            panic!()
        };
        assert_eq!(key, char_key("ö"));
        assert_eq!(mods, Mods(Mods::SHIFT));
        assert_eq!(shifted_key, Some('Ö'));
    }

    #[test]
    fn caps_lock_types_uppercase_without_shift() {
        let mut a = plain(KeyCode::Char('A'));
        a.state = KeyEventState::CAPS_LOCK;
        assert_eq!(encode(&a), Some(press(char_key("a"), 0, Some("A"))));
        a.kind = KeyEventKind::Repeat;
        let Some(InputEvent::Key { kind, text, .. }) = encode(&a) else {
            panic!()
        };
        assert_eq!((kind, text.as_deref()), (KeyKind::Repeat, Some("A")));
    }

    #[test]
    fn named_keys_and_ctrl_chords_are_sent_without_text() {
        for (code, key) in [
            (KeyCode::Esc, Key::Escape),
            (KeyCode::Enter, Key::Enter),
            (KeyCode::Tab, Key::Tab),
            (KeyCode::Backspace, Key::Backspace),
            (KeyCode::PageUp, Key::PageUp),
            (KeyCode::F(5), Key::F(5)),
            (KeyCode::F(35), Key::F(35)),
        ] {
            assert_eq!(encode(&plain(code)), Some(press(key, 0, None)), "{code:?}");
        }
        assert_eq!(
            encode(&ev(KeyCode::Char('w'), KeyModifiers::CONTROL)),
            Some(press(char_key("w"), Mods::CTRL, None))
        );
        assert_eq!(
            encode(&ev(KeyCode::Char(' '), KeyModifiers::CONTROL)),
            Some(press(char_key(" "), Mods::CTRL, None))
        );
        assert_eq!(
            encode(&ev(KeyCode::Left, KeyModifiers::ALT)),
            Some(press(Key::Left, Mods::ALT, None))
        );
        // Ctrl-C is the program's interrupt.
        assert_eq!(
            encode(&ev(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(press(char_key("c"), Mods::CTRL, None))
        );
        assert_eq!(
            encode(&ev(KeyCode::BackTab, KeyModifiers::SHIFT)),
            Some(press(Key::Tab, Mods::SHIFT, None))
        );
    }

    #[test]
    fn alt_chords_are_meta_typing_the_key_without_alt() {
        assert_eq!(
            encode(&ev(KeyCode::Char('b'), KeyModifiers::ALT)),
            Some(press(char_key("b"), Mods::ALT, Some("b")))
        );
        let Some(InputEvent::Key { text, mods, .. }) = encode(&ev(
            KeyCode::Char('B'),
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        )) else {
            panic!()
        };
        assert_eq!(text.as_deref(), Some("B"));
        assert_eq!(mods, Mods(Mods::ALT | Mods::SHIFT));
        // What the host's Option composed is plain text.
        assert_eq!(
            encode(&plain(KeyCode::Char('∫'))),
            Some(press(char_key("∫"), 0, Some("∫")))
        );
    }

    #[test]
    fn symbols_carry_their_shift() {
        assert_eq!(
            encode(&ev(KeyCode::Char('!'), KeyModifiers::SHIFT)),
            Some(press(char_key("!"), 0, Some("!")))
        );
        assert_eq!(
            encode(&plain(KeyCode::Char('@'))),
            Some(press(char_key("@"), 0, Some("@")))
        );
    }

    #[test]
    fn a_non_ascii_layout_types_its_own_letters() {
        assert_eq!(
            encode(&plain(KeyCode::Char('с'))),
            Some(press(char_key("с"), 0, Some("с")))
        );
        let Some(InputEvent::Key {
            key, shifted_key, ..
        }) = encode(&ev(KeyCode::Char('С'), KeyModifiers::SHIFT))
        else {
            panic!()
        };
        assert_eq!(key, char_key("с"));
        assert_eq!(shifted_key, Some('С'));
    }

    #[test]
    fn command_chords_and_unknown_keys_are_ignored() {
        assert_eq!(encode(&ev(KeyCode::Char('v'), KeyModifiers::SUPER)), None);
        for code in [
            KeyCode::Char('h'),
            KeyCode::Char('j'),
            KeyCode::Up,
            KeyCode::Right,
        ] {
            let chord = ev(code, KeyModifiers::CONTROL | KeyModifiers::SUPER);
            assert_eq!(encode(&chord), None, "{code:?}");
        }
        assert_eq!(encode(&plain(KeyCode::F(36))), None);
        assert_eq!(encode(&plain(KeyCode::CapsLock)), None);
    }

    #[test]
    fn the_prefix_key_is_sent_as_spelled() {
        assert_eq!(
            spelled("ctrl-f"),
            Some(press(char_key("f"), Mods::CTRL, None))
        );
        assert_eq!(spelled("cmd-k"), None);
    }

    #[test]
    fn events_fit_the_negotiated_features() {
        let mut repeat = plain(KeyCode::Char('j'));
        repeat.kind = KeyEventKind::Repeat;
        let repeat = encode(&repeat).unwrap();
        assert_eq!(
            fit(repeat, Features::EMPTY),
            vec![press(char_key("j"), 0, Some("j"))]
        );
        let mut release = plain(KeyCode::Char('j'));
        release.kind = KeyEventKind::Release;
        assert_eq!(fit(encode(&release).unwrap(), Features::EMPTY), vec![]);
    }
}
