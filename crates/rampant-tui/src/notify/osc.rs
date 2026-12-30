//! Desktop notifications through the terminal the TUI runs in: the escape
//! sequences that ask it to post one, OSC 9 (iTerm2's, which Ghostty,
//! WezTerm, kitty, foot and Windows Terminal read too) and OSC 777
//! (rxvt-unicode's `notify`, which carries a title apart from the body:
//! Ghostty, WezTerm, kitty, foot and VTE's terminals read it).
//!
//! A terminal that reads neither ignores them. Inside tmux the sequence is
//! wrapped to pass through to the terminal outside (tmux's
//! `allow-passthrough`). `RAMPANT_TUI_NOTIFY` (`osc9`, `osc777` or `off`)
//! picks one by hand.

/// The variable that picks the sequence by hand.
pub const VAR: &str = "RAMPANT_TUI_NOTIFY";

/// Which sequence the terminal gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flavor {
    /// `OSC 9 ; text`: one text, the title and body joined.
    #[default]
    Nine,
    /// `OSC 777 ; notify ; title ; body`.
    SevenSevenSeven,
    /// None: the user turned them off for this terminal.
    Off,
}

/// How the terminal is reached: the sequence it reads, and whether tmux
/// sits between.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Osc {
    pub flavor: Flavor,
    pub tmux: bool,
}

impl Flavor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nine => "OSC 9",
            Self::SevenSevenSeven => "OSC 777",
            Self::Off => "off",
        }
    }
}

impl Osc {
    /// The sequence for the terminal the environment `var` reads tells of.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let tmux = var("TMUX").is_some_and(|v| !v.is_empty());
        let flavor = match var(VAR).as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("osc9" | "9") => Flavor::Nine,
            Some("osc777" | "777") => Flavor::SevenSevenSeven,
            Some("off" | "none" | "0") => Flavor::Off,
            _ => guess(&var),
        };
        Self { flavor, tmux }
    }

    /// What to write to the terminal for `note`; `None` while off.
    pub fn encode(self, note: &Note) -> Option<String> {
        let title = clean(&note.title);
        let body = clean(&note.body);
        let seq = match self.flavor {
            Flavor::Off => return None,
            Flavor::Nine => {
                let text = match (title.is_empty(), body.is_empty()) {
                    (false, false) => format!("{title}: {body}"),
                    (false, true) => title,
                    (true, _) => body,
                };
                format!("\x1b]9;{}\x07", guard_nine(&text))
            }
            // The title ends at the first `;`.
            Flavor::SevenSevenSeven => {
                format!("\x1b]777;notify;{};{body}\x07", title.replace(';', ","))
            }
        };
        Some(if self.tmux { tmux_wrap(&seq) } else { seq })
    }
}

/// A notification as the terminal shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
}

impl Note {
    /// A banner's content as a note: the subtitle, which places it, leads
    /// the body.
    pub fn of(content: &rampant_view::notify::Content) -> Self {
        let body = match (content.subtitle.trim(), content.body.trim()) {
            ("", body) => body.to_owned(),
            (place, "") => place.to_owned(),
            (place, body) => format!("{place} · {body}"),
        };
        Self {
            title: content.title.trim().to_owned(),
            body,
        }
    }
}

/// The flavor for the terminal the environment names, by what it reads.
fn guess(var: &impl Fn(&str) -> Option<String>) -> Flavor {
    let program = var("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
    let term = var("TERM").unwrap_or_default().to_ascii_lowercase();
    let lc = var("LC_TERMINAL").unwrap_or_default().to_ascii_lowercase();
    let reads_777 = ["ghostty", "wezterm"].contains(&program.as_str())
        || term.contains("ghostty")
        || term.contains("kitty")
        || term.starts_with("foot")
        || term.starts_with("rxvt-unicode")
        || var("KITTY_WINDOW_ID").is_some()
        || var("WEZTERM_PANE").is_some()
        || var("VTE_VERSION").is_some();
    if program == "iterm.app" || lc == "iterm2" {
        Flavor::Nine
    } else if reads_777 {
        Flavor::SevenSevenSeven
    } else {
        Flavor::Nine
    }
}

/// `text` on one line without control characters, which would end the
/// sequence early or be run by the terminal.
fn clean(text: &str) -> String {
    let line: String = (text.chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// OSC 9 starting `<digits>;` is ConEmu's progress and other commands:
/// a text that would read so gets a space before it.
fn guard_nine(text: &str) -> String {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && text[digits..].starts_with(';') {
        format!(" {text}")
    } else {
        text.to_owned()
    }
}

/// `seq` for tmux to hand on to the terminal outside it: in a DCS, each
/// escape doubled.
fn tmux_wrap(seq: &str) -> String {
    format!("\x1bPtmux;{}\x1b\\", seq.replace('\x1b', "\x1b\x1b"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            (vars.iter())
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    fn note(title: &str, body: &str) -> Note {
        Note {
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn the_terminal_picks_the_sequence() {
        let flavor = |vars: &[(&str, &str)]| Osc::detect(env(vars)).flavor;
        assert_eq!(flavor(&[("TERM_PROGRAM", "iTerm.app")]), Flavor::Nine);
        assert_eq!(
            flavor(&[("TERM_PROGRAM", "ghostty")]),
            Flavor::SevenSevenSeven
        );
        assert_eq!(flavor(&[("TERM", "xterm-kitty")]), Flavor::SevenSevenSeven);
        assert_eq!(flavor(&[("TERM", "foot")]), Flavor::SevenSevenSeven);
        assert_eq!(flavor(&[("VTE_VERSION", "7600")]), Flavor::SevenSevenSeven);
        assert_eq!(flavor(&[("TERM", "xterm-256color")]), Flavor::Nine);
        assert_eq!(flavor(&[]), Flavor::Nine);
        // By hand, whatever the terminal.
        assert_eq!(
            flavor(&[("TERM_PROGRAM", "ghostty"), (VAR, "osc9")]),
            Flavor::Nine
        );
        assert_eq!(flavor(&[(VAR, "OFF")]), Flavor::Off);
        assert!(Osc::detect(env(&[("TMUX", "/tmp/tmux-1/default,1,0")])).tmux);
    }

    #[test]
    fn osc_9_joins_the_title_and_body() {
        let osc = Osc::default();
        assert_eq!(
            osc.encode(&note("fix the bug", "Finished")).as_deref(),
            Some("\x1b]9;fix the bug: Finished\x07")
        );
        assert_eq!(
            osc.encode(&note("", "Finished")).as_deref(),
            Some("\x1b]9;Finished\x07")
        );
        // Not to be read as ConEmu's progress.
        assert_eq!(
            osc.encode(&note("", "4;1 done")).as_deref(),
            Some("\x1b]9; 4;1 done\x07")
        );
    }

    #[test]
    fn osc_777_keeps_the_title_apart() {
        let osc = Osc {
            flavor: Flavor::SevenSevenSeven,
            tmux: false,
        };
        assert_eq!(
            osc.encode(&note("a; b", "x; y")).as_deref(),
            Some("\x1b]777;notify;a, b;x; y\x07")
        );
    }

    #[test]
    fn control_characters_cannot_end_the_sequence() {
        let osc = Osc::default();
        let seq = osc.encode(&note("evil\x07\x1b]0;x", "two\nlines")).unwrap();
        assert_eq!(seq, "\x1b]9;evil ]0;x: two lines\x07");
        assert_eq!(seq.matches('\x07').count(), 1);
        assert_eq!(seq.matches('\x1b').count(), 1);
    }

    #[test]
    fn tmux_passes_it_through() {
        let osc = Osc {
            flavor: Flavor::Nine,
            tmux: true,
        };
        assert_eq!(
            osc.encode(&note("t", "b")).as_deref(),
            Some("\x1bPtmux;\x1b\x1b]9;t: b\x07\x1b\\")
        );
    }

    #[test]
    fn off_writes_nothing() {
        let osc = Osc {
            flavor: Flavor::Off,
            tmux: false,
        };
        assert_eq!(osc.encode(&note("t", "b")), None);
    }

    #[test]
    fn a_banner_s_place_leads_its_body() {
        let content = rampant_view::notify::Content {
            title: "fix the bug".into(),
            subtitle: "alpha · main".into(),
            body: "Finished".into(),
            thread: "project:p1".into(),
        };
        assert_eq!(
            Note::of(&content),
            note("fix the bug", "alpha · main · Finished")
        );
    }
}
