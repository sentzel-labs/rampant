//! The settings page without GPUI: its sections, and the rows of those
//! changed on the page, each a config key with what it is called, what it
//! says and how its value is changed. The values in force are rampantd's
//! (`AppConfig::settings`); a control asks it to write its one key.

use rampant_config::{Setting, Source, ThemeId};

/// How a row's value is changed.
#[derive(Clone, Copy)]
pub enum Control {
    /// A switch between two values.
    Toggle { on: &'static str, off: &'static str },
    /// One of a few values, side by side: each value and its label.
    Segments(&'static [(&'static str, &'static str)]),
    /// One of several values, in a menu: each value and its label. A
    /// value in force that isn't among them is listed as it is written.
    Select(&'static [(&'static str, &'static str)]),
    /// A notification sound: none or one of macOS's.
    Sound,
    /// `ui.theme`: the system's appearance, or one theme and which.
    Theme,
    /// `ui.light_theme` / `ui.dark_theme`: any theme.
    ThemeId(Target),
    /// `ui.spinner`: working indicator animation style, with live previews.
    Spinner,
    /// `ui.spinner_color`: theme-aware colour presets (or a custom `#rrggbb`).
    SpinnerColor,
    /// A number changed a step at a time.
    Step { step: f32, min: f32, max: f32 },
    /// Shown as it is in force, and edited in the file.
    Fixed,
}

/// A setting the page changes: its key, what it is called and says, and
/// how it is changed.
pub struct Row {
    pub key: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub control: Control,
}

pub const fn row(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    control: Control,
) -> Row {
    Row {
        key,
        label,
        about,
        control,
    }
}

/// Rows that belong together, under a heading on a page long enough to
/// need one.
pub struct Group {
    pub title: Option<&'static str>,
    pub rows: &'static [Row],
}

pub const SWITCH: Control = Control::Toggle {
    on: "true",
    off: "false",
};

/// The heading of the group that holds the list of agents.
pub const NEW_SESSIONS: &str = "New sessions";

pub const AGENTS: &[Group] = &[
    // The list of agents and the presets, which are not rows.
    Group {
        title: Some(NEW_SESSIONS),
        rows: &[],
    },
    Group {
        title: Some("While running"),
        rows: &[
            row(
                "agents.idle_stop",
                "Stop idle agents after",
                "An agent waiting for a prompt this long has its process stopped to free memory. Its next prompt resumes the conversation.",
                Control::Select(&[
                    ("off", "Never"),
                    ("15m", "15 minutes"),
                    ("30m", "30 minutes"),
                    ("1h", "1 hour"),
                    ("2h", "2 hours"),
                    ("4h", "4 hours"),
                    ("8h", "8 hours"),
                    ("1d", "1 day"),
                ]),
            ),
            row(
                "agents.auto_continue",
                "Continue after a usage limit",
                "When a usage limit ends a turn, send a short prompt to go on once the limit resets.",
                SWITCH,
            ),
            row(
                "power.keep_awake",
                "Keep the machine awake while agents work",
                "While any agent's turn runs. The display may still sleep.",
                Control::Toggle {
                    on: "while_working",
                    off: "off",
                },
            ),
        ],
    },
    Group {
        title: Some("Session names"),
        rows: &[
            row(
                "titles.generate",
                "Name sessions with a model",
                "Ask a model for a short title once a session has its first prompt. Without it the prompt is the title.",
                SWITCH,
            ),
            row(
                "titles.harness",
                "Agent for titles",
                "The agent that writes titles and names branches. Unset, the first of Claude Code, Codex and Pi installed.",
                Control::Segments(&[("claude", "Claude Code"), ("codex", "Codex"), ("pi", "Pi")]),
            ),
            row(
                "titles.model",
                "Model for titles",
                "What the agent for titles is given as --model. Unset, haiku for Claude Code and the agent's default model for Codex and Pi.",
                Control::Select(&[("haiku", "haiku"), ("sonnet", "sonnet"), ("opus", "opus")]),
            ),
        ],
    },
];

pub const NOTIFICATIONS: &[Group] = &[
    Group {
        title: None,
        rows: &[row(
            "notifications.banners",
            "Show banners for",
            "Everything includes finished turns and terminal programs. Sounds are set on their own, below.",
            Control::Select(&[
                ("everything", "Everything"),
                ("needs_you", "Only when an agent needs you"),
            ]),
        )],
    },
    Group {
        title: Some("Sounds"),
        rows: &[
            row(
                "notifications.sound.needs_you",
                "An agent needs you",
                "A question, an approval or a failure.",
                Control::Sound,
            ),
            row(
                "notifications.sound.finished",
                "An agent finished",
                "A turn that ended while you weren't looking at it.",
                Control::Sound,
            ),
            row(
                "notifications.sound.shell",
                "A terminal program notifies",
                "A notification from a program in a terminal.",
                Control::Sound,
            ),
        ],
    },
];

pub const APPEARANCE: &[Group] = &[Group {
    title: None,
    rows: &[
        row(
            "ui.theme",
            "Theme",
            "The app's colours: one theme, or one for light and one for dark mode as the system switches.",
            Control::Theme,
        ),
        row(
            "ui.light_theme",
            "Light theme",
            "Used while the system is in light mode.",
            Control::ThemeId(Target::Light),
        ),
        row(
            "ui.dark_theme",
            "Dark theme",
            "Used while the system is in dark mode.",
            Control::ThemeId(Target::Dark),
        ),
        row(
            "ui.text_size",
            "Text size",
            "The size of the app's body text in pixels. The rest of the interface scales with it; terminals have their own size.",
            Control::Step {
                step: 1.,
                min: rampant_config::Ui::MIN_TEXT_SIZE as f32,
                max: rampant_config::Ui::MAX_TEXT_SIZE as f32,
            },
        ),
        row(
            "ui.spinner",
            "Working indicator",
            "How working agents and spinners animate.",
            Control::Spinner,
        ),
        row(
            "ui.spinner_color",
            "Working indicator colour",
            "Colour of the working indicator: spinners and running status icons. Named colours adapt to the active theme; config.yaml also accepts #rrggbb.",
            Control::SpinnerColor,
        ),
        row(
            "ui.inactive_pane_opacity",
            "Unselected pane opacity",
            "How opaque a split's panes other than the selected one are drawn, from 0 to 1. At 1 they aren't faded.",
            Control::Step {
                step: 0.1,
                min: 0.,
                max: 1.,
            },
        ),
    ],
}];

pub const STATUS_BAR: &[Group] = &[Group {
    title: None,
    rows: &[row(
        "status_bar.usage.style",
        "Plan usage meters",
        "How the status bar draws each provider's plan usage.",
        Control::Segments(&[("columns", "Columns"), ("stacked", "Stacked")]),
    )],
}];

pub const SIDEBAR: &[Group] = &[Group {
    title: None,
    rows: &[
        row(
            "sidebar.sort",
            "Sidebar order",
            "As you arranged projects and worktrees, or each project's most recently active worktrees and rows first, projects keeping your order: an agent moves up when its turn starts or ends, or when it starts waiting on you. The sidebar's sort button overrides this until it changes.",
            Control::Segments(&[("manual", "Manual"), ("activity", "By activity")]),
        ),
        row(
            "ui.project_icons",
            "Project icons",
            "Shows an icon beside each project in the sidebar. The icons you chose are kept while this is off.",
            SWITCH,
        ),
        row(
            "sidebar.hide_project_chevrons",
            "Hide project chevrons",
            "Leaves out the chevron before each project. Click a project's heading to fold it. Has no effect while project icons are off.",
            Control::Toggle {
                on: "true",
                off: "false",
            },
        ),
        row(
            "github.show_new",
            "New on GitHub",
            "The issues and pull requests counted beside a project. Automatic is Everything for repositories you own, For me for others. Off never checks. A project's own menu can override this.",
            Control::Segments(&[
                ("auto", "Automatic"),
                ("everything", "Everything"),
                ("for_me", "For me"),
                ("off", "Off"),
            ]),
        ),
        row(
            "sidebar.outside_processes",
            "List processes Rampant didn't start",
            "A process found working in a worktree gets a line in its card.",
            Control::Toggle {
                on: "all",
                off: "none",
            },
        ),
    ],
}];

pub const TERMINAL: &[Group] = &[
    Group {
        title: Some("Text and colours"),
        rows: &[
            row(
                "terminal.theme",
                "Colours",
                "The app theme's terminal colours, or Ghostty's config with its theme, font size and cursor, kept in step as it changes. Keys set here win over Ghostty's.",
                Control::Segments(&[("app", "App theme"), ("ghostty", "Ghostty")]),
            ),
            row(
                "terminal.font_family",
                "Font",
                "A monospaced family, or a list tried in order. Also the font of code, diffs and tool output.",
                Control::Fixed,
            ),
            row(
                "terminal.font_size",
                "Font size",
                "In points.",
                Control::Step {
                    step: 1.,
                    min: rampant_config::TerminalFont::MIN_SIZE,
                    max: rampant_config::TerminalFont::MAX_SIZE,
                },
            ),
            row(
                "terminal.line_height",
                "Line height",
                "As a multiple of the font size.",
                Control::Step {
                    step: 0.1,
                    min: rampant_config::TerminalFont::MIN_LINE_HEIGHT,
                    max: rampant_config::TerminalFont::MAX_LINE_HEIGHT,
                },
            ),
            row(
                "terminal.padding_color",
                "Padding colour",
                "What colours the space round a terminal's grid.",
                Control::Select(&[
                    ("background", "Background"),
                    ("extend", "Extend"),
                    ("extend-always", "Extend always"),
                ]),
            ),
        ],
    },
    Group {
        title: Some("Behaviour"),
        rows: &[
            row(
                "terminal.copy_on_select",
                "Copy on select",
                "Selecting text with the mouse copies it.",
                SWITCH,
            ),
            row(
                "terminal.option_as_meta",
                "Option as Meta",
                "Option chords reach the terminal's program as Meta instead of typing characters.",
                SWITCH,
            ),
            row(
                "terminal.cursor_blink",
                "Blinking cursor",
                "A program can still ask for one when this is off.",
                SWITCH,
            ),
            row(
                "terminal.scrollback",
                "Scrollback",
                "Lines of history a terminal keeps.",
                Control::Fixed,
            ),
        ],
    },
    Group {
        title: Some("Shell"),
        rows: &[
            row(
                "terminal.shell",
                "Shell",
                "The shell terminals run.",
                Control::Fixed,
            ),
            row(
                "terminal.shell_integration",
                "Shell integration",
                "New zsh and bash terminals report when a command finishes, so one out of view gets a mark. Your shell's files aren't changed.",
                SWITCH,
            ),
            row(
                "terminal.remain_on_exit",
                "Keep a pane whose program exits",
                "The pane stays, showing how it ended, instead of closing.",
                SWITCH,
            ),
        ],
    },
    Group {
        title: Some("Popup shell"),
        rows: &[
            row(
                "terminal.popup_scope",
                "Popup shell",
                "One popup shell for each worktree, or one shared by all of them.",
                Control::Segments(&[("worktree", "Per worktree"), ("global", "Shared")]),
            ),
            row(
                "terminal.popup_size",
                "Popup shell size",
                "A preset's name, a share of the window, or a width and height.",
                Control::Fixed,
            ),
        ],
    },
];

pub const DEVICES: &[Group] = &[Group {
    title: None,
    rows: &[
        row(
            "devices.enabled",
            "Give worktrees a device of their own",
            "An iOS Simulator beside the chat, for you and your agents to run and test apps in. Needs Xcode with an iOS Simulator installed. Turning this off shuts down Rampant's simulators and keeps their apps and data.",
            SWITCH,
        ),
        row(
            "devices.max",
            "Devices at once",
            "Automatic runs as many as free memory has room for.",
            Control::Segments(&[
                ("auto", "Automatic"),
                ("1", "1"),
                ("2", "2"),
                ("3", "3"),
                ("4", "4"),
            ]),
        ),
    ],
}];

/// A section of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Agents,
    Servers,
    Notifications,
    Appearance,
    StatusBar,
    Sidebar,
    Terminal,
    /// Only where there are devices.
    Devices,
    Projects,
    Profiles,
    Keys,
    Commands,
    All,
}

impl Section {
    /// Those changed on the page, then those mostly edited in the file.
    pub const ORDINARY: [Self; 9] = [
        Self::Agents,
        Self::Servers,
        Self::Notifications,
        Self::Appearance,
        Self::StatusBar,
        Self::Sidebar,
        Self::Terminal,
        Self::Devices,
        Self::Projects,
    ];
    pub const ADVANCED: [Self; 4] = [Self::Profiles, Self::Keys, Self::Commands, Self::All];

    pub fn id(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Servers => "servers",
            Self::Notifications => "notifications",
            Self::Appearance => "appearance",
            Self::StatusBar => "status-bar",
            Self::Terminal => "terminal",
            Self::Devices => "devices",
            Self::Sidebar => "sidebar",
            Self::Profiles => "profiles",
            Self::Keys => "keys",
            Self::Commands => "commands",
            Self::Projects => "projects",
            Self::All => "all",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Agents => "Agents",
            Self::Servers => "Servers",
            Self::Notifications => "Notifications",
            Self::Appearance => "Appearance",
            Self::StatusBar => "Status bar",
            Self::Terminal => "Terminal",
            Self::Devices => "Devices",
            Self::Sidebar => "Sidebar",
            Self::Profiles => "Profiles",
            Self::Keys => "Keys",
            Self::Commands => "Scripts and popups",
            Self::Projects => "Projects and worktrees",
            Self::All => "All settings",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Agents => {
                "A session's model and effort come from its agent's own settings or a preset."
            }
            Self::Servers => {
                "Connect Linux servers over SSH to run agents that keep working while this machine sleeps."
            }
            Self::Notifications => {
                "Banners when an agent or a terminal program wants you while you aren't looking, and the sound of each kind."
            }
            Self::StatusBar => {
                "What stands at either end of the bar, in this order. Drag to reorder."
            }
            Self::Appearance | Self::Sidebar | Self::Terminal | Self::Devices => "",
            Self::Profiles => {
                "Profiles separate your accounts, such as work and personal, within one Rampant. Each has its own harness sign-ins, credentials and project roots, and the sidebar shows the active profile's projects."
            }
            Self::Keys => "The file's own bindings, over the built-in ones.",
            Self::Commands => "Personal commands for the palette or a key, and popup sizes.",
            Self::Projects => {
                "Where projects are found, what opens them and how worktrees are kept."
            }
            Self::All => "Every setting in force, as rampant config show lists them.",
        }
    }

    /// The docs page that explains the section: the link's label and the
    /// page's path on the docs site.
    pub fn docs(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Profiles => Some(("Learn about profiles", "/profiles-and-history/#profiles")),
            Self::Keys => Some(("Learn about keys", "/keyboard-shortcuts/")),
            Self::Commands => Some((
                "Learn about scripts and popups",
                "/configuration/#keyboard-shortcuts-and-prefix-key",
            )),
            Self::StatusBar => Some(("Learn about the status bar", "/status-bar/")),
            Self::Devices => Some(("Learn about devices", "/devices/")),
            Self::Projects => Some(("Learn about worktrees", "/worktrees/")),
            Self::All => Some(("Learn about config.yaml", "/configuration/")),
            _ => None,
        }
    }

    pub fn groups(self) -> &'static [Group] {
        match self {
            Self::Agents => AGENTS,
            Self::Notifications => NOTIFICATIONS,
            Self::Appearance => APPEARANCE,
            Self::StatusBar => STATUS_BAR,
            Self::Terminal => TERMINAL,
            Self::Devices => DEVICES,
            Self::Sidebar => SIDEBAR,
            _ => &[],
        }
    }

    pub fn rows(self) -> impl Iterator<Item = &'static Row> {
        self.groups().iter().flat_map(|group| group.rows)
    }

    /// The settings a section lists as they are in force, after its rows.
    pub fn lists(self, setting: &Setting) -> bool {
        let key = setting.key.as_str();
        let under = |prefixes: &[&str]| prefixes.iter().any(|p| key.starts_with(p));
        match self {
            Self::Agents => under(&["agents.presets."]),
            Self::Profiles => under(&["profiles"]),
            // The built-in bindings are Show keys' to list.
            Self::Keys => {
                key == "keys.prefix_key" || (under(&["keys."]) && setting.source != Source::Default)
            }
            Self::Commands => under(&["scripts.", "popups.", "popup_sizes."]),
            Self::Projects => {
                under(&["worktree.", "history."])
                    || ["editor", "agents.direnv"].contains(&key)
                    || ["retention.keep", "retention.prune_every"].contains(&key)
            }
            Self::All => true,
            _ => false,
        }
    }
}

/// The setting a theme is chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// The one shown, whatever the system's appearance.
    Theme,
    /// The one shown while the system is light, as the app follows it.
    Light,
    /// The one shown while the system is dark, likewise.
    Dark,
}

impl Target {
    /// Its key in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Theme => "ui.theme",
            Self::Light => "ui.light_theme",
            Self::Dark => "ui.dark_theme",
        }
    }

    /// The themes to offer first.
    pub fn kinds(self) -> Kinds {
        match self {
            Self::Theme => Kinds::All,
            Self::Light => Kinds::Light,
            Self::Dark => Kinds::Dark,
        }
    }
}

/// Which themes the picker lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kinds {
    All,
    Dark,
    Light,
}

impl Kinds {
    pub const EACH: [Self; 3] = [Self::All, Self::Dark, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn has(self, id: ThemeId) -> bool {
        match self {
            Self::All => true,
            Self::Dark => id.is_dark(),
            Self::Light => !id.is_dark(),
        }
    }

    /// The one after or before this, wrapping.
    pub fn step(self, forward: bool) -> Self {
        let n = Self::EACH.len();
        let by = if forward { 1 } else { n - 1 };
        Self::EACH[(self as usize + by) % n]
    }
}

/// Copied from the GPUI app's settings page tests, for the rows kept here.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_devices_can_be_chosen_as_rampant_runs() {
        let max = DEVICES[0].rows.iter().find(|r| r.key == "devices.max");
        let Control::Segments(options) = max.unwrap().control else {
            panic!("not segments");
        };
        let numbers = (1..=rampant_config::Devices::LIMIT).map(|n| n.to_string());
        let all: Vec<String> = std::iter::once("auto".to_owned()).chain(numbers).collect();
        assert!(options.iter().map(|(value, _)| *value).eq(all));
    }

    /// The app's agent list and status bar section write keys of their
    /// own besides these rows; those stay with the app.
    #[test]
    fn every_row_names_a_key_of_its_own() {
        // Every section is in the page's list, once.
        let mut ids: Vec<_> = (Section::ORDINARY.iter().chain(&Section::ADVANCED))
            .map(|s| s.id())
            .collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 13);
        let mut keys: Vec<_> = (Section::ORDINARY.iter())
            .flat_map(|s| s.rows())
            .map(|r| r.key)
            .collect();
        let rows = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), rows);
        // Each is a fixed key rampantd publishes.
        let parsed = rampant_config::Parsed::defaults();
        let settings = rampant_config::settings(parsed.config.as_ref().unwrap(), &parsed);
        for key in keys {
            assert!(settings.iter().any(|s| s.key == key), "{key}");
        }
    }
}
