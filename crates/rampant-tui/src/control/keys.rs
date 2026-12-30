//! Keys as the control socket spells them: `C-f`, `ctrl-shift-s`, `Enter`,
//! `?`, `x`, a token each, as a terminal would send them.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The key events `keys` names, whitespace between tokens.
pub fn parse_keys(keys: &str) -> Result<Vec<KeyEvent>, String> {
    let events: Vec<_> = keys
        .split_whitespace()
        .map(parse_key)
        .collect::<Result<_, _>>()?;
    if events.is_empty() {
        return Err("no keys given".into());
    }
    Ok(events)
}

/// The key events typing `text` sends: a key per character, a newline as
/// Enter and a tab as Tab.
pub fn typed(text: &str) -> Vec<KeyEvent> {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            '\t' => KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            c => char_key(c, KeyModifiers::NONE),
        })
        .collect()
}

/// The modifier prefixes, Emacs's and the config's spellings.
const MODIFIERS: &[(&str, KeyModifiers)] = &[
    ("c-", KeyModifiers::CONTROL),
    ("ctrl-", KeyModifiers::CONTROL),
    ("m-", KeyModifiers::ALT),
    ("a-", KeyModifiers::ALT),
    ("alt-", KeyModifiers::ALT),
    ("opt-", KeyModifiers::ALT),
    ("s-", KeyModifiers::SHIFT),
    ("shift-", KeyModifiers::SHIFT),
    ("d-", KeyModifiers::SUPER),
    ("cmd-", KeyModifiers::SUPER),
    ("super-", KeyModifiers::SUPER),
];

/// One token: modifiers, then a character or a key's name.
pub fn parse_key(token: &str) -> Result<KeyEvent, String> {
    let mut rest = token;
    let mut modifiers = KeyModifiers::NONE;
    // A lone character is itself, so `S` and `-` aren't prefixes.
    while rest.chars().count() > 1 {
        let lower = rest.to_ascii_lowercase();
        let Some((prefix, m)) = MODIFIERS.iter().find(|(p, _)| lower.starts_with(p)) else {
            break;
        };
        if rest.len() == prefix.len() {
            break;
        }
        modifiers |= *m;
        rest = &rest[prefix.len()..];
    }
    let mut chars = rest.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Ok(char_key(c, modifiers));
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "enter" | "return" | "ret" | "cr" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "bs" | "backspace" => KeyCode::Backspace,
        "del" | "delete" => KeyCode::Delete,
        "ins" | "insert" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pgup" | "pageup" => KeyCode::PageUp,
        "pgdn" | "pagedown" => KeyCode::PageDown,
        "space" | "spc" => KeyCode::Char(' '),
        name => match name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=24) => KeyCode::F(n),
            _ => return Err(format!("unknown key {token:?}")),
        },
    };
    // Shift-Tab arrives as BackTab.
    if code == KeyCode::Tab && modifiers.contains(KeyModifiers::SHIFT) {
        return Ok(KeyEvent::new(KeyCode::BackTab, modifiers));
    }
    Ok(KeyEvent::new(code, modifiers))
}

/// A character key as a terminal sends it: an upper case letter with
/// Shift, Shift and a letter as the upper case letter.
fn char_key(c: char, mut modifiers: KeyModifiers) -> KeyEvent {
    let c = if c.is_alphabetic() && modifiers.contains(KeyModifiers::SHIFT) {
        c.to_uppercase().next().unwrap_or(c)
    } else {
        c
    };
    if c.is_uppercase() {
        modifiers |= KeyModifiers::SHIFT;
    }
    KeyEvent::new(KeyCode::Char(c), modifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn tokens_name_keys_and_their_modifiers() {
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(
            parse_keys("C-f ? Enter").unwrap(),
            [
                key(KeyCode::Char('f'), ctrl),
                key(KeyCode::Char('?'), KeyModifiers::NONE),
                key(KeyCode::Enter, KeyModifiers::NONE),
            ]
        );
        assert_eq!(
            parse_key("ctrl-shift-s").unwrap(),
            key(KeyCode::Char('S'), ctrl | KeyModifiers::SHIFT)
        );
        assert_eq!(
            parse_key("M-x").unwrap(),
            key(KeyCode::Char('x'), KeyModifiers::ALT)
        );
        assert_eq!(
            parse_key("S").unwrap(),
            key(KeyCode::Char('S'), KeyModifiers::SHIFT)
        );
        assert_eq!(
            parse_key("-").unwrap(),
            key(KeyCode::Char('-'), KeyModifiers::NONE)
        );
        assert_eq!(parse_key("C--").unwrap(), key(KeyCode::Char('-'), ctrl));
        assert_eq!(
            parse_key("S-Tab").unwrap(),
            key(KeyCode::BackTab, KeyModifiers::SHIFT)
        );
        assert_eq!(
            parse_key("esc").unwrap(),
            key(KeyCode::Esc, KeyModifiers::NONE)
        );
        assert_eq!(
            parse_key("f12").unwrap(),
            key(KeyCode::F(12), KeyModifiers::NONE)
        );
        assert_eq!(
            parse_key("space").unwrap(),
            key(KeyCode::Char(' '), KeyModifiers::NONE)
        );
    }

    #[test]
    fn unknown_keys_and_empty_sequences_are_refused() {
        assert!(parse_key("hyper").unwrap_err().contains("unknown key"));
        assert!(parse_key("f99").is_err());
        assert!(parse_key("C-").is_err());
        assert_eq!(parse_keys("  ").unwrap_err(), "no keys given");
    }

    #[test]
    fn text_types_a_key_per_character() {
        assert_eq!(
            typed("aB\n"),
            [
                key(KeyCode::Char('a'), KeyModifiers::NONE),
                key(KeyCode::Char('B'), KeyModifiers::SHIFT),
                key(KeyCode::Enter, KeyModifiers::NONE),
            ]
        );
    }
}
