# Rampant TUI parity checklist and build plan

Written 2026-12-29 against `main` at 69a977da. This is the inventory of what the GPUI app
(`crates/rampant-app` + `rampant-ui`, `rampant-editor`, `rampant-markup-view`,
`rampant-terminal-view`) lets a user see or do. Use it to build `crates/rampant-tui` (ratatui +
crossterm) feature by feature, and to decide when the GUI can be deleted.

Paths are relative to `crates/rampant-app/src/` unless they name another crate.
**T** = `rampant_protocol::Topic` subscribed, **A** = `Action` variants sent, **F** = `FetchReq`
variants, **G** = `GitAct` (inside `Action::Git`), **S→** = `ServerMsg` pushes handled,
**C→** = other `ClientMsg`s sent.
"Logic" lists what must be ported or extracted: ✅ = already in a GPUI-free crate, 🟡 = GPUI-free
but still inside `rampant-app` (move it), 🔴 = tangled with GPUI (split the logic from the view).
Difficulty: **S** ≲ 500 TUI lines, **M** ≲ 2k, **L** > 2k or needs new infrastructure.

## Parity status (P6, 2026-12-30)

Every row of §1–16 now has a **P6** column: ✅ done in the TUI, 🟡 done in part (what's
missing follows), ❌ a gap, ➖ dropped by a decision (§20). (The Logic column's
✅/🟡/🔴 keep their meaning from the legend below.)

| ✅ done | 🟡 partial | ❌ gap | ➖ dropped | total |
|---|---|---|---|---|
| 101 | 34 | 0 | 6 | 141 |

The parity gate isn't met: 34 rows still miss something. Most 🟡 rows miss a detail, not the
feature. Gaps, most important first:

1. **Terminal pane input** (#84–87): no mouse (reporting, wheel, click selection), no
   link/path opening or hints, no bell/finished-command marks on sidebar lines
   (`rampant_view::shell::marks` is unused), no terminal-add-to-chat.
2. **Servers' leftovers (P4b's gaps)**: server images have no inline previews (#129).
3. **Subagents** (#47, L): no agents dock, subagent pane, step tape or StopTask.
4. **Answers that don't survive** (#79, #80, #9): the composer doesn't answer or deny an open
   request with its text as the GUI's follow-up does; dock answers, review comments and the
   launch sheet's text are lost on switching chats or restarting; a chat's reading position
   is lost on switching (#58, the view is rebuilt).
5. **Changes panel** (#91, #93, #95, #97): another worktree's arrival; comments to a new
   chat and their tray; rendered Markdown in file mode; the note of how far the local branch
   moved since departure.
6. **Command popups and scripts** (#89): configured popups and personal scripts listed in the
   palette don't run (RunPopup, RunScript, PopupOutput).
7. **Recovery** (#78): a recreated checkout's queued prompts aren't offered to send now
   (`SendQueuedNow`).
8. **Rewind undo on the notice** (#46): undoing a rewind is a toast and `u`, not a button on
   the Rewound notice.
9. **Chat extras** (#50, #52, #49, #51, #53, #45, #56): heartbeats, MCP controls, goal
    set/clear, watch pause/resume/stop, status-item cards, opening tool images, linked file
    citations and commit hashes.
10. **Sidebar details** (#25, #26, #28, #29, #32, #34): assigning a place's profile, linking
    a GitHub item's worktree to it, the empty worktree card's commit log, the popup-shell
    chip and new-tab menu, the pane header's subagent and setup lines, input typed before a
    chat exists.
11. **Pickers and palette** (#104, #113): watches, ports and jobs as palette entries; servers'
    rows in History and resuming a session whose directory is gone in another one.
12. **Small** (#11, #43, #68, #69, #73, #133, #140): reopening a loose view, numbered pager
    lines, speed/default mode/context ring, deleting side chats, a first-run screen, device
    wait reasons, the limit sentence above the composer.

`commands.rs`' test `only_the_known_gaps_are_not_in_the_tui` runs every command the keymap
names and pins the one that still says "not in the TUI yet" (terminal-add-to-chat).

### GUI behaviour tests (§18), suite by suite

- **Kept by the shared crates.** Logic that moved to `rampant-view`, `rampant-client`,
  `rampant-remote`, `rampant-keymap`, `rampant-text`, `rampant-markup` and
  `rampant-terminal-model` keeps its tests there: the chat model, draft and prompt machines,
  completion, mentions, recall, the focus model, folds, traversal, close plans, snooze times,
  chosen ranges, visits, layout ops, review/comments/tree, marks, rebase, the remote server
  and transfer machines. P6 copied the ones the app still held: the usage figures (11), plan
  meters and connection reading (9), settings rows (2) and a kept review draft (1).
- **Ported to the TUI in P6.** From `chosen_tests`, `archive_row_tests`, `shell/keys.rs`,
  `navigation`, `approval_keys`, `stopping`, `queued_edit`, `shell/side_chat.rs`, `cleanup.rs`,
  `shell/last_command_tests`, `updates/tests.rs`: chosen sessions archived with one undo, a
  refused archive, hiding the sidebar dropping the chosen rows, next-attention and profiles
  with nothing to do, back/forward, stacked approvals answered one at a time, a replaced
  request not answered, Esc stopping a prompt before its turn, editing a queued prompt when
  there is none, reopening a side chat, the clean-up sheet's ticks, checks and removals, copy
  last command, Later on an update; a `navigation` scenario.
- **Already covered by TUI tests** (by WP): connection, relaunch, peek, inbox, processes,
  archive and History, usage page, settings, themes, diagnostics, support, updates, status
  bar, notifications (local), remote servers, links, browser/device delegates, palette, keys,
  pickers, chat rows and dock flows, composer send/steer/queue/stash/recall/completion,
  terminal keyboard encoding/find/copy mode, changes rendering/comments/discard/timeline/find,
  launch, fork/hand over/move, rebase/merge/update/remove.
- **Still portable** (the TUI does it, nothing tests it): worktree setup progress buttons
  (`shell/setup.rs`), remove sheet process stop and failed hook (`remove_worktree.rs`), push,
  create branch, put back and commits by turn (`changes/tests/{acting,timeline}.rs`), reading
  position (`changes/tests/reading.rs`), rewind's files option, the branch picker, refused
  answers giving cards back (`approval`, `forms`, `workers`), chip picking and long pastes
  (`drafting`), `>` quote and `v` ranges, settings steps, update retry/supersede, find in
  History's preview.
- **Dropped with their features or the GUI harness**: pointer, hover, drag, pixel widths,
  opacity, IME, redraw counts (`dimmed_tests`, `covered_keys`, `stats_tip`, `heading_tag`,
  `worker_row` layout, `columns`, `clicking`, `tabs.rs` drag), the in-app browser and device
  panes (`shell/browser/*`, `browser_engine`, device `timeline`/`inspect`), `project_icon`
  images, `web_links_tests`, `rampant-ui` scheme registration, GPUI binding tests.
- **Gaps** follow the ❌/🟡 rows: `terminal_to_chat_tests`, pointer tests, `subagent_pane_tests`,
  `subagent_tests`, `on_send` and follow-up forms, `remote_files`, `server_files`,
  `commit_links`, `watches`, `goal`, `heartbeats`, `mcp`, `status_items`, `minimap` list,
  `file_links`, `viewer`, `unchanged`, `arrival`, `recipient`, rendered Markdown, `server`
  departure, `open_in`, `popup.rs` command popups, `sidebar/merge.rs`,
  `opening_tests`, `reopen_tests`, `kept/tests.rs`, `clock.rs`/`armed.rs`, palette dimming.

## 0. Facts that shape the port

- **Size.** `rampant-app` has 371k lines (≈3,000 `#[test]`/`#[gpui::test]`), plus ui 16.7k,
  terminal-view 11.5k, markup-view 4.3k, editor 3.5k. Of the app, **~40.6k lines in 88 files
  already have no GPUI import** (list in §17). They are the first things to move.
- **Protocol coverage.** The app sends every `Action` but `AddHeartbeat`, `AddWatch`,
  `RemoveMergedWorktree`, `CreateShell`, `SetApprovals` (those are for the CLI/agents), and uses
  every `FetchReq` but `Heartbeats`, `StartModels`, `ProjectFolders`. Parity therefore means
  “the TUI sends ~110 actions and ~57 fetches”. All seven topics are subscribed:
  `Index`, `Live`, `Timeline`, `Workspace`, `Jobs`, `StatusBar`, `Devices`.
- **Client-only messages the TUI must send too:** `ClientMsg::Focused` (refresh PRs etc. on
  focus — send on terminal focus-in, `CSI ?1004h`), `Showing` (**rampantd won't remove on merge
  a worktree the UI shows** — correctness, not cosmetics), `StatusFocus` (status items that ask
  where the user is), `WatchJobs` (2 s sampling while a hover card / Processes shows),
  `LoadOlder` (timeline paging), `ShutdownForUpgrade` (daemon upgrade), `BrowserReply`.
- **Server pushes the UI must handle:** `Snapshot/Delta/PageAdded/Reset` (via
  `rampant_client::store`), `FetchResult`, `Ack`, `MergeWaiting`, `AttentionRaised/Cleared`,
  `TerminalNotice` (OSC 9/777 from shells), `WorktreeRemoved`, `DaemonReady`, `Refused`,
  `OpenBrowser`, `BrowserCall`, `BrowserCallEnded`.
- **UI lock / one UI per channel.** rampantd admits one `ClientKind::App`
  (`rampant-daemon/src/publish/mod.rs` `ui_lock`); idle shutdown and demo channels key off it.
  The TUI connects as `ClientKind::App` (decided: no handshake change).
- **Workspace `ui_state` blob keys** the GUI writes (TUI must read-modify-write and preserve
  unknown keys, so the GUI and TUI can alternate during the port): `focus` (sidebar folds/order),
  `opened_files`, `visits`, `devices`, `changes` (diff prefs), `browser_appearance`; `display`
  blob: `text_size_offset` and sizes. Files outside rampantd: `afterimage`, `last_place`,
  `window_state`, `kept` (unsent text), `transfer-origins.json`, `hosts` registry.
- **Channel from bundle.** `rampant-core/src/channel.rs` reads the channel from the `.app`'s
  `Info.plist`; `rampant/src/launch_agent.rs`, `rampant-update/src/install/macos.rs` and
  `install.sh` assume `Rampant.app`. Packaging changes in phase 3 touch these.
- **Keymap is ready.** `rampant-keymap` (`Cmd` has ~130 commands, `Keymap::step` for the ⌃F
  prefix, `card.rs` for the key card) is GPUI-free; the TUI feeds it `Pressed`. The menu bar
  (`menu_bar.rs` `MENUS`) is a table of these command names — it becomes palette categories.

## 1. Connection, lifecycle and window chrome

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 1 | Connect & sync | App connects to the channel's rampantd, subscribes topics, survives restarts/desyncs, refreshes on focus | `sync/hub.rs`, `sync/state.rs`, `sync/mod.rs`, `hosts.rs` (ClientMsg plumbing) | T all; C→ Hello, Subscribe, Unsubscribe, LoadOlder, Fetch, Act, Focused, Showing, StatusFocus, WatchJobs | ✅ `rampant_client` (`Client`, `store`, `client::sync::{state,leases,stages}`); 🔴 `SyncHub` glue in `sync/hub.rs` | M — event loop thread → channel → ratatui redraw; focus-in from `CSI ?1004h` | ✅ |
| 2 | Single instance & handoff | Second `rampant open`/launch shows the running UI or hands it links | `instance.rs`, `open_links.rs`, `main.rs` | — | ✅ `rampant_core::app_instance` | S — a running TUI accepts `Open(links)` over the instance socket; a second TUI prints "already open in <tty>" and exits (or forwards links) | ✅ |
| 3 | Connecting / launch screen | Dimmed afterimage of last run, logo on long waits, "can't reach rampantd" page | `shell/launch.rs`, `shell/dimmed.rs`, `shell/launch_logo.rs`, `afterimage.rs` | T Index, Workspace | 🔴 | S — a "connecting…/starting rampantd…" line; afterimage not needed (TUI draws fast) | ✅ |
| 4 | Self-relaunch on version refusal | rampantd refuses an old app → app restarts itself from disk, keeping unsent text | `relaunch.rs`, `relaunch/`, `shell/relaunch.rs`, `kept.rs`, `kept/` | S→ Refused; C→ ShutdownForUpgrade | 🔴 controller; 🟡 kept file format | M — `exec()` the new binary in place, restore kept text; or ask rampantd to upgrade | ✅ |
| 5 | Banners | Connection lost, config-file problems (dismissable, reappear on new problems), crash reports since last seen | `shell/config_banner.rs`, `shell/crash_banner.rs`, `shell/launch.rs` | T Workspace (`AppConfig` problems) | 🔴 small | S — one-line banner rows over the main area | ✅ |
| 6 | Toasts with Undo | "Archived — Undo", "Rebased", "Removed — Restore", etc., auto-dismiss | `toast.rs`, `shell/toasts.rs` | A UndoArchive, UndoSnooze, RestoreWorktree, RestoreQueued, Git UndoRebase/UndoDiscard … | 🔴 | S — bottom-right overlay; Undo bound to a key (e.g. `u` while shown) | ✅ |
| 7 | Window/frame chrome | Title bar drag, traffic lights, Linux decorations, window bounds & display restore, Dock icon clicks | `titlebar.rs`, `app_window.rs`, `window_state.rs`, `macos.rs`, `linux.rs`, `launch_env.rs` | — | — | **Drop** (terminal owns the window). Set terminal title via OSC 2 | ➖ Decided: the terminal owns the window; terminal title (OSC 2) not set |
| 8 | Text size | ⌘= / ⌘- / ⌘0 | `text_size.rs` | A SetDisplayState | — | **Drop** (terminal font); keep the commands as no-ops or hide | ➖ terminal font; the commands say so |
| 9 | Kept unsent text | Composer drafts, answers, review comments survive an app restart | `kept.rs`, `chat/kept.rs`, `changes/kept.rs` | — | 🟡 data model | S | ✅ drafts live in rampantd; dock answers, review comments and the launch sheet's new-worktree fields are kept in `tui-unsaved.json` across switching and restarts |
| 10 | Back / Forward | Navigate across machines, profiles, worktrees | `shell/navigation.rs` (+ `navigation/tests.rs`) | A Layout SelectWorktree… | 🔴 | S | ✅ chats and terminals; not across machines or profiles |
| 11 | Reopen where you were | Next launch shows last machine and page | `last_place.rs`, `shell/reopening.rs` | — | 🟡 file | S | ✅ History, Settings, the usage page or a server's view opens again, and folded servers fold (`tui-place.json`); the page beside a chat is the system browser's |

## 2. Sidebar, projects and agents

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 12 | Focus sidebar | Card per worktree per project; a line per agent (status glyph, title, clock, limit, armed clock, diff stats) and per terminal tab; folded projects; snoozed section; sort | `sidebar/mod.rs`, `sidebar/lines.rs`, `sidebar/headings.rs`, `sidebar/clock.rs`, `sidebar/armed.rs`, `sidebar/limit.rs`, `sidebar/stats.rs`, `shell/sidebar_view.rs`, `status_fade.rs`, `shell/leaving.rs`, `shell/underway.rs`, `shell/read_along.rs` | T Index, Workspace, Jobs; A SetUiState (focus key) | 🟡 `sidebar/model.rs` (2.1k), `sidebar/focus.rs` (3.9k), `sidebar/folds.rs`, `sidebar/upstream.rs`; 🔴 lines/headings | L — `List` of styled lines; spinner as braille frames; fades dropped | ✅ |
| 13 | Workers under a lead | Compact worker rows under a lead agent, fold disclosure | `sidebar/workers.rs` | T Index | 🔴 | S | ✅ |
| 14 | Sidebar project list ops | Keep/move/unlist/remove projects, mute project, project icon & emoji | `shell/projects.rs`, `sidebar/project_icon.rs`, `sidebar/emoji.rs` | A KeepSidebarProjects, MoveSidebarProject, ListSidebarProject, RemoveSidebarProject, MuteProject, SetProjectIcon, MoveTab; F BrowseHistory | 🔴 | S/M — icons as emoji or first letter; image icons via `ratatui-image` optional | ✅ project menu Icon…: an emoji (searchable) heads the row, an image file is set but shows no picture in a terminal, or it goes back to the letter |
| 15 | Sidebar line/tab menus | Snooze (typed times `30m`, `thu 14`), wake, archive, restore archived (searchable), mark read/unread, rename, stop turn/agent, fork, open in editor/file manager, open in split, merge/remove, copy link/branch/debug info, dismiss runaway | `sidebar/menu.rs` (4.4k), `shell/context_menu.rs`, `shell/menu_commands.rs`, `shell/snooze_time.rs`, `sidebar/snooze_time.rs`, `sidebar/archived.rs`, `shell/session_commands.rs`, `actions/focus.rs` | A Snooze, Wake, UndoSnooze, Archive, UndoArchive, Restore, MarkSeen, MarkUnread, StopAgent, StopPrompt, ForkSession, DismissRunaway, SetGithubLevel, CloseProject, RemoveSidebarProject…; F WorktreeLog, WorktreeHistory, GitState, CleanupCandidates, InspectWorktree, BrowseHistory | 🟡 `actions/focus.rs`, `sidebar/snooze_time.rs`, `shell/menu_commands.rs`; 🔴 menus | M — popup menu widget (shared with palette); right-click → menu, or `m` on selected line | ✅ |
| 16 | Multi-select | ⇧/⌥-click ranges of session lines or branch rows, bulk archive/remove | `shell/chosen.rs` | as #15 | 🟡 `shell/chosen.rs` | S — `v` visual-select in sidebar | ✅ |
| 17 | Hover peek | Rest on an agent line → last prompt, last reply, what holds it up | `sidebar/peek.rs` | F Peek | 🔴 | M — no hover: show on selection after a dwell, or `K`; mouse-move events can still trigger | ✅ |
| 18 | PR badge card | PR checks (failing/running by name), review state, mergeability | `sidebar/pr_card.rs` | F Ci | 🔴 | S | ✅ from Index; no `Ci` fetch |
| 19 | Worktree hover card | Processes and their CPU/mem for a worktree | `sidebar/worktree_hover.rs`, `resources/view.rs` | T Jobs; C→ WatchJobs | 🟡 `resources/mod.rs` numbers (gpui `Global` only) | S | ✅ |
| 20 | Merge state on lines | Merge stage glyph, landed counts, merge card | `sidebar/merge.rs` | T Index (WorktreeMerge rows); S→ MergeWaiting | 🔴 | S | ✅ |
| 21 | Upstream behind count | Main checkout "↓3", click to update | `sidebar/upstream.rs`, `shell/update_main.rs` | G Update | 🟡 | S | ✅ |
| 22 | Attention traversal | ⌃F Space walks sessions needing the user | `sidebar/traversal.rs` | — | 🟡 | S | ✅ |
| 23 | Hide/show sidebar | Toggle sidebar, main area takes its width | `shell/sidebar_toggle.rs` | T Workspace | 🔴 | S | ✅ |
| 24 | Close project | Ask first if agents work/wait or shells run; archive agents, close tabs | `sidebar/close.rs`, `close_project.rs`, `shell/open_close.rs` | A CloseProject, CloseTerminal | 🟡 `sidebar/close.rs`, `shell/open_close.rs` | S | ✅ |
| 25 | Profiles | Profile button & switcher, switch/last profile, move project to profile, assign place | `switcher.rs`, `shell/profiles.rs` | A SetActiveProfile, MoveProjectProfile, AssignPlaceProfile, SetDisplayState | 🔴 | S/M | ✅ a place without a profile asks which, assigns it, and asks again for the tab (jumping to that profile if not the active one) |
| 26 | GitHub inbox | Popover of a project's new/other issues and PRs; open one as a worktree with an agent; marks seen | `shell/github.rs` | F GithubInbox, PromptHistory; A MarkGithubSeen, SetGithubLevel, CreateWorktree, Send, SetModel, SetEffort | 🔴 | M | ✅ the new worktree is linked to the issue or PR (a PR checks it out), and the action's harness, model, effort and send settings are used |
| 27 | Processes & runaways | Runaway chip on lines, ports badge, Processes popover (tree of worktree→owner→job), stop a job, outside processes | `resources/mod.rs`, `resources/view.rs`, `resources/view/tree.rs`, `shell/processes.rs` | T Jobs; C→ WatchJobs; A StopJob, DismissRunaway, StopProcesses | 🟡 numbers; 🔴 views | M | ✅ |
| 28 | Empty worktree card | Worktree without tabs: branch vs base, uncommitted, PR, commits only it has; past sessions to continue | `shell/worktree_log.rs`, `shell/projects.rs` | F WorktreeLog, BrowseHistory | 🔴 | S | ✅ verdict against the base and the commits only it has (`rampant_view::shell::worktree_log`) |

## 3. Workspace: tabs, panes, layout (Workspace topic)

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 29 | Tab strip | Selected worktree's tabs numbered 1–9, new-tab menu, popup-shell chip, rename, close, move | `tabs.rs`, `workspace.rs` | T Workspace; A Layout{Place, SelectTab, MoveTab, RenameTab, CloseTab, SelectWorktree, OpenAgent} | 🟡 `workspace.rs` (1.7k, the reading of Workspace + pending layout ops) | S — `Tabs` widget | ✅ `+` new tab menu, popup shell chip while one runs, click selects, middle click closes |
| 30 | Pane splits | Split tree, headers, dividers, zoom, swap, rotate, resize, next layout, focus by direction, ended-terminal "Enter to reopen" | `shell/split.rs` (2.7k), `side_line.rs`, `shell/keys.rs` | A Layout{SelectPane, SetRatio, SetZoom, SwapPanes, RotatePanes, NextLayout, ClosePane, Pane}, StartTerminal, ReopenTerminal | 🟡 `workspace.rs`; 🔴 split view | M — recursive `Layout` constraint split; drag dividers with mouse | ✅ keys only, no mouse drag |
| 31 | Changes split | Divider between main area and changes panel; maximise | `shell/changes_split.rs` | T Workspace, Index | 🔴 | S | ✅ beside the main area with a line, share moved by the resize keys and kept (`changes_panel_share`), maximise covers the tabs; keys move with focus-left/right (`changes/side.rs`) |
| 32 | Pane header | Agent status, model, worktree setup progress line, subagent counts, "Working" before Index catches up | `shell/split.rs`, `shell/setup.rs`, `shell/underway.rs`, `subagents/status.rs` | T Index, Live | 🟡 `subagents/status.rs` | S | ✅ header shows subagent counts (also from the sidebar before `Live`), the worktree setup line, and “working” from a prompt sent here before the Index catches up |
| 33 | Rename | Inline rename of tab/session/project | `shell/rename.rs` | A RenameSession, RenameProject, Layout RenameTab | 🔴 | S | ✅ |
| 34 | Opening placeholders | Chats/terminals asked for but not yet created take typed/pasted input in order | `shell/opening.rs`, `chat/new_chat.rs` | A NewSession, Send, Layout | 🔴 | M | ✅ keys and pastes typed before the asked tab shows go to it in order; Esc drops them, and a tab that isn't made says so |
| 35 | Archived transcript viewer | Link to an archived session shows its transcript read-only over the tabs | `shell/archive.rs` | T Timeline | 🔴 | S (reuses chat renderer) | ✅ |
| 36 | Open in editor | Open worktree or file:line in `editor` config, in split/tab/popup/process | `shell/edit.rs`, `open_in.rs` | A Place | 🔴 `open_in.rs` mostly process logic | S — same config; "in split" = terminal pane | ✅ |

## 4. Chat timeline

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 37 | Timeline list | Bottom-aligned virtual list, paging older rows, anchoring while rows change, follow pill back to end, glide/reveal animation of streaming text | `chat/mod.rs` (3.1k), `chat/model.rs` (3.3k), `chat/anchoring.rs`, `chat/follow.rs`, `chat/glide.rs`, `chat/reveal.rs`, `chat/latch.rs`, `chat/rows.rs`, `chat/rows/frame.rs` | T Timeline{session,scope,tail}, Live; C→ LoadOlder | 🟡 `chat/model.rs` (gpui only in tests) — **core of the port**; 🔴 list/anchoring | L — own virtual list over wrapped line cache; animation dropped | ✅ follow pill at the foot while scrolled up (“n new”, “Question waiting”), End/G or a click back to the end; glide/reveal animation dropped (decided) |
| 38 | Prompt & reply rows | User prompt bubbles (chips, attachments, sender "from agent X"/rampant reason), assistant replies, copy menus | `chat/rows/prompt.rs`, `chat/rows/reply.rs`, `chat/sender.rs`, `chat/message_link.rs` | — | 🟡 `chat/sender.rs` | M | ✅ |
| 39 | Markdown | Headings, lists, tables, quotes, links, inline code, task lists, HTML-ish; cached per block while streaming | `chat/markdown.rs`, `style.rs`, `rampant-markup-view` (tables, highlight) | — | ✅ `rampant-markup` (Document tree, highlight, file links, commands); 🔴 `chat/markdown.rs` calls `rampant_markup_view::parts/doc_texts` → move those to `rampant-markup` | M — Document → `Vec<Line>` with wrapping; tables with box drawing | ✅ |
| 40 | Code blocks | Syntax-highlighted fences, copy button, shell command blocks (copy last command) | `rampant-markup/highlight.rs`, `rampant-markup-view/highlight.rs`, `chat/last_command.rs` | — | ✅ `rampant-markup::highlight`, `commands` | S | ✅ copy-last-command from the replies loaded |
| 41 | Thinking | Collapsible thought rows | `chat/rows/thought.rs` | — | 🟡 | S | ✅ |
| 42 | Tool call cards | Title, input, details, output wells (preview cut short; fetch whole), open/close, skill lines, subagent type lines | `chat/rows/tool.rs`, `chat/rows/tool/{card,details,input,title}.rs`, `chat/rows/run.rs`, `chat/rows/well.rs`, `chat/skill.rs`, `chat/subagent_type.rs`, `chat/output.rs` | F ItemContent | 🟡 `tool/{card,details,input}.rs`; 🔴 title/run | M | ✅ |
| 43 | Full output view | Whole tool output over the window, numbered lines, copy | `chat/output_view.rs` | F ItemContent | 🔴 | S — full-screen pager | ✅ numbered lines, copy |
| 44 | Inline diffs | File edits as diffs with line numbers, word-level highlights, hunk gaps; Codex whole-patch | `chat/diff.rs` (1.7k), `chat/diff/words.rs`, `chat/patch.rs` | — | 🟡 `diff/words.rs`, `patch.rs` | M | ✅ |
| 45 | Images in chat | Tool images under calls, sent image thumbnails, Markdown local images & video stills; full-size viewer with zoom/pan | `chat/tool_images.rs`, `chat/attachments/images*.rs`, `chat/attachments/video*`, `chat/viewer.rs` (2.7k), `image_stage.rs` | F ToolImage | 🟡 `attachments/import_image.rs`, `png_rows.rs`, `video/still.rs` | M — `ratatui-image` (kitty/iTerm2/sixel, halfblock fallback); viewer = full-screen image or `open` in Preview | ✅ tool images, sent pictures and video stills show inline as thumbnails where the terminal has graphics (a server chat's copied through `ServerFiles::copy`); halfblock terminals keep the label; Markdown images stay a link line; `i` or a hint opens the viewer |
| 46 | Notices & errors | Notices (rewound, compacted, harness errors with short labels), agent reports (turn finished/failed/merged) folding | `chat/rows/notice.rs`, `chat/error_label.rs`, `chat/agent_report.rs` | A UndoRewind | 🟡 `error_label.rs`, `agent_report.rs` | S | ✅ harness errors read “Error · short label” (`rampant_view::notify::error_label`); a rewound notice offers `u undo` on the row itself |
| 47 | Subagents | Handoff/report cards in lead transcript, agents dock above composer, subagent pane (read-only transcript beside/over), step tape | `chat/subagent_cards.rs`, `chat/subagent_dock.rs`, `chat/subagent_pane.rs` (1.8k), `subagents/mod.rs`, `subagents/tape.rs`, `subagents/status.rs` | T Timeline (other scope), Live; A StopTask | 🟡 `subagents/status.rs` | M | ✅ agents dock above the composer (fold, open, `x` stops), agent pane over the chat with its own transcript, header and step tape; Enter on a handoff or report opens it |
| 48 | Tasks dock | "Tasks n" heading, current step / all steps | `chat/tasks.rs` | T Live | 🔴 small | S | ✅ |
| 49 | Goal | Agent's goal for harnesses with goals; set/clear | `chat/goal.rs` | A SetGoal | 🔴 | S | ✅ set, pause, resume and clear in the chat's controls (`m`); a goal banner over the composer with label, preview and time spent |
| 50 | Heartbeats | Header marks + popover, wake-up rows, heartbeat-sent prompts | `chat/heartbeats.rs` | A RemoveHeartbeat | 🔴 | S | ✅ heartbeats and wake-ups listed and removed in the chat's controls (`m`), wake-up rows with `x` cancel; header shows ⏰ next wake-up and ↻ heartbeat count |
| 51 | Watches & findings | Watch cards (what/how often), header count & popover; finding cards with evidence; pause/resume/stop | `chat/watches.rs`, `chat/findings.rs`, `chat/rows/finding.rs` | F Watch, WatchFindings, Watches; A PauseWatch, ResumeWatch, StopWatch | 🟡 `findings.rs`, `rows/finding.rs` | M | ✅ pause/resume/stop on the watch card (`p`/`x`) and in the chat's controls; ↵ on “and N more” opens the card, fetching its full copy when needed |
| 52 | MCP controls | Run-scoped MCP server list/toggles beside composer | `chat/mcp.rs` | F Mcp | 🔴 | S | ✅ MCP servers listed in the chat's controls (`m`) with status, sign-in in the browser and refresh |
| 53 | Status item & device-call & browser-note cards | Card where an agent made a status item (Remove); device action card with screenshot → timeline; note summaries | `chat/status_items.rs`, `chat/device_call.rs`, `chat/browser_note.rs` | T StatusBar, Devices; A StatusItem | 🔴 | S | ✅ status-item card follows the item's state (bar, words, failure) with `x` Remove while listed; device-call cards show as plain tool cards and browser-note summaries are left out, as the device timeline and page notes are delegated or dropped (#133, #132) |
| 54 | Find in transcript | Find bar, next/prev, matches in tool cards; open chat at a searched message | `chat/find.rs` (2.2k), `chat/found_message.rs`, `shell/found.rs` | F FindMessage | 🔴 | M | ✅ find-next/prev commands too |
| 55 | Minimap | Prompt ticks beside the transcript; jump; step message | `chat/minimap.rs` (2.3k) | F SessionPrompts | 🔴 | S — prompt list overlay / `[`/`]` jumps (Cmd StepMessage) | ✅ `[` `]` and step-message; `P` lists every prompt (rampantd's for pages not loaded), filterable, in-view ones marked, ↵ or a click goes there loading pages |
| 56 | Links in chat | File citations → changes panel (HTML → browser, images → viewer), commit hashes → changes, web links (local → preview, else system browser), turn links, session/worktree mention chips | `chat/file_links.rs` (2.3k), `chat/commit_links.rs`, `shell/web_links.rs`, `chat/message_link.rs`, `chat/path_probe.rs`, `shell/link_diff.rs`, `chat/worktree_mention.rs`, `links.rs` | F NamedCommits, Changes | ✅ `rampant-markup::file_links`; 🔴 rest | M — OSC 8 hyperlinks + a keyboard "hint" mode (label each link) + mouse click | ✅ file citations (plain words and inline code, only files that are there) open the changes panel's file mode at the line, or the file viewer outside the worktree, HTML in the browser, server files on a server; hashes link once `NamedCommits` finds them and open the commit; other schemes go to their app; click or `f` hints; OSC 8 ➖: an escape sequence in a ratatui cell's symbol breaks its width accounting and diffing |
| 57 | Select / copy / quote | Select text across rows, copy, quote a reply into the draft | `chat/quote.rs`, `rampant-ui/selectable.rs` | A SetDraft | 🔴 | M — app-level mouse selection, copy via OSC 52 (`pbcopy` fallback) | ✅ rows (`v`) and mouse drag selection by the character across rows, copied on finish (`copy_on_select`) or with `y`, `>` quotes it |
| 58 | Reading state | Window keeps reading position; marks seen only when shown; unread mark | `chat/away.rs`, `chat/activation.rs`, `shell/read_along.rs` | A MarkSeen | 🟡 `activation.rs` | S | ✅ reading position kept on switching chats; a “New” rule where what came since leaving (or an unread turn) begins, a “New messages” pill (`n`) while it is above, cleared by sending |
| 59 | Transcript → composer keys | Typing with transcript focused goes to composer; Tab moves there | `chat/to_composer.rs` | — | 🔴 | S | ✅ |

## 5. Composer

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 60 | Editor & send | Multiline editor; Enter sends or steers running turn; ⌥Enter queues; Esc in empty composer interrupts; undo/redo; draft synced to rampantd | `chat/composer.rs` (4.5k), `actions/draft.rs`, `actions/mod.rs`, `rampant-editor` | A SetDraft, Send, Interrupt, StopPrompt, Resend, DiscardUntouched | ✅ `rampant-text` (buffer, movement, chips); 🟡 `actions/draft.rs`, `actions/prompts.rs`; 🔴 `actions/mod.rs` (gpui Entity) | L — editor widget on `rampant-text` (wrap, cursor, selection, bracketed paste); ⌥Enter needs kitty keyboard protocol or a fallback (Ctrl-J / `\` Enter) | ✅ |
| 61 | Completions | `/` agent commands, `@` files/folders/chats/worktrees/sessions/agents, `#` PRs/issues; ↑↓/Tab/Enter rules | `chat/completion.rs`, `chat/mentions.rs`, `chat/references.rs`, `files.rs`, `file_search.rs`, `chat/github_mention.rs`, `chat/session_mention.rs`, `chat/git_mention.rs`, `chat/file_mention.rs` | F GithubReferences, SessionPrompts, PromptHistory | 🟡 `completion.rs`, `mentions.rs`, `references.rs`; 🔴 `files.rs`, `file_search.rs` | M — popup list above the composer | ✅ |
| 62 | Chips | Mentions/commands drawn as pills; Backspace deletes a whole mention; attachment chips selectable with ←→ | `rampant-text/chips.rs`, `rampant-editor/chips.rs` | — | ✅ `rampant-text::chips` | S — reverse-video spans | ✅ |
| 63 | Attachments | Paste/drop images, large pastes become tiles, videos by path, files; open pasted text view; sent to server's attachment store for remote chats | `chat/attachments.rs` (1.8k), `chat/attachments/{importing,tiles,images,video}.rs`, `chat/pasted_view.rs`, `remote_files.rs`, `image_clipboard.rs` | (attachment store on disk); `rampant_client::send_file` | 🟡 `import_image.rs`, `png_rows.rs`; ✅ `rampant_client::send_file` | M — drag-drop & paste arrive as bracketed paste: detect paths; clipboard images via `osascript`/`pngpaste`/`wl-paste`; tiles as one-line chips | ✅ clipboard images (⌃V/⌥V), dropped or pasted image/video/file paths, large pastes as chips that open a pasted-text view, attach-files picker; in server chats and server launches attachments go to the server first (`put_attachment`/`send_file`) and sending waits for them. Videos show their length, not a poster still |
| 64 | Image markup | Draw arrows/boxes/highlights/callouts on an attached image | `chat/markup.rs` (2.2k), `chat/markup/{marks,raster}.rs` | — | 🔴 | **Defer/drop** — or open in Preview.app "Markup" and re-import | ➖ Decided 4 |
| 65 | Prompt recall | ↑ on first row walks earlier prompts (session then project) | `chat/recall.rs` | F PromptHistory | 🟡 | S | ✅ |
| 66 | Queued prompts | Queue list in dock; edit in place (Esc cancels), move, send now, remove with Undo, failed delivery → resend/discard | `chat/dock.rs`, `chat/queued_edit.rs`, `actions/editing.rs`, `actions/prompts.rs` | A EditQueued, SetQueuedEdit, SaveQueuedEdit, CancelQueuedEdit, SendQueuedNow, RemoveQueued, RestoreQueued, MoveQueued, Resend, Discard | 🟡 `actions/prompts.rs`; 🔴 `actions/editing.rs` | M | ✅ |
| 67 | Stash | Stash tab & drawer: stash draft, restore, delete | `chat/stash.rs` | A StashDraft, RestoreStashed, DropStashed | 🔴 | S | ✅ |
| 68 | Foot pills | Model pill & picker, mode, reasoning effort, speed, context ring popover, narrow-pane shedding | `chat/meta.rs`, `chat/settings.rs` (2.8k), `chat/foot.rs` | A SetModel, SetMode, SetDefaultMode, SetEffort, SetSpeed; F StartDefaults, SessionInfo | 🔴 | M — one status line under the composer + pickers (Cmd ChooseModel/ChooseMode/ChooseEffort) | ✅ speed and context % in the foot; speed and default mode set in the chat's controls (`m`); `r` Try again on a failed prompt's notice; Context row in the controls opens a context/usage popover |
| 69 | Side chats | `/side <q>`, `/btw <q>`; side chat pane; delete; reopen last closed | `chat/side_chat.rs`, `shell/side_chat.rs` | A StartSideChat, DeleteSideChat, ReopenSideChat, Send, Interrupt | 🔴 | M | ✅ delete from the chat's controls (`m`, asked twice); reopen fixed in P6 |
| 70 | Sign in | "Sign in" button and `/login` run the harness's login in a terminal | `chat/sign_in.rs` | A Place (terminal) | 🔴 | S — run in a terminal pane / suspend TUI and run in foreground | ✅ |

## 6. New agent flow, harnesses, worktrees

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 71 | New agent / blank session | ⌘N new agent tab; "New agent in…"; choose harness (marks, order, why one can't run), where it runs: current checkout, new worktree (branch + base fields), existing branch or PR; remote host; queue first prompt | `chat/launch.rs` (5.4k), `chat/blank.rs`, `chat/facts.rs`, `harness.rs`, `actions/worktree.rs`, `shell/keys.rs` | T Index, Workspace; A NewSession, CreateWorktree, SetHarness, Send, LaunchRemote, StopWorktreeOp; F StartDefaults, CheckoutBranches | 🟡 `chat/facts.rs`; 🔴 `launch.rs` (split model/view) | L | ✅ "Use current files" on a server from the new-agent sheet keeps the composer's harness, prompt and attachments |
| 72 | Env hint | Under new worktree fields: `.env` files it starts without; ask an agent to set up; hide | `chat/launch/env_hint.rs` | F MissingEnv; A HideEnvHint | 🔴 | S | ✅ |
| 73 | First run / agent setup | No harness can run → list harnesses with install/sign-in steps, recheck | `chat/agent_setup.rs`, `shell/diagnostics.rs` | A RecheckHarnesses | 🔴 | M — onboarding screen; install/sign-in run in a terminal pane | ✅ with no agent ready the sheet lists every agent with its install/sign-in step; install, sign in and check again from there |
| 74 | Open branch or PR | Picker of branches & open PRs; open worktree with agent or shell | `branch_picker.rs`, `shell/open_branch.rs` | F CheckoutBranches, PullRequests, InspectWorktree; A CreateWorktree, Layout, DismissWorktreeOp | 🔴 | M | ✅ |
| 75 | Worktree setup progress | Step running/how far/stopped at; retry, continue, skip, stop, dismiss | `shell/setup.rs` | T Index (WorktreeOp rows); A RetryWorktreeOp, ContinueWorktreeOp, SkipWorktreeStep, StopWorktreeOp, DismissWorktreeOp | ✅ `client::sync::stages`; 🔴 view | M | ✅ |
| 76 | Fork / hand over / move | Fork session (where), hand over to another harness, move session to (new) worktree | `shell/moving.rs`, `branch_picker/moving.rs`, `shell/menu_commands.rs` | A ForkSession, HandOver, MoveSession, DismissWorktreeOp, StopWorktreeOp; F MoveOptions, CheckoutBranches | 🟡 `menu_commands.rs` | M | ✅ |
| 77 | Rewind | Esc Esc opens rewind dock; choose prompt; transcript previews the cut; files option; undo rewind | `chat/rewind.rs` (1.9k), `chat/rewind_keys.rs`, `chat/rewinding.rs` | A Rewind, UndoRewind; F RewindPreview | 🔴 | M | ✅ |
| 78 | Former checkout recovery | Conversations left in a removed checkout: recreate/restore | `shell/former.rs` | A RecreateWorktree, RestoreWorktree, SendQueuedNow | 🔴 | S | ✅ the first queued prompt is sent (`SendQueuedNow`) once a checkout is recreated or restored |

## 7. Approvals, questions, permissions

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 79 | Approval cards | Tool/command/plan/argument review in dock; Allow, Always, Deny with optional feedback; keyboard answers; why keys can't answer now | `chat/dock.rs` (4.3k), `chat/approval.rs`, `chat/approval_keys.rs`, `chat/rows/request.rs`, `chat/asked.rs`, `chat/follow_up.rs`, `chat/patch.rs` | T Live; A Approve, ApproveAlways, Deny | 🟡 `patch.rs`; 🔴 dock | M — the most important MVP item after chat | ✅ the composer answers or denies the request it was begun for, as the GUI's follow-up; `c` copies a proposed plan |
| 80 | Questions & forms | Agent questions (choices with digits, free text), multi-question forms answered in composer, nonblocking async questions in transcript | `chat/dock.rs`, `chat/async_questions.rs`, `chat/interaction.rs` | A Answer; F Interaction | 🔴 | M | ✅ answers in progress kept across switching and restarts |
| 81 | Secret requests | Masked secret field; provide, decline, inspect | `chat/secret.rs` | F Secret | 🔴 | S — masked input; never echo | ✅ |
| 82 | Worker requests strip | Requests from agents this agent started: Allow/Deny or Open | `chat/workers.rs` (1.5k) | A Approve, Deny; F RequestOutcome | 🔴 | M | ✅ no “who won” text |
| 83 | Global approve/deny keys | Cmd ApproveRequest / DenyRequest from anywhere | `shell/keys.rs` | A Approve, Deny | ✅ keymap | S | ✅ approve/deny keys answer the one chat in view that waits (main or any pane); with several it asks to select one |

## 8. Terminals

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 84 | Terminal pane | Live shell from PTY shim: colours, cursor, scrollback, mouse reporting, alt screen, IME, selection/copy-on-select, find, clear, select all, option-as-meta, bell | `rampant-terminal-view` (11.5k), `shell/split.rs` | T Index (Terminal rows); A StartTerminal, ReopenTerminal, CloseTerminal, Layout Place | ✅ `rampant_client::terminal` (Viewer, input), ✅ `rampant-terminal-model` (selection, viewport, links) | L — blit `Screen` cells into a ratatui `Buffer`; re-encode crossterm keys/mouse to the shim's input; nested-terminal caveats (true colour, underline styles) | ✅ mouse: reports to programs that ask, else drag/double/triple-click selection, copy on select, wheel through history, click focuses the pane; Shift/Alt keep a gesture local where the host terminal passes them on; IME is the host terminal's |
| 85 | Terminal links | ⌘/Ctrl-click link or path, hint | `shell/terminal_links.rs`, `shell/link_policy.rs` | — | ✅ `terminal-model::links`; 🟡 `link_policy.rs` | S | ✅ Ctrl-click (⌘ isn't passed by terminals), or `o` in copy mode, opens a URL in the system browser, a file reference in the editor, another worktree's folder as that worktree; a server's are copied unless public web; the hint shows in copy mode's bar (no hover underline: terminals report no modifier presses) |
| 86 | Terminal marks | Bell / finished command while out of view → mark on line | `shell/marks.rs` | T Index | 🟡 | S | ✅ bell 🔔 / finished-command • after the sidebar line, cleared when shown; the tab strip doesn't show them |
| 87 | Terminal → chat | Add selected terminal text to a chat's draft | `shell/terminal_to_chat.rs` | A SetDraft | 🔴 | S | ✅ to the agent beside it, else its worktree's last active, else a new agent; a server's terminal text goes to a chat on the server (uploaded with `put_attachment` as the composer takes it), or to a new agent the server places in a new tab |
| 88 | Popup shell | ⌃F p toggles a worktree's (or global) popup shell over the window | `shell/popup.rs` | A EnsurePopup, EnsureGlobalPopup, CloseTerminal; F PopupOutput | 🔴 | M — centred overlay pane | ✅ |
| 89 | Command popups & scripts | Configured popups run a command, result goes back where opened; personal scripts | `shell/command_popup.rs`, `shell/commands.rs` | A RunPopup, CloseTerminal, RecheckHarnesses; F PopupOutput, RunScript | 🔴 | M | ✅ popups run (RunPopup, PopupOutput) by key or palette at their configured size (`popup_sizes` presets too), result to terminal (typed/paste), composer caret or clipboard; one closed before rampantd names its terminal closes it then; scripts run (RunScript), on a server's pane by the server's rampantd |
| 90 | Copy last command | Copy the agent's last shell command | `chat/last_command.rs` | — | ✅ `rampant-markup::commands` | S | ✅ from the replies loaded; doesn't page older ones in |

## 9. Changes panel (diff & review)

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 91 | Changed files tree & diff | Tree (dirs, statuses), one-file or all-in-one-scroll, side-by-side, wrap, hide whitespace/tests, unchanged lines expand, keeps reading position while reloading, other worktree arrival | `changes/mod.rs` (2.6k), `changes/{diff_view,file_list,tree,tree_split,items,toolbar,prefs,unchanged,reading,arrival,ahead}.rs` | F Changes, ChangedFile, UnchangedLines, FilesMoved, FilesMovedEnd; T Workspace (`changes` prefs) | 🟡 `tree.rs`, `items.rs`, `reading.rs`, `arrival.rs`, `ahead.rs`; 🔴 rest | L | ✅ other worktree's arrival held back until its parts are read, at most 500 ms from the first (`changes/arrival.rs`) |
| 92 | Commit timeline | Branch commits over the files; cards per commit/range/turn; step commits; rebase stopped over both; draggable split | `changes/timeline/*` | F WorktreeHistory | 🟡 `timeline/rows.rs` | M | ✅ |
| 93 | Review comments | Comment on line ranges, drafts follow edits, cards under lines, tray with recipient (chat/new chat), send one or all as one prompt; reply effects | `changes/{comments,commenting,review,drafts,comment_cards,tray,recipient}.rs` | A Send, NewSession | 🟡 `comments.rs`, `commenting.rs`, `review.rs`, `drafts.rs`; 🔴 `recipient.rs`, tray | M | ✅ `s` steps through the chats then a new chat started for them; `C` opens the tray (go to, remove, send, out-of-view reasons); unsent comments kept across a restart (`crate::kept`) |
| 94 | Git actions | Discard file/hunk (+undo), push, create branch for detached HEAD, PR in header, ask agent to commit, continue/abort stopped rebase, put back set-aside changes | `changes/acting/{mod,bar,strips,commit}.rs`, `actions/commit.rs`, `file_actions.rs` | A Git; G Discard, UndoDiscard, Push, CreateBranch, ContinueRebase, AbortRebase, PutBack, UndoRebase; F GitState; T Live | 🟡 `acting/mod.rs` | M | ✅ no PR in the panel's header |
| 95 | File mode | One file whole with bar, back to diff place; rendered Markdown; images as pictures (checkerboard, zoom); conflicts' two sides | `changes/{file_mode,whole,rendered,picture,conflict}.rs` | F ChangedFile | 🟡 `conflict.rs` | M — images via `ratatui-image` | ✅ Markdown rendered as the chat renders replies (`rampant_view::changes::rendered`), `r` its source at the same block, the choice held per file |
| 96 | Find in changes | Find bar in panel | `changes/find.rs` | — | 🔴 | S | ✅ |
| 97 | Since departure | Changes since files left another machine | `changes/departure.rs` | — | 🔴 | S | ✅ with the note of how far the local branch moved (`rampant_view::changes::departure`) |

## 10. Worktree operations

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 98 | Rebase | Rebase worktree onto base; toast or banner; conflict stops; undo | `shell/rebase.rs` | A RebaseWorktree; G UndoRebase | 🟡 | S | ✅ |
| 99 | Merge (and remove) | Merge into base (`--rebase`), ask before rebasing under a working agent, toast/banner, merged worktree removal | `shell/merge.rs`, `rebase_busy.rs`, `sidebar/merge.rs` | A MergeWorktree, RebaseWorktree, RemoveWorktree; F InspectWorktree; S→ MergeWaiting | 🔴 | M | ✅ |
| 100 | Update main | Fetch & fast-forward main checkout | `shell/update_main.rs` | G Update | 🔴 | S | ✅ |
| 101 | Remove worktree | Clean → straight to Recently removed; else sheet of what exists only there/what runs; remove anyway, unlock, stop processes; restore; recently removed list | `remove_worktree.rs` (2.5k) | A RemoveWorktree, RemoveAnyway, RestoreWorktree, RetryWorktreeOp, UnlockWorktree, StopProcesses, DismissWorktreeOp, MergeWorktree; F InspectWorktree, RemovedWorktrees; S→ WorktreeRemoved | 🔴 | M | ✅ |
| 102 | Clean up worktrees | Sheet of candidates grouped by reason, merged preselected, checked then removed a few at a time | `cleanup.rs` (3.5k) | F CleanupCandidates, InspectWorktree, WorktreeSize; A RemoveWorktree, DismissWorktreeOp | 🔴 | M | ✅ |
| 103 | Base, git, branch utilities | Set worktree base, set up git, set up worktrees, copy branch name | `shell/menu_commands.rs`, `shell/keys.rs` | A SetWorktreeBase; F Branches | 🟡 | S | ✅ |

## 11. Search, palette, keys, pickers

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 104 | Command palette | ⇧⌘P / prefix `:` — every command with its current keys, disabled reason | `palette.rs` (2.9k), `shell/commands.rs`, `shell/session_commands.rs` | F Watches, RunScript; A Layout NextLayout | ✅ `rampant-keymap::Cmd`; 🔴 availability rules | M | ✅ Watches… lists the profile's watches (paused count) and opens the chat each checks for; ports and jobs are entries through Open port… and Stop process… |
| 105 | Prefix key & key card | ⌃F arms prefix; card listing what next key does (dims unavailable); Show Keys list | `prefix.rs`, `shell/prefix_mode.rs`, `shell/keys.rs` (2.7k), `keymap.rs` | F ConfigFile | ✅ `rampant-keymap::{keymap,card}` | S/M — card is a centred popup grid | ✅ |
| 106 | Menu bar | macOS menus (Rampant/File/Edit/View/Session/Window/Help) mirroring commands | `menu_bar.rs` | — | ✅ table of command names | S — palette groups by menu name; no native menu | ✅ |
| 107 | Window chooser / project switcher / project picker | tmux choose-tree of worktrees+tabs (all profiles on second press); switch/last project with visits; open or create project, roots, typed paths, Tab completion, "Open folder…" | `chooser.rs` (5.3k), `visits.rs`, `folder_dialog.rs` | F Repos, HostInfo, BrowseDirectory, ValidateCheckout; A OpenProject, CreateProject, AddProjectRoot | 🟡 `visits.rs`; 🔴 chooser (rows said GPUI-free but file mixes) | L — no system folder dialog: path field with completion | ✅ |
| 108 | Add project root | Sheet: typed/pasted/completed path, preview of repos found | `root_sheet.rs` | F RootPreview; A AddProjectRoot | 🔴 | S | ✅ |
| 109 | Search past sessions | ⌘K: every harness's past sessions searched as you type, hits with snippets; open at message | `search.rs`, `history_hit.rs`, `shell/found.rs`, `chat/found_message.rs` | F SearchHistory, FindMessage | 🔴 | M | ✅ no date groups when empty; this machine only |
| 110 | Open file | File picker over git-tracked & untracked files, recent first | `file_picker.rs`, `file_search.rs`, `files.rs`, `opened_files.rs`, `shell/open_file.rs` | T Workspace (`opened_files`) | 🟡 `opened_files.rs` | M | ✅ |
| 111 | Search file text | ripgrep-backed search window over worktree files | `file_search_window.rs`, `text_search.rs`, `shell/search_files.rs` | — | 🟡 `text_search.rs` | M | ✅ |
| 112 | Tooltips | Label + key caps of the command | `tooltip.rs` | — | ✅ keymap | S — status-line hints instead | ✅ |

## 12. History, usage, settings, diagnostics

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 113 | History | Every harness's past sessions, paged, filters (project/harness/date), grouped, preview conversation, find in preview, across machines, continue/delete (Trash plan) | `history/mod.rs` (4.5k), `history/{filter,find,merge,source,delete}.rs`, `shell/past_sessions.rs` | F BrowseHistory, HistoryMessages, HistoryDeletion; A DeleteHistory | 🟡 `filter.rs`, `merge.rs` | L | ✅ every connected server's rows merged in (by age, or each machine's best matches in turn), labelled with the server, filtered by its projects, and continued, forked, read, deleted or opened there; a session whose directory is gone offers its project's snapshots (Recently removed) or, for Codex, continuing in another worktree |
| 114 | Usage | Per-agent tabs, weekly limit, tokens by day/week/month, by project/model, chats & workers | `usage/{mod,draw,figures,tip}.rs`, `shell/usage.rs` | F Usage, HistorySession | 🟡 `usage/figures.rs` | M — ratatui `BarChart`/`Sparkline` | ✅ |
| 115 | Settings page | Sections Agents, Servers, Notifications, Appearance, Status bar, Sidebar, Terminal, Devices, Projects; advanced Profiles, Keys, Commands, All; ~48 rows writing config keys (`agents.idle_stop`, `agents.auto_continue`, `power.keep_awake`, `titles.*`, `notifications.*`, `ui.theme/light_theme/dark_theme/spinner/...`, `status_bar.usage.style`, `sidebar.*`, `github.show_new`, `terminal.*`, `devices.*`) | `settings.rs` (4.5k), `settings/agents.rs`, `settings/status_bar.rs` | T Workspace (AppConfig), Index; A SetConfig, RemoveProjectRoot, ArrangeStatusBar, StatusItem; F Repos | 🔴 rows table is static → extract | L — form list; terminal-only keys (`terminal.font_*`, `ui.text_size`, `ui.inactive_pane_opacity`) hidden or marked GUI-only | ✅ |
| 116 | Themes | Theme picker with swatches + live sample sidebar, light/dark filter, step theme, system appearance | `theme_picker.rs`, `themes.rs`, `shell/themes.rs`, `sidebar/sample.rs`, `style.rs` | A SetConfig ui.theme | ✅ `rampant-theme` | M — map theme tokens to RGB; system light/dark via OSC 11 background query | ✅ |
| 117 | Diagnostics | On-demand local diagnostics list, retry/recheck, open config; copy safe snapshot | `shell/diagnostics.rs` | A (local) Recheck, Retry, OpenConfig | ✅ `rampant-doctor` | M | ✅ |
| 118 | Support | Reveal logs/data folder/crash reports, open daemon log, copy support info | `shell/support.rs` | — | 🔴 small | S — `open`/`xdg-open`, or `$PAGER` | ✅ |
| 119 | Debug info / links | Copy session link `rampant://session/…`, `@session:<id>`, debug info (`ctl session info`) | `shell/debug_info.rs`, `links.rs` | F SessionInfo | ✅ `rampant_model::link` | S | ✅ |

## 13. Status bar, notifications, updates

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 120 | Status bar | Connection state, session counts, focused worktree's PR, plan usage, agents item with hover card (needing you/working/unread) | `status_bar.rs` (1.7k), `status_bar/{bar,agents}.rs` | T Index, Jobs, Workspace; F Peek | 🔴 `BarState` derivation → extract | M — bottom line | ✅ |
| 121 | User status items | Programs in `statusbar/` folder print pictures (text, graphs, rings, cells, SVG); click/menu/restart/remove; broken item card; arrange left/right | `shell/status_items.rs`, `status_bar/pieces*.rs`, `status_bar/preview.rs`, `settings/status_bar.rs` | T StatusBar; A StatusItem, ArrangeStatusBar; C→ StatusFocus | 🔴 | M — text + unicode bars/braille sparklines; SVG → skip or image protocol | ✅ |
| 122 | Notifications | Banners & sounds when an agent needs you/finished, shell OSC 9/777, Dock count, click → agent/shell, opt-in | `notifications/{mod,policy,content,activation}.rs`, `shell/banners.rs`, `rampant-ui/notify`, `rampant-ui/sound.rs` | S→ AttentionRaised/Cleared, TerminalNotice; T Index, Workspace; F Peek | 🟡 `notifications/policy.rs`; 🔴 `content.rs` (rampant_ui::notify::Content) | M — emit OSC 9 / OSC 777 to host terminal (Ghostty, iTerm2, kitty, WezTerm), BEL, optional `osascript`/`notify-rust`; no Dock badge; click-routing only via terminal focus | ✅ OSC 9/777 (Decided 3); server agents raise none (P4b) |
| 123 | Updates | Background check/download, status bar item, update sheet with notes, Restart to update, What's new | `updates/{mod,sheet,notes,control}.rs` | — | ✅ `rampant-update` | M — install path changes (tarball/Homebrew: "brew upgrade" hint) | ✅ |

## 14. Remote servers / hosts

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 124 | Host registry | Connect to local + every registered server's rampantd over SSH tunnels, per-host state | `hosts.rs` (3.5k, gpui), `hosts/remote_update.rs` (1.4k), `hosts/uninstall.rs` | all topics per host | ✅ `rampant_client::{ssh,tunnel,bridge}`, ✅ `rampant-remote`; 🔴 `HostRegistry` | L — extract registry to `rampant-client`/`rampant-remote` first | ✅ P4b does the follow-ups |
| 125 | Server setup | Add server modal: SSH target, install steps rail, progress, errors | `servers/{mod,modal,view,progress}.rs` | — | ✅ `rampant_remote::servers::SetupMachine` | M | ✅ P4b does the follow-ups |
| 126 | Multi-host sidebar | Per-host collapsible sections, reconnect, "While away" summary cards | `shell/multi_sidebar.rs`, `sidebar/hosts.rs`, `reconnect.rs`, `shell/peers.rs` | F ActivitySince | ✅ `rampant_remote::reconnect`; 🟡 `reconnect.rs` | M | ✅ P4b does the follow-ups |
| 127 | Remote launch | Durable idempotent agent launch on a server, cancel, status | `remote_launch.rs` (2.5k, gpui) | A LaunchRemote, CancelLaunch; F LaunchStatus | 🔴 coordinator (gpui tasks) | M | ✅ P4b does the follow-ups |
| 128 | Transfers | Copy from this Mac…, Use current files, return worktree; pairing; failure text | `transfer.rs`, `transfer/{machine,runner,sheet,origin,failure}.rs` | A Transfer (TransferAction…); F Transfer, Branches, HostInfo, Repos, ValidateCheckout | 🟡 `transfer/machine.rs` (3.9k, blocked on moving `HostId`, `LaunchChoice/LaunchPlace/CurrentFiles`); ✅ `rampant_remote::transfer` | L | ✅ the server worktree is listed and opened after a seed copy; ⌃B goes back from the seed confirm step to the picker |
| 129 | Remote ports & files | Server ports forwarded here on demand (sidebar, menus, links), address rewriting; server files listing/copies | `remote_ports.rs`, `shell/server_ports.rs`, `server_files.rs` | F FileFacts | ✅ `rampant_remote::ports`, `rampant_client::tunnel` | M | ✅ server files open from chat links as copies (picture or file viewer), as this machine's pictures show in the viewer (inline thumbnails are #45's, for both); server chats' @-mentions and the open-file picker list the server worktree, and the palette offers open-file in a server's view |

## 15. Browser preview and device (delegate to external apps)

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 130 | Local page preview | Page beside a chat (WKWebView / offscreen WebKitGTK), server pages via forwarded port, cookie stores per project, light/dark | `shell/browser/{mod,view,native,offscreen,server,store,appearance,divider,capture,windows}.rs`, `browser_engine/*` | S→ OpenBrowser; C→ BrowserReply | — | S — **open the system browser** (`open`/`xdg-open`) at the URL (rewritten to the forwarded port for servers); reply to `OpenBrowser` with success | ✅ |
| 131 | Agent browser calls | `rampant browser` snapshot/screenshot/click/type/wait on the page the user sees | `shell/browser/agent.rs` | S→ BrowserCall, BrowserCallEnded; C→ BrowserReply | — | ✅ **Done in rampantd** (`crates/rampant-browser`): an installed Chrome/Chromium/Edge, headless over the DevTools pipe, answers every call on a page of its own per chat (cookies per project); rampantd no longer sends `BrowserCall`/`BrowserCallEnded`, so the TUI needs nothing for it. `OpenBrowser` still goes to the UI (#130) | ✅ headless engine in rampantd (`rampant-browser`); a server's rampantd answers its agents' calls the same way |
| 132 | Page notes / annotate | Mark areas on a page, notes tray, send as one prompt | `shell/browser/notes.rs` | A Send | — | **Drop** (needs embedding), or keep only if (b) above | ➖ Decided 4 |
| 133 | Device pane | Live simulator screen beside chats, touches/keys, open/close/choose device, lease ("who has control"), opens by itself when an agent uses it, replace device sheet | `shell/device/{mod,view,own,lease,beside,phase,unasked,replace,way,link,frames,glass,...}.rs` | T Devices; A Device (DeviceCommand) | 🟡 `link.rs`, `opened.rs`, `relay.rs`, `make.rs`; ✅ `client::sync::leases` | M — panel with device phase/lease/status text + "open in Simulator.app" (`open -a Simulator`, focus the UDID); close/choose via actions | ✅ the card says why it waits and when it tries again, and offers to close the device in its way |
| 134 | Device inspect & look-back | Point at UI element → source code, notes with crops; timeline of runs (journal, logs, stills), export/delete recordings | `shell/device/inspect/*`, `shell/device/timeline/*` | — | 🟡 `timeline/axis.rs`, `inspect/note.rs` | **Defer**: journal as text list, recordings opened in QuickTime/`open`; inspect dropped | ➖ Decided 4 |

## 16. Links, drag-and-drop, clipboard, misc

| # | Feature | User sees / does | GUI files | Protocol | Logic | TUI | P6 |
|---|---|---|---|---|---|---|---|
| 135 | `rampant://` URL scheme | `rampant://session/<id>[#turn]`, `rampant://open?path=` from other apps → show session/turn or open folder (ask for unknown folders) | `links.rs`, `open_links.rs`, `shell/open_links.rs`, `open_folder.rs`, `rampant-ui/scheme` (LaunchServices registration), `main.rs` | A OpenProject, KeepSidebarProjects, ListSidebarProject, Layout, SelectWorktree, OpenAgent | ✅ `rampant_model::link`, ✅ `app_instance` | M — `rampant open <link>` forwards to the running TUI. OS-level scheme registration needs a bundle: **decision**: ship a tiny `Rampant Links.app` shim that runs `rampant open "$url"`, or drop OS registration | ✅ OS registration dropped (Decided 2) |
| 136 | Drag-and-drop | Files/images onto composer; folders onto Dock icon | `chat/attachments/importing.rs`, `open_links.rs` | — | — | S — terminals paste dropped paths (bracketed paste) → treat as attachments | ✅ files dropped into a server's terminal are sent there first and their server paths typed |
| 137 | Clipboard | Copy text; copy image (PNG) to clipboard; demo clipboard isolation | `image_clipboard.rs`, `demo_clipboard.rs` | — | 🟡 `demo_clipboard.rs` | S — OSC 52 for text; images via `osascript`/`wl-copy` | ✅ |
| 138 | Dev control socket | Agents drive a debug app: snapshots, clicks, keys, update states (`scripts/demo-app --control`, `ui_test.py`, `ui_scenarios/*`) | `dev_control/*`, `updates/control.rs` | — | 🔴 | M — TUI equivalent: render to `TestBackend` buffer + control socket (`--control`) returning text frames; much simpler than GPUI's | ✅ |
| 139 | Debug flags | `--markdown-demo`, `--check-browser`, `--print-webkit-helper*` | `markdown_demo.rs`, `browser_engine/check.rs` | — | — | **Drop** with the GUI (webkit helper only if 131(b)) | ➖ goes with the GUI |
| 140 | Usage limit messaging | Same wording in row, header, hover, banner, above composer | `sidebar/limit.rs` | T Index | 🔴 small | S | ✅ the limit sentence above the composer |
| 141 | Icons | SVG icons, harness marks (Antigravity coloured) | `icons.rs`, `svg_draw.rs`, `rampant-ui/assets.rs` | — | — | S — Unicode/Nerd-font glyph table with ASCII fallback | ✅ |

**Total: 141 checklist items** (≈ 125 to implement, 16 dropped/deferred/decision items: 3, 7, 8, 64, 131, 132, 134, 139, plus the external-delegate simplifications in 130/133/135).

## 17. GPUI-free code already inside `rampant-app` (move first)

`actions/{draft,focus,prompts}.rs`; `afterimage.rs`; `browser_engine/*` (Linux only, likely dropped);
`changes/{acting/mod,ahead,arrival,commenting,comments,conflict,drafts,items,reading,review,timeline/rows,tree}.rs`;
`chat/{activation,agent_report,completion,error_label,facts,findings,mentions,patch,recall,references,sender}.rs`,
`chat/attachments/{import_image,png_rows,video/still}.rs`, `chat/diff/words.rs`,
`chat/rows/{finding,thought,tool/card,tool/details,tool/input}.rs`; `chat/model.rs` (gpui only in tests);
`demo_clipboard.rs`, `display_blob.rs`, `fmt.rs`, `history/{filter,merge}.rs`, `launch_env.rs`, `links.rs`,
`notifications/policy.rs`, `opened_files.rs`, `paths.rs`, `reconnect.rs`, `shell/{chosen,link_policy,marks,menu_commands,open_close,rebase}.rs`,
`shell/device/{link,make,opened,over,relay,inspect/note,timeline/axis}.rs`, `sidebar/{close,focus,folds,model,snooze_time,traversal,upstream}.rs`,
`subagents/{status,fixtures}.rs`, `sync/state.rs`, `text_search.rs`, `transfer.rs`, `transfer/{failure,machine}.rs`,
`usage/figures.rs`, `visits.rs`, `workspace.rs`. ≈40.6k lines. Near-misses needing a small cut:
`chat/markdown.rs` (uses `rampant_markup_view::parts/doc_texts`), `notifications/content.rs`
(`rampant_ui::notify::Content`), `resources/mod.rs` (`gpui::Global`), `actions/mod.rs`, `hosts.rs`,
`remote_launch.rs`, `status_bar.rs` `BarState`, `settings.rs` row table, `chooser.rs` rows.

## 18. GUI test suites whose behaviour must be preserved

Port the behaviour (not the GPUI harness) into tests against the extracted models or the TUI's
`TestBackend`. Counts are `#[test]`s per file.

- **Chat** (~950): `chat/tests.rs` and `chat/tests/{forms 22, on_send 20, sending 19, mentioning 19, drafting 16, queued_edit 15, remote_files 13, hashing 13, tool_cards 10, dock_keys 8, history 7, slash 6, server_files 6, referring 6, projection 6, findings 6, attaching 6, stopping 5, replies 5, redraws 5, media 5, lifecycle 4, commit_links 4, watches 3, theming 1}.rs`; `chat/workers/tests.rs` 33; `chat/subagent_pane_tests.rs` 27; `chat/approval/tests.rs` 13; `chat/approval_keys/tests.rs` 6; `chat/secret/tests.rs` 9; `chat/subagent_cards/tests.rs` 8; `chat/subagent_tests.rs` 6; inline tests in `chat/model.rs`, `completion.rs`, `mentions.rs`, `references.rs`, `markdown.rs`, `diff.rs`, `launch.rs`, `composer.rs`, `rewind.rs`, `find.rs`.
- **Shell** (~876): `shell/worktree_tests.rs` 49, `shell/machines_tests.rs` 19, `shell/chosen_tests.rs` 16, `shell/navigation/tests.rs` 15, `shell/unread_worktrees_tests.rs` 14, `shell/dimmed_tests.rs` 13, `shell/terminal_to_chat_tests.rs` 12, `shell/opening_tests.rs` 11, `shell/worker_row_tests.rs` 10, `shell/view_file_tests.rs` 9, `shell/server_ports_tests.rs` 9, `shell/project_icon_tests.rs` 9, `shell/archive_row_tests.rs` 8, `shell/web_links_tests.rs` 7, `shell/subagent_tests.rs` 6, `shell/approval_tests.rs` 6, `shell/{stats_tip,search_files,redraw,last_command,heading_tag,covered_keys}_tests.rs` 5 each, `shell/{watch,reopen,open_file,menu_command,heading_click,comments_recipient}_tests.rs` 4 each, `shell/relaunch/tests.rs` 4, `shell/menu_bar_tests.rs` 2, `shell/step_message_tests.rs` 1; inline in `shell/keys.rs`, `split.rs`, `context_menu.rs`, `merge.rs`, `setup.rs`, `popup.rs`.
- **Browser/device** (drop or rewrite with the delegate design): `shell/browser/tests.rs` 45, `shell/browser/server_tests.rs` 34, `browser_engine/tests.rs` 23, `shell/device/own_tests.rs` 36, `shell/device/timeline/tests.rs` 27, `shell/device/tests.rs` 22, `shell/device/way_tests.rs` 11, `shell/device/inspect/tests.rs` 8, `shell/device/timeline/kept_tests.rs` 6. Keep the lease/ownership/"opens by itself" behaviour (own_tests, way_tests).
- **Sidebar** (~216): inline in `sidebar/model.rs`, `focus.rs`, `folds.rs`, `menu.rs`, `peek.rs`, `headings.rs`, `lines.rs`; `sidebar/subagent_tests.rs` 8.
- **Changes** (~190): `changes/tests.rs` 46, `changes/tests/{timeline 21, acting 19, unchanged 11, recipient 11, reading 11, whole 7, columns 6, drafts 5, server 4, arrival 4, file_list 3, clicking 1}.rs`.
- **Other app modules**: `actions` 55, `notifications` 51 (`notifications/server_tests.rs` 11), `history` 49, `status_bar` 41, `hosts` 37, `transfer/tests.rs` 29, `updates/tests.rs` 25, `settings` 27, `subagents/tests.rs` 24, `usage/tests.rs` 20, `resources` 22, `servers/tests.rs` 7, `relaunch/controller_tests.rs` 10, `kept/tests.rs` 6, `chooser.rs` 37, `cleanup.rs` 24, `remove_worktree.rs` 23, `workspace.rs` 21, `open_in.rs` 15, `palette.rs` 12, `keymap.rs` 13, `prefix.rs` 7, `search.rs` 6, `switcher.rs` 6, `toast.rs` 7, `tabs.rs` 8, `visits.rs` 7, `text_search.rs` 8, `remote_ports.rs` 8, `remote_launch.rs` 7, `reconnect.rs` 7, `harness.rs` 6, `branch_picker` 14.
- **GUI crates**: `rampant-terminal-view` 95 (keyboard encoding, pointer/mouse reporting, selection, find — port the encoding tests to the TUI's input layer), `rampant-ui` 122 (notify linux/mac, scheme registration, selectable, find_bar), `rampant-markup-view` 30 (tables, highlight → port to TUI markdown renderer), `rampant-editor` 13 (chips, editing → `rampant-text`).
- **End-to-end UI scenarios** (`scripts/ui_test.py`, `scripts/ui.py`, `scripts/ui_git.py`, `scripts/ui_scenarios/{browser,browser_logins,browser_shots,changes_commit,changes_discard,changes_live,changes_look,changes_push,changes_rebase,diagnostics,merges,navigation,review,showcase,terminal,worker_approvals}.py`, `scripts/demo-app`, `scripts/demo_control.py`, `scripts/test-demo-{lifecycle,routed,urls,code}`, `scripts/term-gui-bench`, `scripts/term_gui_bench.py`, `scripts/update-test`, `scripts/upgrade-test`): re-target to the TUI's control socket (§16 #138), except the browser ones.

## 19. Build plan (work packages)

Each package is one agent's job (≤ a few thousand lines), in its own worktree, touching disjoint
files. "Extraction" packages move code out of `rampant-app` **behaviour-preserving** while the GUI
keeps passing its tests; TUI packages each own a directory under `crates/rampant-tui/src/`.
WP-0 (scaffold) is being done now by another agent.

### Phase 1a — extractions (parallel, all depend only on main)

| WP | Scope | Moves (from `rampant-app` → target) | Depends |
|---|---|---|---|
| **X1 Workspace & sidebar model** | Workspace reading, layout ops, sidebar view-model, folds, traversal, visits, chosen, snooze times, close, open_close, menu_commands, actions/{draft,focus,prompts}, kept file format | `workspace.rs`, `sidebar/{model,focus,folds,traversal,close,snooze_time,upstream}.rs`, `visits.rs`, `opened_files.rs`, `display_blob.rs`, `shell/{chosen,open_close,menu_commands,marks,link_policy,rebase}.rs`, `actions/{draft,focus,prompts}.rs`, `subagents/status.rs`, `sidebar/limit.rs` logic → new crate **`rampant-view`** (GPUI-free view-models; or `rampant-client::view`) | — |
| **X2 Chat model** | Chat rows projection, markdown block cache, completion/mentions/references/recall, findings, facts, patch, word diffs, error labels, sender, agent reports, tool card text, thought rows, image import | `chat/{model,markdown,completion,mentions,references,recall,findings,facts,patch,error_label,sender,agent_report,activation}.rs`, `chat/diff/words.rs`, `chat/rows/{finding,thought,tool/card,tool/details,tool/input}.rs`, `chat/attachments/{import_image,png_rows}.rs` → `rampant-view::chat`; `rampant_markup_view::{parts,doc_texts}` → `rampant-markup` | — |
| **X3 Changes, history, usage, notifications logic** | Changes items/tree/review/comments/drafts/reading/arrival/ahead/conflict/acting, timeline rows; history filter/merge; usage figures; notification policy (+ Content type out of rampant-ui); text_search; resources numbers; status bar `BarState`; settings row table | `changes/{tree,items,review,comments,commenting,drafts,reading,arrival,ahead,conflict,acting/mod,timeline/rows}.rs`, `history/{filter,merge}.rs`, `usage/figures.rs`, `notifications/{policy,content}.rs`, `text_search.rs`, `resources/mod.rs` (drop `Global`), `status_bar.rs` BarState, `settings.rs` rows → `rampant-view::{changes,history,usage,notify,resources,status,settings}` | — |
| **X4 Hosts & remote** | `HostRegistry` without GPUI, remote launch coordinator, reconnect summaries, transfer machine (after moving `HostId`, `LaunchChoice`, `LaunchPlace`, `CurrentFiles`), transfer origin index, remote ports/server files model | `hosts.rs` (split), `remote_launch.rs` (split), `reconnect.rs`, `transfer/{machine,origin,failure,runner}.rs`, `remote_ports.rs`, `server_files.rs` model → `rampant-remote` / `rampant-client` | — |

X1–X4 run in parallel; each touches separate app modules. X2 and X3 both add modules to
`rampant-view`: create the crate in X1 first (or let each add its own module file and merge
`lib.rs` by hand).

### Phase 1b — TUI MVP (needs WP-0 + the matching extraction)

| WP | Scope (checklist #) | TUI dir | Depends |
|---|---|---|---|
| **T1 Shell & layout** | Connection/banners/toasts (1–6, 9–11), sidebar render + menus + multi-select + attention + toggle + close + profiles (12–16, 20–25, 28, 140), tabs/splits/headers/rename/opening (29–36), basic status bar line (120), Showing/Focused/StatusFocus | `src/shell/`, `src/sidebar/`, `src/status/` | WP-0, X1 |
| **T2 Chat timeline** | 37–59 minus images (45 = halfblock placeholder): list, markdown, code, thinking, tool cards, output pager, diffs, notices, subagents, tasks, goal, heartbeats, watches, MCP, cards, find, prompt jumps, links (OSC 8 + hints), selection/copy (OSC 52), reading state | `src/chat/timeline/` | WP-0, X2 |
| **T3 Composer** | 60–63, 65–70: editor widget on `rampant-text`, completions popup, chips, attachments via paste/paths, recall, queue, stash, foot pills & pickers, side chats, sign in | `src/chat/composer/` | WP-0, X2 |
| **T4 Dock & approvals** | 79–83: approvals, questions/forms, async questions, secrets, worker requests | `src/chat/dock/` | WP-0, X2 (T2/T3 for the pane host; agree on a `ChatPane` trait up front) |
| **T5 Terminal panes** | 84–90: Screen → Buffer, key/mouse encoding (port terminal-view keyboard/pointer tests), scrollback, selection, find, links, marks, popup shell, command popups/scripts, terminal→chat | `src/terminal/` | WP-0 (+T1 pane host) |
| **T6 Keys, palette, pickers** | 104–112: prefix & key card, palette with menu groups, window chooser/project switcher/picker, add root, open file, search text, search past sessions | `src/pickers/`, `src/palette/` | WP-0, X1 |
| **T7 Changes panel** | 91–97 (images placeholder): tree, diff modes, timeline, comments, git actions, file mode, find | `src/changes/` | WP-0, X3 |
| **T8 New agent & worktree ops** | 71–78, 98–103: launch fields/harness choice, env hint, onboarding/agent setup, open branch/PR, setup progress, fork/hand over/move, rewind, former checkouts, rebase/merge/update/remove/cleanup sheets | `src/launch/`, `src/worktree/` | T1, T3 (composer head), X1 |
| **T9 TUI test harness** | 138: `--control` socket over `TestBackend`, `scripts/demo-tui`, port `ui_scenarios` (non-browser) | `src/control/`, `scripts/` | WP-0 (start early; others add scenarios) |

Order: T1, T2, T3, T5, T6, T7, T9 in parallel once their extraction lands; T4 after the
`ChatPane` contract from T2/T3 exists; T8 after T1+T3. **Phase 1 exit** = the memory's MVP
(sidebar, new agent, chat+composer, approvals, terminal pane, diff+comments, rebase/merge,
palette/prefix keys) usable daily.

### Phase 2 — parity (parallel after phase 1)

| WP | Scope (#) | Depends |
|---|---|---|
| **P1 History, usage, archive** | 113, 114, 35 polish, 109 polish | T2, X3 |
| **P2 Settings, themes, diagnostics, support, updates** | 115–119, 123, 7 (theme from OSC 11), 4 (self-relaunch) | T1, X3 |
| **P3 Status items, notifications, attention extras** | 121, 122, 17–19, 26, 27 | T1, X3 |
| **P4 Remote** | 124–129, multi-host sidebar | T1, X4 |
| **P5 External delegates & media** | 130 (system browser), 131 decision + implementation, 133 (device panel + Simulator.app), 134 (journal list), 135 (links, `rampant open`, optional link-handler shim app), 136, 137, images via `ratatui-image` in chat/changes/viewer (45, 95), 141 icons | T2, T7, T1 |
| **P6 Behaviour test port** | Go through §18 suite by suite; every GUI test either ported (model or TUI `TestBackend`) or recorded as intentionally dropped with the checklist item | all of the above |

**Parity gate**: every row in §1–16 is ✅ in the TUI or listed as dropped in §20, and P6 is done. P6's inventory is the "Parity status" section at the top.

### Phase 3 — switch over and delete (sequential)

| WP | Scope | Depends |
|---|---|---|
| **D1 Launch & packaging** | `rampant` / `rampant open` start the TUI (replace app launch in `crates/rampant/src/open.rs`, `rampant-core::app_instance`); channel no longer from `Info.plist` (`rampant-core/src/channel.rs`); `rampant/src/launch_agent.rs` paths; `rampant-update/src/install/{mod,macos}.rs` installs binaries not `.app`; `install.sh`/`install.ps1`/`scripts/install`/`scripts/install-linux`; release = binaries tarball (`rampant`, `rampantd`, `rampant-shim`, device shims, `rampant-tui` or merged into `rampant`) + **Homebrew formula**; decide whether macOS binaries still get codesigned/notarised (recommended for Gatekeeper on downloaded tarballs; Homebrew bottles can be ad-hoc) | parity gate |
| **D2 Delete GUI** | Remove `crates/rampant-app`, `rampant-ui`, `rampant-editor`, `rampant-markup-view`, `rampant-terminal-view`; `scripts/lib/gpui-packages`, `scripts/with-gpui-packages`, `scripts/check-no-gpui` (and its callers), `default-members` split comment in `Cargo.toml` (make all members default); gpui/gpui_platform/gpui_wgpu workspace deps; `[patch.crates-io]` calloop, khronos-egl, async-task; `vendor/usvg` patch (only app/ui use usvg; **keep** alacritty_terminal & vte, used by `rampant-shim`); `gpui_macros` profile line; `raw-window-handle`, `objc2-app-kit` etc. if unused; `rust-toolchain.toml` "matches Zed's" pin → pick our own stable; `Cargo.lock` refresh; `deny.toml` entries for Zed git sources | D1 |
| **D3 CI & scripts** | `.github/workflows/ci.yml` jobs `desktop` and `desktop-linux` (GPUI libs, browser runtime) → one `tui` job or fold into checks; `release-macos.yml` (Build Rampant.app, sign, notarise, pack) → tarball + formula bump; `release-linux.yml` (app libraries, `rampant-app` in checks); `release-windows.yml` review; scripts: `assemble-bundle`, `bundle-files`, `bundle-id`, `check-bundle`, `dev-bundle`, `package`, `macos-release-build`, `sign-macos-release`, `notarize-macos-release`, `stapler`, `verify-macos-release`, `signing-identity`, `url-scheme`, `clippy-darwin`/`darwin-cc` (if only for gpui), `demo-app`, `demo_linux.py`, `demo_control.py`, `ui.py`, `ui_test.py`, `ui_git.py`, `ui_scenarios/`, `term-gui-bench`, `term_gui_bench.py`, `check-text-roles`, `agent-visible-guard` app parts, `merge-gate`/`nextest.py`/`route-check`/`rroute.toml` app routes, `release-checks`, `test-*` fixtures referencing the app; `justfile` recipes `check-app`, `dev-app`, `dev-app-bundle`, notification example bundle, release `Rampant.app`, `demo-app`; `flake.nix` GPUI build inputs | D2 |
| **D4 Docs** | `README.md`, `CHANGELOG.md` entry, `dev/ui.md`, `dev/releasing.md`, `dev/linux-install.md`, `dev/compatibility.md`, `dev/routed-checks.md`; agent skills in `crates/rampant-core/src/skill/*.md` (esp. `skill_browser.md`, `skill_device.md`, `skill_statusbar.md`, `skill_terminal.md` mention the app/panes); protocol doc comments that say "the GPUI app" (`ClientKind::App`, `Topic::Workspace` "opaque blob of UI state … for the app") | D2 (parallel with D3) |

D3 and D4 can run in parallel after D2.

## 20. Decisions to confirm (blocking specific packages)

1. **Agent browser automation (#131)** — with an external browser, `rampant browser snapshot/click/screenshot` has no page. Reply "unsupported" (simplest) or move a headless engine into rampantd. Blocks P5 and the `skill_browser.md` text.
2. **OS URL-scheme registration (#135)** — needs a bundle on macOS. Ship a tiny link-handler `.app` that runs `rampant open "$url"`, or rely on `rampant open` / copy-paste only.
3. **Notifications (#122)** — OSC 9/777 via the host terminal (no click routing, depends on terminal) vs a small notifier helper (bundle needed for UNUserNotificationCenter on macOS). Dock badge is lost either way.
4. **Image markup (#64), page notes (#132), device inspect & timeline (#134)** — dropped or deferred.
5. **Binary layout** — separate `rampant-tui` binary launched by `rampant`, or the TUI linked into `rampant` itself (`rampant` with no args). Affects D1 and install paths.
6. **Settings that only make sense for a GUI** (`ui.text_size`, `ui.inactive_pane_opacity`, `terminal.font_*`, `terminal.line_height`, `terminal.padding_color`, `ui.spinner*`) — hide, keep as no-ops, or remove from `rampant-config` in D2.

### Decided (2026-12-29)

1. Agent browser calls: move a headless browser engine into rampantd, so `rampant browser` keeps working with the page shown in the system browser.
2. `rampant://` links: no OS registration; links open with `rampant open <link>` or by pasting.
3. Notifications: terminal OSC 9/777 only.
4. Image markup, page notes, device inspect and timeline: dropped.
5. Binary layout: a separate `rampant-tui` binary that `rampant` launches.
6. GUI-only settings: removed from rampant-config in D2.
