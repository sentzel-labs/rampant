//! The palette's table of commands and the menu bar's, as the desktop app
//! has them (`rampant-app`'s `palette.rs` `SPECS` and `menu_bar.rs`
//! `MENUS`), with nothing of GPUI: what each command is called, the group
//! it is listed in and the words that find it besides its title.
//!
//! The desktop app goes once the TUI has its features; until then the two
//! tables are kept the same by hand.

/// What a command acts on, which is how the palette groups them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Windows,
    Panes,
    Agents,
    Worktrees,
    View,
    Popups,
    Scripts,
    App,
}

/// The groups in the order the palette lists them.
pub const GROUPS: [Group; 8] = [
    Group::Windows,
    Group::Panes,
    Group::Agents,
    Group::Worktrees,
    Group::View,
    Group::Popups,
    Group::Scripts,
    Group::App,
];

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Windows => "Windows",
            Group::Panes => "Panes",
            Group::Agents => "Agents",
            Group::Worktrees => "Worktrees",
            Group::View => "View",
            Group::Scripts => "Scripts",
            Group::Popups => "Popups",
            Group::App => "App",
        }
    }
}

/// A command the palette lists.
#[derive(Debug)]
pub struct Spec {
    /// Its name in the config file.
    pub name: &'static str,
    pub title: &'static str,
    /// The title once the command's toggle is on, if it is one.
    pub on_title: Option<&'static str>,
    pub group: Group,
    /// Words that find it besides its title and name.
    pub keywords: &'static str,
}

const fn spec(
    name: &'static str,
    title: &'static str,
    group: Group,
    keywords: &'static str,
) -> Spec {
    Spec {
        name,
        title,
        on_title: None,
        group,
        keywords,
    }
}

const fn toggle(
    name: &'static str,
    title: &'static str,
    on_title: &'static str,
    group: Group,
    keywords: &'static str,
) -> Spec {
    Spec {
        name,
        title,
        on_title: Some(on_title),
        group,
        keywords,
    }
}

/// What the file manager is called here.
const REVEAL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Reveal in File Manager"
};

/// The commands a key can name that the palette leaves out, and why.
/// Every other command of the config file has a row, which the tests
/// hold to.
pub const UNLISTED: &[(&str, &str)] = &[
    ("tab-N", "the chooser and the tab numbers do it better"),
    ("line-N", "the sidebar's numbers do it better"),
    ("send-prefix", "it only means something after the prefix"),
    ("command-palette", "it is the palette"),
];

/// Every command listed, in the order a tie keeps: each of the config
/// file's but those [`UNLISTED`] leaves out.
pub const SPECS: &[Spec] = &[
    spec(
        "new-shell-tab",
        "New shell window",
        Group::Windows,
        "terminal tab create",
    ),
    spec(
        "new-agent-tab",
        "New agent window",
        Group::Windows,
        "session tab create",
    ),
    spec(
        "open-project",
        "Open project…",
        Group::Windows,
        "add folder directory repository browse create",
    ),
    spec(
        "new-shell-in",
        "New shell window in…",
        Group::Windows,
        "terminal tab worktree project open",
    ),
    spec(
        "new-agent-in",
        "Open agent in project…",
        Group::Windows,
        "session tab worktree project new",
    ),
    spec(
        "choose-window",
        "Choose a window",
        Group::Windows,
        "tree switch tab jump",
    ),
    spec(
        "navigate-back",
        "Back",
        Group::Windows,
        "history previous chat terminal",
    ),
    spec(
        "navigate-forward",
        "Forward",
        Group::Windows,
        "history next chat terminal",
    ),
    spec("next-tab", "Next window", Group::Windows, "tab"),
    spec("prev-tab", "Previous window", Group::Windows, "tab"),
    spec(
        "last-tab",
        "Last window",
        Group::Windows,
        "tab recent toggle back",
    ),
    spec("rename-tab", "Rename window", Group::Windows, "tab title"),
    spec("close-tab", "Close window", Group::Windows, "tab kill"),
    spec(
        "split-right",
        "Split right",
        Group::Panes,
        "shell vertical beside",
    ),
    spec(
        "split-down",
        "Split down",
        Group::Panes,
        "shell horizontal below",
    ),
    spec(
        "split-agent-right",
        "Split right with an agent",
        Group::Panes,
        "vertical beside",
    ),
    spec(
        "split-agent-down",
        "Split down with an agent",
        Group::Panes,
        "horizontal below",
    ),
    spec("next-pane", "Next pane", Group::Panes, "cycle focus"),
    spec("prev-pane", "Previous pane", Group::Panes, "cycle focus"),
    spec(
        "focus-left",
        "Focus the pane to the left",
        Group::Panes,
        "move select",
    ),
    spec(
        "focus-down",
        "Focus the pane below",
        Group::Panes,
        "move select",
    ),
    spec(
        "focus-up",
        "Focus the pane above",
        Group::Panes,
        "move select",
    ),
    spec(
        "focus-right",
        "Focus the pane to the right",
        Group::Panes,
        "move select",
    ),
    spec(
        "swap-prev",
        "Swap with the previous pane",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "swap-next",
        "Swap with the next pane",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "swap-left",
        "Swap with the pane to the left",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "swap-down",
        "Swap with the pane below",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "swap-up",
        "Swap with the pane above",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "swap-right",
        "Swap with the pane to the right",
        Group::Panes,
        "move reorder",
    ),
    spec(
        "rotate-panes",
        "Rotate panes",
        Group::Panes,
        "move reorder shift cycle",
    ),
    spec(
        "next-layout",
        "Next layout",
        Group::Panes,
        "split turn vertical horizontal side by side stacked main grid arrange direction",
    ),
    spec(
        "resize-left",
        "Move the divider left",
        Group::Panes,
        "resize grow shrink",
    ),
    spec(
        "resize-down",
        "Move the divider down",
        Group::Panes,
        "resize grow shrink",
    ),
    spec(
        "resize-up",
        "Move the divider up",
        Group::Panes,
        "resize grow shrink",
    ),
    spec(
        "resize-right",
        "Move the divider right",
        Group::Panes,
        "resize grow shrink",
    ),
    toggle(
        "toggle-zoom",
        "Zoom pane",
        "Unzoom pane",
        Group::Panes,
        "maximise fullscreen",
    ),
    spec("close-pane", "Close pane", Group::Panes, "kill"),
    spec(
        "close-terminal",
        "Close terminal",
        Group::Panes,
        "shell kill",
    ),
    spec(
        "annotate-page",
        "Annotate the local page",
        Group::Panes,
        "browser web page mark area region screenshot capture note comment",
    ),
    spec(
        "toggle-browser",
        "Toggle the local page",
        Group::Panes,
        "browser web page localhost preview open hide show globe",
    ),
    toggle(
        "toggle-device",
        "Show device",
        "Hide device",
        Group::Panes,
        "ios simulator iphone ipad open start phone screen",
    ),
    spec(
        "look-back-device",
        "Look back on device",
        Group::Panes,
        "ios simulator recording timeline replay history crash scrub past",
    ),
    spec(
        "inspect-device",
        "Inspect device",
        Group::Panes,
        "ios simulator element view source code annotate note point pick",
    ),
    spec(
        "close-device",
        "Close device",
        Group::Panes,
        "ios simulator iphone ipad shut down stop quit free memory",
    ),
    spec(
        "choose-device",
        "Open device…",
        Group::Panes,
        "ios simulator iphone ipad choose kind model new",
    ),
    toggle(
        "maximise-browser",
        "Maximise the local page",
        "Put the local page beside the chat",
        Group::Panes,
        "browser web page localhost preview expand wider full",
    ),
    spec(
        "clear-browser-data",
        "Clear browser data",
        Group::Panes,
        "local page project cookies logins sign out site storage cache reset",
    ),
    spec(
        "toggle-browser-notes",
        "Show browser notes",
        Group::Panes,
        "browser web page annotate tray notes kept marked areas",
    ),
    spec(
        "toggle-popup",
        "Popup shell",
        Group::Panes,
        "scratch floating terminal",
    ),
    spec(
        "next-attention",
        "Next agent that needs you",
        Group::Agents,
        "attention waiting approval finished",
    ),
    spec(
        "rename-session",
        "Rename session",
        Group::Agents,
        "title name agent",
    ),
    spec(
        "copy-session-link",
        "Copy session link",
        Group::Agents,
        "mention chip reference paste id",
    ),
    spec(
        "copy-last-command",
        "Copy last command",
        Group::Agents,
        "shell terminal code block clipboard paste run reply",
    ),
    spec(
        "previous-message",
        "Previous message",
        Group::Agents,
        "jump prompt question turn up chat scroll",
    ),
    spec(
        "next-message",
        "Next message",
        Group::Agents,
        "jump prompt question turn down chat scroll end",
    ),
    spec(
        "copy-debug-info",
        "Copy session debug info",
        Group::Agents,
        "bug report diagnostics ids paths transcript",
    ),
    spec(
        "reopen-side-chat",
        "Reopen side chat",
        Group::Agents,
        "btw side question closed undo restore",
    ),
    spec(
        "search",
        "Search past sessions",
        Group::Agents,
        "history resume continue transcript find",
    ),
    spec(
        "show-history",
        "Show history",
        Group::Agents,
        "past sessions browse transcripts resume continue fork trash",
    ),
    spec(
        "focus-composer",
        "Focus composer",
        Group::Agents,
        "prompt input type write message reply chat",
    ),
    spec(
        "attach-files",
        "Attach files…",
        Group::Agents,
        "attachment upload image video picture screenshot paperclip file picker add",
    ),
    spec(
        "stop-turn",
        "Stop the turn",
        Group::Agents,
        "interrupt cancel abort halt esc agent",
    ),
    spec(
        "approve-request",
        "Allow the agent's request once",
        Group::Agents,
        "approve approval permission accept yes command tool",
    ),
    spec(
        "deny-request",
        "Deny the agent's request",
        Group::Agents,
        "reject refuse approval permission decline no command tool",
    ),
    spec(
        "fork-session",
        "Fork from the latest reply",
        Group::Agents,
        "session branch copy duplicate clone conversation here",
    ),
    spec(
        "edit-last-prompt",
        "Rewind to an earlier prompt…",
        Group::Agents,
        "rewind undo back retry redo here session",
    ),
    spec(
        "edit-queued-prompt",
        "Edit the latest queued prompt",
        Group::Agents,
        "queue change message follow-up waiting session",
    ),
    spec(
        "hand-over",
        "Continue in another agent…",
        Group::Agents,
        "hand over handover switch harness claude codex pi agy opencode session",
    ),
    toggle(
        "move-to-worktree",
        "Move to worktree…",
        "Don't move to worktree",
        Group::Agents,
        "continue chat session branch checkout main cancel",
    ),
    spec(
        "choose-model",
        "Choose model…",
        Group::Agents,
        "switch change set session opus sonnet gpt",
    ),
    spec(
        "choose-mode",
        "Choose mode…",
        Group::Agents,
        "switch change permission plan accept edits bypass approvals cycle",
    ),
    spec(
        "choose-agent",
        "Choose agent…",
        Group::Agents,
        "switch change harness provider claude codex pi agy opencode antigravity",
    ),
    spec(
        "choose-effort",
        "Choose reasoning effort…",
        Group::Agents,
        "switch change thinking think level",
    ),
    // Titled by what marking the session does now.
    toggle(
        "toggle-read",
        "Mark as unread",
        "Mark as read",
        Group::Agents,
        "seen unseen session finished",
    ),
    spec(
        "snooze-session",
        "Snooze session…",
        Group::Agents,
        "later defer remind postpone hide until",
    ),
    spec(
        "wake-session",
        "Wake session",
        Group::Agents,
        "unsnooze snoozed back now",
    ),
    spec(
        "stop-agent",
        "Stop the agent's process",
        Group::Agents,
        "kill quit free memory idle session",
    ),
    spec(
        "archive-session",
        "Archive session",
        Group::Agents,
        "settle done finish finished complete resolve dismiss hide archive close",
    ),
    spec(
        "restore-session",
        "Restore an archived session…",
        Group::Agents,
        "settled unsettle undo show list archived done unarchive",
    ),
    spec(
        "next-line",
        "Next sidebar line",
        Group::Worktrees,
        "down agent worktree",
    ),
    spec(
        "prev-line",
        "Previous sidebar line",
        Group::Worktrees,
        "up agent worktree",
    ),
    spec(
        "new-worktree",
        "New worktree",
        Group::Worktrees,
        "branch create",
    ),
    spec(
        "open-branch",
        "Open branch or PR…",
        Group::Worktrees,
        "pull request checkout check out switch remote worktree review",
    ),
    spec(
        "open-file",
        "Open file…",
        Group::Worktrees,
        "find go to quick name path view",
    ),
    spec(
        "search-files",
        "Search files…",
        Group::Worktrees,
        "find in text content grep regex code",
    ),
    // Not a toggle: titled by what is selected.
    toggle(
        "open-in-editor",
        "Open worktree in editor",
        "Open folder in editor",
        Group::Worktrees,
        "zed code vscode",
    ),
    spec(
        "reveal-in-finder",
        REVEAL,
        Group::Worktrees,
        "worktree folder open files directory show",
    ),
    spec(
        "remove-worktree",
        "Remove worktree…",
        Group::Worktrees,
        "delete branch",
    ),
    spec(
        "rebase-worktree",
        "Rebase onto its base",
        Group::Worktrees,
        "branch update main sync",
    ),
    spec(
        "merge-worktree",
        "Merge into its base",
        Group::Worktrees,
        "branch land finish integrate main",
    ),
    spec(
        "update-main",
        "Update main checkout",
        Group::Worktrees,
        "pull fetch sync behind remote origin latest fast-forward branch",
    ),
    spec(
        "merge-and-remove-worktree",
        "Merge into its base and remove…",
        Group::Worktrees,
        "branch land finish integrate main delete done",
    ),
    spec(
        "copy-branch-name",
        "Copy branch name",
        Group::Worktrees,
        "clipboard git",
    ),
    spec(
        "set-up-worktrees",
        "Set up worktrees…",
        Group::Worktrees,
        "project rampant.yaml env copy files dependencies install hooks configure",
    ),
    spec(
        "clean-up-worktrees",
        "Clean up worktrees…",
        Group::Worktrees,
        "remove merged delete prune",
    ),
    spec(
        "recently-removed",
        "Recently removed…",
        Group::Worktrees,
        "restore deleted worktree snapshot undo",
    ),
    spec(
        "close-project",
        "Close project",
        Group::Worktrees,
        "archive end shells agents sidebar remove hide forget",
    ),
    spec(
        "set-up-git",
        "Set up git in this folder",
        Group::Worktrees,
        "init repository folder project",
    ),
    spec(
        "rename-project",
        "Rename project",
        Group::Worktrees,
        "title name label display sidebar custom",
    ),
    toggle(
        "mute-project",
        "Mute notifications",
        "Unmute notifications",
        Group::Worktrees,
        "project banners sounds alerts silence quiet",
    ),
    toggle(
        "toggle-changes",
        "Show changes",
        "Hide changes",
        Group::View,
        "diff review files",
    ),
    toggle(
        "toggle-sidebar",
        "Hide sidebar",
        "Show sidebar",
        Group::View,
        "projects sessions list panel collapse expand space wider",
    ),
    toggle(
        "maximise-changes",
        "Maximise changes",
        "Put changes beside the tabs",
        Group::View,
        "diff review full",
    ),
    spec(
        "show-processes",
        "Show processes",
        Group::App,
        "memory cpu resources jobs stop",
    ),
    spec(
        "open-port",
        "Open port…",
        Group::App,
        "localhost server browser url web copy",
    ),
    spec(
        "stop-process",
        "Stop process…",
        Group::App,
        "kill job command runaway memory cpu end",
    ),
    spec(
        "select-theme",
        "Select theme…",
        Group::View,
        "colour color scheme appearance dark light preview try",
    ),
    spec(
        "next-theme",
        "Next theme",
        Group::View,
        "colour color scheme appearance cycle",
    ),
    spec(
        "previous-theme",
        "Previous theme",
        Group::View,
        "colour color scheme appearance cycle",
    ),
    toggle(
        "toggle-focus",
        "Focus on this project",
        "Show all projects",
        Group::View,
        "sidebar filter",
    ),
    spec(
        "switch-project",
        "Switch project…",
        Group::Windows,
        "project jump go back resume recent session tmux",
    ),
    spec(
        "move-project-up",
        "Move project up",
        Group::Windows,
        "sidebar reorder order sort",
    ),
    spec(
        "move-project-down",
        "Move project down",
        Group::Windows,
        "sidebar reorder order sort",
    ),
    spec(
        "last-project",
        "Last project",
        Group::Windows,
        "project previous recent toggle back",
    ),
    spec(
        "switch-profile",
        "Switch profile…",
        Group::App,
        "account work personal accounts",
    ),
    spec(
        "last-profile",
        "Last profile",
        Group::App,
        "account previous recent toggle back",
    ),
    spec(
        "show-usage",
        "Show usage",
        Group::App,
        "limit plan weekly quota tokens cost price spent statistics dashboard",
    ),
    spec(
        "show-diagnostics",
        "Open Diagnostics",
        Group::App,
        "doctor health check troubleshoot",
    ),
    spec(
        "copy-support-info",
        "Copy support info",
        Group::App,
        "bug report issue doctor diagnostics version debug help",
    ),
    spec(
        "reveal-logs",
        "Reveal logs",
        Group::App,
        "rampantd daemon log folder finder file manager debug bug report",
    ),
    spec(
        "open-daemon-log",
        "Open daemon log",
        Group::App,
        "rampantd log console debug bug report",
    ),
    spec(
        "reveal-data-folder",
        "Reveal data folder",
        Group::App,
        "rampant state database directory finder file manager",
    ),
    spec(
        "reveal-crash-reports",
        "Reveal crash reports",
        Group::App,
        "panic crashes logs folder finder file manager bug report",
    ),
    spec(
        "show-settings",
        "Settings…",
        Group::App,
        "preferences options config sound font text size terminal default mode status bar items",
    ),
    spec(
        "add-project-root",
        "Add project root…",
        Group::App,
        "projects folder scan repositories code directory list",
    ),
    spec(
        "add-server",
        "Add server…",
        Group::App,
        "ssh remote server host connect install linux",
    ),
    spec(
        "open-config",
        "Open config file",
        Group::App,
        "settings keys keybindings rebind yaml preferences",
    ),
    spec(
        "check-for-updates",
        "Check for updates",
        Group::App,
        "update upgrade release version new install",
    ),
    spec(
        "whats-new",
        "What's new",
        Group::App,
        "release notes changelog changes version update",
    ),
    spec(
        "show-keys",
        "Show keys",
        Group::App,
        "shortcuts keybindings help cheatsheet card",
    ),
    spec(
        "find",
        "Find in chat or terminal",
        Group::View,
        "search text scrollback transcript",
    ),
    spec("find-next", "Find next", Group::View, "search match result"),
    spec(
        "find-prev",
        "Find previous",
        Group::View,
        "search match result",
    ),
    spec(
        "terminal-select-all",
        "Select all in terminal",
        Group::View,
        "scrollback text copy everything",
    ),
    spec(
        "terminal-clear",
        "Clear terminal",
        Group::View,
        "scrollback history erase reset screen cls",
    ),
    spec(
        "terminal-add-to-chat",
        "Add terminal selection to chat",
        Group::View,
        "send output text agent draft attach context",
    ),
    spec(
        "text-larger",
        "Larger text",
        Group::View,
        "font size zoom bigger increase",
    ),
    spec(
        "text-smaller",
        "Smaller text",
        Group::View,
        "font size zoom decrease",
    ),
    spec(
        "text-reset",
        "Reset text size",
        Group::View,
        "font size zoom default",
    ),
];

/// The menu bar's menus, in Apple's order, with the commands each lists
/// by title and config name: the desktop app's `MENUS` without the items
/// that are the system's (Hide, Cut, Minimize and the like). The TUI has
/// no menu bar, so the palette lists its commands by menu too.
pub const MENUS: &[(&str, &[(&str, &str)])] = &[
    (
        "Rampant",
        &[
            ("Check for Updates…", "check-for-updates"),
            ("What's New", "whats-new"),
            ("Settings…", "show-settings"),
            ("Open Config File", "open-config"),
        ],
    ),
    (
        "File",
        &[
            ("New Agent Tab", "new-agent-tab"),
            ("New Shell Tab", "new-shell-tab"),
            ("New Agent In…", "new-agent-in"),
            ("New Shell In…", "new-shell-in"),
            ("New Worktree…", "new-worktree"),
            ("Open Branch or PR…", "open-branch"),
            ("Open Project…", "open-project"),
            ("Switch Project…", "switch-project"),
            ("Add Project Root…", "add-project-root"),
            ("Open File…", "open-file"),
            ("Search Files…", "search-files"),
            ("Open in Editor", "open-in-editor"),
            (REVEAL, "reveal-in-finder"),
            ("Close Pane", "close-pane"),
            ("Close Tab", "close-tab"),
            ("Close Project", "close-project"),
        ],
    ),
    (
        "Edit",
        &[
            ("Find…", "find"),
            ("Find Next", "find-next"),
            ("Find Previous", "find-prev"),
        ],
    ),
    (
        "View",
        &[
            ("Toggle Sidebar", "toggle-sidebar"),
            ("Toggle Changes", "toggle-changes"),
            ("Maximize Changes", "maximise-changes"),
            ("Toggle Local Page", "toggle-browser"),
            ("Maximize Local Page", "maximise-browser"),
            ("Zoom Pane", "toggle-zoom"),
            ("Command Palette…", "command-palette"),
            ("History", "show-history"),
            ("Usage", "show-usage"),
            ("Search Past Sessions…", "search"),
            ("Make Text Bigger", "text-larger"),
            ("Make Text Smaller", "text-smaller"),
            ("Actual Size", "text-reset"),
        ],
    ),
    (
        "Session",
        &[
            ("Rename…", "rename-session"),
            ("Copy Session Link", "copy-session-link"),
            ("Mark as Read or Unread", "toggle-read"),
            ("Snooze…", "snooze-session"),
            ("Wake", "wake-session"),
            ("Archive", "archive-session"),
            ("Restore Archived…", "restore-session"),
            ("Stop Turn", "stop-turn"),
            ("Stop Agent", "stop-agent"),
            ("Fork", "fork-session"),
            ("Rewind…", "edit-last-prompt"),
            ("Edit Queued Prompt", "edit-queued-prompt"),
            ("Hand Over…", "hand-over"),
            ("Move to Worktree…", "move-to-worktree"),
            ("Choose Model…", "choose-model"),
            ("Choose Mode…", "choose-mode"),
            ("Choose Reasoning Effort…", "choose-effort"),
            ("Attach Files…", "attach-files"),
            ("Next Agent Needing You", "next-attention"),
        ],
    ),
    (
        "Window",
        &[
            ("Show Next Tab", "next-tab"),
            ("Show Previous Tab", "prev-tab"),
            ("Choose Tab…", "choose-window"),
            ("Rename Tab…", "rename-tab"),
        ],
    ),
    (
        "Help",
        &[
            ("Keyboard Shortcuts", "show-keys"),
            ("Diagnostics", "show-diagnostics"),
            ("Copy Support Info", "copy-support-info"),
            ("Reveal Logs", "reveal-logs"),
            ("Open Daemon Log", "open-daemon-log"),
            ("Reveal Crash Reports", "reveal-crash-reports"),
            ("Reveal Data Folder", "reveal-data-folder"),
        ],
    ),
];
