//! Text formatting shared across the app.

pub use rampant_core::fmt::{bytes, gib, plural};

/// `secs` as `42s`, `3m 05s` or `1h 02m`.
pub fn duration(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    }
}

/// `n` with its thousands apart: "13,336".
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `text` with its first letter a capital. A name that goes on with a capital,
/// such as iPhone, stays as it is spelled.
pub fn capitalised(text: &str) -> String {
    if text.chars().nth(1).is_some_and(char::is_uppercase) {
        return text.to_owned();
    }
    let mut chars = text.chars();
    (chars.next().into_iter())
        .flat_map(char::to_uppercase)
        .chain(chars)
        .collect()
}

/// `ms` as the local time of day, with the date when it isn't today.
pub fn clock(ms: i64, now: i64) -> String {
    use chrono::{Local, TimeZone as _};
    let at = |ms| Local.timestamp_millis_opt(ms).single();
    match (at(ms), at(now)) {
        (Some(t), Some(n)) if t.date_naive() == n.date_naive() => t.format("%H:%M").to_string(),
        (Some(t), _) => t.format("%b %-d %H:%M").to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_keeps_its_spelling_at_the_start_of_a_sentence() {
        assert_eq!(capitalised("iPhone 17 is closed"), "iPhone 17 is closed");
        assert_eq!(
            capitalised("all simulators stopped"),
            "All simulators stopped"
        );
        assert_eq!(capitalised("a device"), "A device");
        assert_eq!(capitalised(""), "");
    }

    #[test]
    fn thousands_are_set_apart() {
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1284), "1,284");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
