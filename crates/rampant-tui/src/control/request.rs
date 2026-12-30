//! The control socket's requests: one JSON object a line, named by `op`.

use std::time::Duration;

use serde::Deserialize;

/// How long a `wait` waits unless it says.
pub const WAIT: Duration = Duration::from_secs(10);
/// How long the screen stays the same for `wait` to call it idle, unless
/// the request says.
pub const IDLE: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The frame as text, a line per row, and with `styles` each row's
    /// runs of one style.
    Screen {
        #[serde(default)]
        styles: bool,
    },
    /// Presses keys: tokens such as `C-f ?`, `Enter`, `ctrl-shift-s`.
    Keys { keys: String },
    /// Types text, a key per character.
    Type { text: String },
    /// Pastes text, as a terminal's bracketed paste does.
    Paste { text: String },
    /// Makes the screen this size; headless only.
    Resize { width: u16, height: u16 },
    /// Waits until every condition given holds, or `timeout_ms` passes.
    Wait {
        /// Text the screen is to show.
        #[serde(default)]
        appears: Option<String>,
        /// Text the screen is not to show.
        #[serde(default)]
        disappears: Option<String>,
        /// How long the screen is to have stayed the same.
        #[serde(default)]
        idle_ms: Option<u64>,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    /// The app's state: the connection, focus, sidebar selection, the main
    /// view, the overlay, the prefix.
    State {},
}

/// A `wait`'s conditions, in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Until {
    pub appears: Option<String>,
    pub disappears: Option<String>,
    pub idle: Option<Duration>,
    pub timeout: Duration,
}

impl Request {
    pub fn parse(line: &str) -> Result<Self, String> {
        let request: Self = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if let Self::Resize { width, height } = request
            && (width < 2 || height < 2)
        {
            return Err(format!("{width}x{height} is too small"));
        }
        Ok(request)
    }

    /// A `wait`'s conditions; with none given, it waits for the screen to
    /// be idle.
    pub fn until(&self) -> Option<Until> {
        let Self::Wait {
            appears,
            disappears,
            idle_ms,
            timeout_ms,
        } = self
        else {
            return None;
        };
        let none = appears.is_none() && disappears.is_none() && idle_ms.is_none();
        Some(Until {
            appears: appears.clone(),
            disappears: disappears.clone(),
            idle: idle_ms.map(Duration::from_millis).or(none.then_some(IDLE)),
            timeout: timeout_ms.map_or(WAIT, Duration::from_millis),
        })
    }
}

impl Until {
    /// Whether `screen`, the same for `still`, meets the conditions.
    pub fn met(&self, screen: &str, still: Duration) -> bool {
        self.appears
            .as_ref()
            .is_none_or(|t| screen.contains(t.as_str()))
            && (self.disappears.as_ref()).is_none_or(|t| !screen.contains(t.as_str()))
            && self.idle.is_none_or(|idle| still >= idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_parse_by_op() {
        assert_eq!(
            Request::parse(r#"{"op":"screen"}"#),
            Ok(Request::Screen { styles: false })
        );
        assert_eq!(
            Request::parse(r#"{"op":"screen","styles":true}"#),
            Ok(Request::Screen { styles: true })
        );
        assert_eq!(
            Request::parse(r#"{"op":"keys","keys":"C-f ?"}"#),
            Ok(Request::Keys {
                keys: "C-f ?".into()
            })
        );
        assert_eq!(
            Request::parse(r#"{"op":"paste","text":"hi"}"#),
            Ok(Request::Paste { text: "hi".into() })
        );
        assert_eq!(
            Request::parse(r#"{"op":"resize","width":80,"height":24}"#),
            Ok(Request::Resize {
                width: 80,
                height: 24
            })
        );
        assert_eq!(Request::parse(r#"{"op":"state"}"#), Ok(Request::State {}));
    }

    #[test]
    fn bad_requests_say_why() {
        assert!(Request::parse("not json").is_err());
        let unknown = Request::parse(r#"{"op":"fly"}"#).unwrap_err();
        assert!(unknown.contains("unknown variant"), "{unknown}");
        let extra = Request::parse(r#"{"op":"state","x":1}"#).unwrap_err();
        assert!(extra.contains("unknown field"), "{extra}");
        let missing = Request::parse(r#"{"op":"keys"}"#).unwrap_err();
        assert!(missing.contains("missing field"), "{missing}");
        assert!(Request::parse(r#"{"op":"resize","width":1,"height":9}"#).is_err());
    }

    #[test]
    fn a_wait_without_conditions_waits_for_idle() {
        let until = Request::parse(r#"{"op":"wait"}"#).unwrap().until().unwrap();
        assert_eq!(until.idle, Some(IDLE));
        assert_eq!(until.timeout, WAIT);
        assert!(!until.met("x", Duration::ZERO));
        assert!(until.met("x", IDLE));
    }

    #[test]
    fn a_wait_meets_every_condition_it_gives() {
        let request =
            r#"{"op":"wait","appears":"Connected","disappears":"Connecting","timeout_ms":50}"#;
        let until = Request::parse(request).unwrap().until().unwrap();
        assert_eq!(until.idle, None);
        assert_eq!(until.timeout, Duration::from_millis(50));
        assert!(!until.met("Connecting…", Duration::ZERO));
        assert!(!until.met("Connected Connecting", Duration::ZERO));
        assert!(until.met("● Connected", Duration::ZERO));
        assert_eq!(Request::State {}.until(), None);
    }
}
