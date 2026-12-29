//! The window's commands: what a prefix key or a direct shortcut runs,
//! and the names the config file gives them.

use rampant_protocol::layout::{Axis, Direction};

/// A window command: what a prefix key or a direct shortcut asks for.
/// What it acts on is resolved when it runs: the selected worktree, its
/// active tab and that tab's selected pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// A new shell tab in this worktree.
    NewShellTab,
    /// A new shell tab in a worktree picked from a list.
    NewShellIn,
    /// Resume a project or start its first agent tab.
    OpenProject,
    /// A new agent tab in this worktree.
    NewAgentTab,
    /// A new agent tab in a worktree picked from a list.
    NewAgentIn,
    /// A new shell, or agent, beside the selected pane: right of it or
    /// below it.
    Split {
        agent: bool,
        axis: Axis,
    },
    /// The next or previous tab, wrapping.
    StepTab {
        forward: bool,
    },
    /// The tab with this number, from 1, if there is one.
    Tab(u8),
    /// The tab selected before this one.
    LastTab,
    /// Picks a tab or a worktree from every worktree's.
    ChooseWindow,
    RenameTab,
    CloseTab,
    /// Closes the selected pane, an agent's or a terminal's.
    ClosePane,
    /// Closes the selected pane if it shows a terminal.
    CloseTerminal,
    /// The next or previous sidebar line, as a click on it.
    StepLine {
        forward: bool,
    },
    /// The sidebar line with this number, from 1, as a click on it, if
    /// there is one.
    Line(u8),
    /// The pane next to the selected one that way; it doesn't wrap.
    Focus(Direction),
    /// Retrace visits to chats and terminals in this profile.
    Navigate {
        forward: bool,
    },
    /// The next or previous pane, wrapping.
    Cycle {
        forward: bool,
    },
    ToggleZoom,
    /// Swaps the selected pane's place with the next or previous pane's,
    /// wrapping; the selection goes with it.
    SwapCycle {
        forward: bool,
    },
    /// Swaps the selected pane's place with that of the pane next to it
    /// that way; the selection goes with it.
    Swap(Direction),
    /// Moves every pane of the tab one place on in cycle order.
    RotatePanes,
    /// Rearranges the tab's panes as the next preset layout, wrapping.
    NextLayout,
    /// Moves the nearest divider of that direction's axis that way.
    Resize(Direction),
    /// Shows the worktree's popup shell, or hides it.
    TogglePopup,
    /// Sends a literal ⌃F where the prefix was armed.
    SendPrefix,
    /// The next agent that needs the user, wrapping within the active profile.
    NextAttention,
    /// Searches every harness's past sessions, to continue one.
    Search,
    /// Picks a file of the selected worktree by name, to view it.
    OpenFile,
    /// Searches the text of the selected worktree's files.
    SearchFiles,
    /// Opens the selected worktree in the user's editor.
    OpenInEditor,
    /// Asks to remove the selected worktree, as its menu's "Remove
    /// worktree…" does.
    RemoveWorktree,
    /// Opens the sheet that cleans up every project's worktrees.
    CleanUpWorktrees,
    /// Sets git up in the selected folder project's folder, as its menu's
    /// "Set up git…" does.
    SetUpGit,
    /// Rebases the selected worktree's branch onto its base, as `rampant
    /// worktree rebase` does.
    RebaseWorktree,
    /// Merges the selected worktree's branch into its base, as `rampant
    /// worktree merge --rebase` does, then offers to remove the worktree.
    MergeWorktree,
    /// Fetches the remote branch the project's main checkout tracks and
    /// moves the checkout forward to it.
    UpdateMain,
    /// Asks to merge the selected worktree into its base and then remove
    /// it, in the remove sheet.
    MergeAndRemoveWorktree,
    /// Copies the selected worktree's branch name.
    CopyBranchName,
    /// Edits the shown session's name in its pane's header, as its menu's
    /// "Rename" does.
    RenameSession,
    /// Copies the shown session's link, `rampant://session/<id>`, as its menu's
    /// "Copy session link" does.
    CopySessionLink,
    /// Edits the active project's display name in the sidebar, as its
    /// menu's "Rename" does.
    RenameProject,
    /// Opens a chat asking an agent to set up the active project's
    /// worktrees, as its menu does.
    SetUpWorktrees,
    /// Mutes the active project's banners and sounds, or unmutes them, as
    /// its menu does.
    MuteProject,
    /// Copies what rampantd knows of the shown session for a bug report, as
    /// its menu's "Copy debug info" does.
    CopyDebugInfo,
    /// Copies the last shell command the agent wrote in a reply.
    CopyLastCommand,
    /// Scrolls the chat to the next or previous prompt.
    StepMessage {
        forward: bool,
    },
    /// Shows the side chat whose pane was closed last again, beside its
    /// parent, one of the selected agent's first.
    ReopenSideChat,
    /// Lists only the current project in the sidebar, or every project
    /// again.
    ToggleFocus,
    /// Shows the changes panel beside the tabs, or hides it.
    ToggleChanges,
    /// Hides the sidebar, giving its width to the main area, or shows it.
    ToggleSidebar,
    /// Opens the Processes popover for every worktree, or closes it.
    ShowProcesses,
    /// Lists the ports Rampant's processes listen on, to open or copy one.
    OpenPort,
    /// Lists the jobs, runaways first, to stop one.
    StopProcess,
    /// Lists the built-in themes, showing each as it is highlighted, to
    /// keep one.
    SelectTheme,
    /// Shows the next or previous built-in theme in the picker's order,
    /// wrapping, and keeps it once the steps pause.
    StepTheme {
        forward: bool,
    },
    /// Shows the changes panel over the tabs, or back beside them.
    MaximiseChanges,
    /// Asks for the name of a project's new worktree.
    NewWorktree,
    /// The picker of a project's branches and pull requests.
    OpenBranch,
    /// Opens the config file in the user's editor.
    OpenConfig,
    /// Looks for a newer release, or shows the one found.
    CheckForUpdates,
    /// Shows the notes of the releases this build brought.
    WhatsNew,
    /// Shows the settings page in the main area.
    ShowSettings,
    /// Checks the local installation and daemon.
    ShowDiagnostics,
    /// Shows what used up the plans, by project, model and chat.
    ShowUsage,
    /// Shows the daemon log in the file manager.
    RevealLogs,
    /// Opens the daemon log in the system's app for it.
    OpenDaemonLog,
    /// Shows the channel's data folder in the file manager.
    RevealDataFolder,
    /// Shows the channel's crash reports in the file manager.
    RevealCrashReports,
    /// Copies the version, channel, OS and diagnostics report.
    CopySupportInfo,
    /// Opens the settings' project roots with a folder to add asked for.
    AddProjectRoot,
    /// Opens Settings → Servers with the Add server dialog open.
    AddServer,
    /// Lists every command with its keys, to run one.
    CommandPalette,
    /// Opens the profile switcher.
    SwitchProfile,
    /// Returns to the previous profile without opening the switcher.
    LastProfile,
    /// Picks a project to go back to where the user was in it.
    SwitchProject,
    /// Goes back to the project visited before this one.
    LastProject,
    /// Moves the current project a place up the sidebar, or down.
    StepProject {
        down: bool,
    },
    /// Opens the find bar of the focused chat or terminal, or selects its
    /// query.
    Find,
    /// The next match of the focused pane's find: down a chat, to the
    /// older match in a terminal.
    FindNext,
    /// The previous match of the focused pane's find.
    FindPrev,
    /// Selects the focused terminal's scrollback and screen.
    TerminalSelectAll,
    /// Drops the focused terminal's scrollback and the rows above its
    /// cursor.
    TerminalClear,
    /// Adds the text selected in the terminal on screen to the draft of
    /// the chat beside it.
    TerminalAddToChat,
    /// A step up in the text size.
    TextLarger,
    /// A step down in the text size.
    TextSmaller,
    /// The text size back to the default.
    TextReset,
    /// Opens the list of every key, without the prefix.
    ShowKeys,
    /// Archives the sessions chosen in the sidebar, else the shown one, as
    /// their menu's "Archive" does.
    ArchiveSession,
    /// Lists the archived sessions to restore one, as the sidebar's
    /// "Archived" does.
    RestoreSession,
    /// Opens the menu of the sessions chosen in the sidebar, else of the
    /// shown one, with its snoozes, as its line's "Snooze" does.
    SnoozeSession,
    /// Wakes the shown session from its snooze.
    WakeSession,
    /// Marks the shown session's finished turn read, or unread again; with
    /// several chosen in the sidebar, those unread read.
    ToggleRead,
    /// Stops the shown session's idle agent process, as its menu's "Stop
    /// the agent's process" does.
    StopAgent,
    /// Stops the shown session's running turn, as the composer's Stop does.
    StopTurn,
    /// Allows the request the agent in view waits on, once, as its card's
    /// Allow does.
    ApproveRequest,
    /// Denies it, as its card's Deny does.
    DenyRequest,
    /// Forks the shown session from its latest reply, as that reply's
    /// "Fork from here" does.
    ForkSession,
    /// Opens Rewind at the current position, as Esc Esc does.
    EditLastPrompt,
    /// Opens the latest queued prompt in the composer.
    EditQueuedPrompt,
    /// Lists the harnesses to hand the shown session over to, as its
    /// header's harness does.
    HandOver,
    /// Asks which worktree the shown session moves to, or calls off its
    /// move while that waits for its turn to end.
    MoveToWorktree,
    /// Opens the shown session's model menu in its composer.
    ChooseModel,
    /// Opens the shown session's mode menu in its composer.
    ChooseMode,
    /// Opens the menu of agents a session that hasn't started can run.
    ChooseAgent,
    /// Opens the shown session's reasoning effort menu in its composer.
    ChooseEffort,
    /// Gives the shown session's composer focus.
    FocusComposer,
    /// Picks files in the system's dialog for the shown session's
    /// composer, as its paperclip does.
    AttachFiles,
    /// Shows History, as the sidebar's "History" does.
    ShowHistory,
    /// Reveals the selected worktree in the file manager.
    RevealInFileManager,
    /// Lists the selected project's removed worktrees, as its menu's
    /// "Recently removed…" does.
    RecentlyRemoved,
    /// Archives and closes what the selected project has live, as its
    /// menu's "Close project" does.
    CloseProject,
    /// Freezes the local page shown beside the chat to mark an area of
    /// it, as its toolbar's Annotate does.
    AnnotatePage,
    /// Opens the notes kept on the local page beside the chat and gives
    /// the keyboard to the first.
    ToggleBrowserNotes,
    /// Opens or hides the local page beside the selected chat, as the
    /// globe in its header does.
    ToggleBrowser,
    /// Shows the local page over the tabs, or back beside its chat.
    MaximiseBrowser,
    /// Signs the project's local pages out: deletes their cookies and site
    /// data.
    ClearBrowserData,
    /// Shows or hides the selected worktree's device, starting one that is
    /// off. Hiding it leaves it running.
    ToggleDevice,
    /// Shuts the selected worktree's device down.
    CloseDevice,
    /// Looks back through what happened on the device beside the chat, or
    /// goes back to what it shows now.
    LookBackDevice,
    /// Points at something on the device beside the chat to get the code
    /// that made it, or goes back to using the device.
    InspectDevice,
    /// Lists the kinds of devices to open one.
    ChooseDevice,
    /// Runs a configured popup: the call `n` of the keymap.
    Popup(u16),
    Script(usize),
}

impl Cmd {
    /// Whether it is pressed again and again in a row, as resizing is, so
    /// a sequence's first key leading only to such commands stays on. Each
    /// keeps the selected pane selected, so the next key acts on it too.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Cmd::Resize(_) | Cmd::Swap(_) | Cmd::SwapCycle { .. } | Cmd::StepProject { .. }
        )
    }

    /// The command a config file names, if it is one.
    pub fn from_name(name: &str) -> Option<Cmd> {
        use Cmd::*;
        use Direction::*;
        let number = |prefix: &str| {
            name.strip_prefix(prefix)
                .and_then(|n| n.parse::<u8>().ok())
                .filter(|n| (1..=9).contains(n))
        };
        if let Some(n) = number("tab-") {
            return Some(Tab(n));
        }
        if let Some(n) = number("line-") {
            return Some(Line(n));
        }
        let split = |agent, axis| Split { agent, axis };
        Some(match name {
            "new-shell-tab" => NewShellTab,
            "new-shell-in" => NewShellIn,
            "open-project" => OpenProject,
            "new-agent-tab" => NewAgentTab,
            "new-agent-in" => NewAgentIn,
            "split-right" => split(false, Axis::LeftRight),
            "split-down" => split(false, Axis::TopBottom),
            "split-agent-right" => split(true, Axis::LeftRight),
            "split-agent-down" => split(true, Axis::TopBottom),
            "next-tab" => StepTab { forward: true },
            "prev-tab" => StepTab { forward: false },
            "last-tab" => LastTab,
            "choose-window" => ChooseWindow,
            "rename-tab" => RenameTab,
            "close-tab" => CloseTab,
            "close-pane" => ClosePane,
            "close-terminal" => CloseTerminal,
            "next-line" => StepLine { forward: true },
            "prev-line" => StepLine { forward: false },
            "focus-left" => Focus(Left),
            "focus-down" => Focus(Down),
            "focus-up" => Focus(Up),
            "focus-right" => Focus(Right),
            "navigate-back" => Navigate { forward: false },
            "navigate-forward" => Navigate { forward: true },
            "next-pane" => Cycle { forward: true },
            "prev-pane" => Cycle { forward: false },
            "toggle-zoom" => ToggleZoom,
            "swap-prev" => SwapCycle { forward: false },
            "swap-next" => SwapCycle { forward: true },
            "swap-left" => Swap(Left),
            "swap-down" => Swap(Down),
            "swap-up" => Swap(Up),
            "swap-right" => Swap(Right),
            "rotate-panes" => RotatePanes,
            "next-layout" => NextLayout,
            "resize-left" => Resize(Left),
            "resize-down" => Resize(Down),
            "resize-up" => Resize(Up),
            "resize-right" => Resize(Right),
            "toggle-popup" => TogglePopup,
            "send-prefix" => SendPrefix,
            "next-attention" => NextAttention,
            "search" => Search,
            "open-file" => OpenFile,
            "search-files" => SearchFiles,
            "open-in-editor" => OpenInEditor,
            "remove-worktree" => RemoveWorktree,
            "clean-up-worktrees" => CleanUpWorktrees,
            "set-up-git" => SetUpGit,
            "rebase-worktree" => RebaseWorktree,
            "merge-worktree" => MergeWorktree,
            "update-main" => UpdateMain,
            "merge-and-remove-worktree" => MergeAndRemoveWorktree,
            "copy-branch-name" => CopyBranchName,
            "rename-session" => RenameSession,
            "copy-session-link" => CopySessionLink,
            "rename-project" => RenameProject,
            "set-up-worktrees" => SetUpWorktrees,
            "mute-project" => MuteProject,
            "copy-debug-info" => CopyDebugInfo,
            "copy-last-command" => CopyLastCommand,
            "previous-message" => StepMessage { forward: false },
            "next-message" => StepMessage { forward: true },
            "reopen-side-chat" => ReopenSideChat,
            "toggle-focus" => ToggleFocus,
            "toggle-changes" => ToggleChanges,
            "toggle-sidebar" => ToggleSidebar,
            "show-processes" => ShowProcesses,
            "open-port" => OpenPort,
            "stop-process" => StopProcess,
            "select-theme" => SelectTheme,
            "next-theme" => StepTheme { forward: true },
            "previous-theme" => StepTheme { forward: false },
            "maximise-changes" => MaximiseChanges,
            "new-worktree" => NewWorktree,
            "open-branch" => OpenBranch,
            "open-config" => OpenConfig,
            "check-for-updates" => CheckForUpdates,
            "whats-new" => WhatsNew,
            "show-settings" => ShowSettings,
            "show-diagnostics" => ShowDiagnostics,
            "show-usage" => ShowUsage,
            "reveal-logs" => RevealLogs,
            "open-daemon-log" => OpenDaemonLog,
            "reveal-data-folder" => RevealDataFolder,
            "reveal-crash-reports" => RevealCrashReports,
            "copy-support-info" => CopySupportInfo,
            "add-project-root" => AddProjectRoot,
            "add-server" => AddServer,
            "command-palette" => CommandPalette,
            "switch-profile" => SwitchProfile,
            "last-profile" => LastProfile,
            "switch-project" => SwitchProject,
            "last-project" => LastProject,
            "move-project-up" => StepProject { down: false },
            "move-project-down" => StepProject { down: true },
            "find" => Find,
            "find-next" => FindNext,
            "find-prev" => FindPrev,
            "terminal-select-all" => TerminalSelectAll,
            "terminal-clear" => TerminalClear,
            "terminal-add-to-chat" => TerminalAddToChat,
            "text-larger" => TextLarger,
            "text-smaller" => TextSmaller,
            "text-reset" => TextReset,
            "show-keys" => ShowKeys,
            "archive-session" => ArchiveSession,
            "restore-session" => RestoreSession,
            "snooze-session" => SnoozeSession,
            "wake-session" => WakeSession,
            "toggle-read" => ToggleRead,
            "stop-agent" => StopAgent,
            "stop-turn" => StopTurn,
            "approve-request" => ApproveRequest,
            "deny-request" => DenyRequest,
            "fork-session" => ForkSession,
            "edit-last-prompt" => EditLastPrompt,
            "edit-queued-prompt" => EditQueuedPrompt,
            "hand-over" => HandOver,
            "move-to-worktree" => MoveToWorktree,
            "choose-model" => ChooseModel,
            "choose-mode" => ChooseMode,
            "choose-agent" => ChooseAgent,
            "choose-effort" => ChooseEffort,
            "focus-composer" => FocusComposer,
            "attach-files" => AttachFiles,
            "show-history" => ShowHistory,
            "reveal-in-finder" => RevealInFileManager,
            "recently-removed" => RecentlyRemoved,
            "close-project" => CloseProject,
            "annotate-page" => AnnotatePage,
            "toggle-browser-notes" => ToggleBrowserNotes,
            "toggle-browser" => ToggleBrowser,
            "toggle-device" => ToggleDevice,
            "close-device" => CloseDevice,
            "look-back-device" => LookBackDevice,
            "inspect-device" => InspectDevice,
            "choose-device" => ChooseDevice,
            "maximise-browser" => MaximiseBrowser,
            "clear-browser-data" => ClearBrowserData,
            _ => return None,
        })
    }
}
