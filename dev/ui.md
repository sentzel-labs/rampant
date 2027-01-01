# Working on the terminal UI

Rampant's UI is `rampant-tui` (`crates/rampant-tui`), a ratatui app on
crossterm. `rampant` with no command, `rampant tui` and `rampant open` start
it on the channel's rampantd. It is rampantd's UI client
(`ClientKind::App`): one per channel, holding the channel's UI lock. What it
shows comes from rampantd's topics; what it does goes back as actions and
fetches. The crate's `lib.rs` lists its modules.

What isn't drawing lives in crates without a UI toolkit, shared with rampantd
and the CLI: `rampant-view` (the sidebar's model and folds, the workspace's
tabs and layout actions, drafts, the changes panel's rows, history's
filters, usage figures, notification rules, the status bar and the
settings rows), `rampant-client` (the socket, topic views and leases),
`rampant-keymap`, `rampant-terminal-model` and
`rampant-text`. Put logic there when a test can check it without a
terminal.

## App, Effect and View

- **`App`** (`app.rs`) holds the state. `App::update` takes one `Event`
  (a key, a paste, a mouse event, a resize, rampantd's events, a tick) and
  returns `Effect`s; `App::flush` takes in what a batch of rampantd's
  events changed. Neither does I/O.
- **`Effect`** is everything the runtime does for the app: subscribe and
  unsubscribe topics, send an action or a fetch, copy (OSC 52), ring the
  bell, post a notification (OSC 9/777), tell rampantd what is showing and
  where the user is, run an external program with the TUI suspended, open
  a URL in the system browser, answer an agent's page request, pause and
  resume the connection for a relaunch.
- **The runtime** (`runtime.rs`) owns the `App` and the `rampant_client::Client`
  in a `Driver`, carries out the effects, and draws. `event.rs` merges the
  terminal's input and rampantd's events onto one channel; `term.rs` sets
  the terminal up and restores it, also on a panic.
- **`View`** (`views/mod.rs`) is what the main pane, a split pane or an
  overlay shows. A view names the topics it reads (`View::topics`), which
  the app holds while it is open (`sync.rs` counts holds), hears when they
  change, draws from what `Ctx` lends it, takes keys and pastes no binding
  took and the commands it handles first, and says what it wants through
  `Out`: effects for the runtime and `Ui` changes (open an overlay, close,
  focus) for the app. A new kind of view is a file and an arm in
  `views::open`.
- **Drawing** (`ui.rs`) lays out the sidebar, banners, the main area (the
  selected worktree's tab strip and split panes from the `Workspace`
  topic, `shell/`), the footer (`status/`), and over them the undo toast,
  the overlay and the prefix's card of keys.
- **Keys** (`keys.rs`): the prefix key arms the prefix and the next key
  runs a command of the keymap or leads a sequence; direct keys run theirs
  without it. What no binding takes goes to the focused pane, then to the
  TUI's own keys. Commands go to the overlay, then the main view, then
  `commands.rs` and `shell/commands.rs`. A command the TUI doesn't handle
  says so in the footer.

rampantd owns the layout and the selection: the main area follows the
`Workspace` topic, so `rampant ctl layout` and `rampant pane` changes show
at once. A session asked for but not yet placed shows by itself
(`Shell::loose`) until rampantd puts it in a pane.

### What the terminal can't show

`external/` hands it to other programs: local pages to the system browser
(`open`, `xdg-open`), the worktree's iOS Simulator to Simulator.app (macOS),
`rampant://` links pasted or passed by `rampant open <link>` through the
channel's app socket (`rampant_core::app_instance`), pictures in the
terminal's graphics (kitty, iTerm2, sixel, else half blocks) or the system's
viewer, and the clipboard. Agents' `rampant browser` calls never reach the
TUI: rampantd answers them on a headless browser (`crates/rampant-browser`).

## Changing what is on screen

- Never clear what is on screen to load it again: keep the old version until
  the new one is ready. A list or figure whose place is empty for a frame
  blinks.
- When you change how something looks or behaves, find every other place
  that shows it (sidebar line, worker row, tab, menu, palette, status
  details) and change those too, or say in the report why not.
- Take styles from `Styles` (`style.rs`), by role (`muted()`, `accent()`,
  `selected()`, `colors.fail`…), never literal `Color`s. Roles are the
  terminal's default colours, the 16 ANSI colours and modifiers, never RGB
  or 256-colour values, so the user's terminal palette styles Rampant:
  anything that must read on a light and a dark background (a selection,
  a keycap) uses a modifier such as `REVERSED` or `BOLD`, not a background
  colour. Terminal panes draw their program's own colours
  (`terminal/colors.rs`).
- Widths are cells, not characters: measure with `unicode-width`, and keep
  escape sequences out of ratatui cells (they break its width accounting).
- Keep the footer's message short; anything that needs the user stays a
  banner until dismissed (`shell/banner.rs`). Undo for a routine action
  (archive, snooze, remove) is a toast (`shell/toast.rs`).

## Notifications

The TUI posts banners through the terminal it runs in
(`notify/osc.rs`): OSC 9 or OSC 777, whichever the terminal the environment
names reads, wrapped for tmux's `allow-passthrough` inside tmux.
`RAMPANT_TUI_NOTIFY` (`osc9`, `osc777` or `off`) overrides the guess, and the
status details say which is in use. A terminal that reads neither
ignores them, and a click on one can't bring the TUI forward.

Banners are off until the user turns them on in the status details (`s` in
the sidebar), kept per channel. `notifications.banners` (`everything` or
`needs_you`) says which alerts show one, and `notifications.sound` which
ring the terminal's bell; `none` silences a kind. The rules are
`rampant_view::notify::policy`: rampantd's attention edges gather per
session for a moment, then the session's `Index` row decides; a muted
project raises nothing; a banner needs its agent out of view, and a sound
needs the terminal not to have the focus. What a banner says is
`rampant_view::notify::content`: the session's title, the project and
branch (and the profile when several are configured), and what happened.
A finish reported to the agent that prompted it raises nothing: rampantd
leaves it out of the session's attention (`crates/rampant-daemon/src/finish.rs`).

## Editors and other programs

`editor` in config.yaml opens a worktree or a file at a line
(`external/editor.rs`); without it, `VISUAL`, then `EDITOR`, then `vi`.
`editor.in` says where it runs: a terminal split, a new terminal tab, a
popup, or a program of its own. A terminal editor opens in a new terminal
tab by default. A popup suspends the TUI until the editor ends, as does
any program it runs on the terminal (`Effect::Run`), such as a pager on a
log.

## Tests

### Unit tests

Most tests build an `App` from rows (`testing.rs`), feed it events and
check its state, its effects and what it draws into ratatui's
`TestBackend`, without a rampantd. Each module keeps its own `tests.rs`.

### Against a real rampantd

`crates/rampant-tui/tests/` drives a `Driver` headless (`Driver::pump`)
against a real rampantd on a channel of its own, with the fake harnesses of
`crates/rampant-fake`: connecting and the UI lock, the chat and approvals,
the new agent flow, the changes panel, the pickers, terminals and remote
servers. Run them with the rest of the crate's tests:

```sh
scripts/nextest --locked -p rampant-tui
```

### The control socket

`rampant-tui --control SOCKET` serves a dev control socket
(`control/mod.rs`): a JSON object a line each way, by which agents and
tests read the frame as text and press keys. `--headless` draws into a
`TestBackend` instead of the terminal (120×40 unless `--size WxH`), so no
tty is needed. The requests are `screen` (the rows as text, the cursor,
and with `styles` each row's runs of one style), `keys` (`"C-f ?"`),
`type`, `paste`, `resize` (headless only), `wait` (until text appears or
disappears, or the screen is still for a while) and `state` (the
connection, focus, the sidebar's selection, the open view and overlay,
the prefix, the footer's message, the size). The socket is served on the
loop, between events.

`scripts/demo-tui` builds the binaries and runs `rampant-tui --control
--headless` on a throwaway channel: its own `HOME` under
`/tmp/rampant-tui.XXXXXX`, a git project `alpha` with a worktree on
`feature/login`, and two fake Claude Code agents, one that answered a
prompt. It prints `demo-tui: socket PATH` once connected, writes the
fixture to `DIR/demo.env`, and with `-- COMMAND` runs the command with
`RAMPANT_TUI_SOCKET` and `RAMPANT_TUI_DEMO` set, then tears everything
down. `scripts/tui_control.py` is a client of the socket:

```sh
scripts/demo-tui -- sh -c 'python3 scripts/tui_control.py "$RAMPANT_TUI_SOCKET" "{\"op\":\"state\"}"'
```

### Scenarios

`python3 scripts/tui_test.py` runs every scenario in `scripts/tui_scenarios/`
against a fresh `demo-tui` (`--no-build` reuses the binaries, `--size WxH`
sets the screen; name scenarios to run only those). A failed step prints
the screen as it was.

| Scenario | What it checks |
| --- | --- |
| `changes` | The changes panel opens beside the main area and maximises; an edit in the worktree shows in its tree and diff; a comment on a line goes to the worktree's agent. |
| `chat` | An agent's transcript shows its earlier reply; a prompt from the composer gets its answer; an approval is answered from the dock with the prefix's approve key. |
| `connects` | The TUI connects, lists the seeded project and agents, and opening an agent shows it. |
| `history` | An agent archived from the palette leaves the sidebar; the archived sessions' list reads and restores it; History and the usage page open and close. |
| `launch` | The prefix's `a n` opens a new agent tab with the launch sheet; a prompt there makes a worktree named from it, and its agent takes the tab. |
| `links` | A pasted `rampant://` link opens its agent; the sidebar's `o` asks for one; another installation's link says so; `toggle-browser` says when there is no page. |
| `navigation` | Back and forward retrace the agents shown. |
| `prefix_card` | The prefix arms, `?` opens the card of every key, Escape closes it. |
| `settings` | The settings page writes a setting through rampantd; Tab moves between its sections. |
| `status_details` | The footer is the status bar; `s` opens its details, where banners turn on; `p` peeks at an agent and `w` lists processes. |

A scenario is `scripts/tui_scenarios/NAME.py` with `run(tui)`, using the
socket's requests (`tui.screen()`, `tui.keys(...)`, `tui.type(...)`,
`tui.paste(...)`, `tui.wait(appears=..., disappears=...)`, `tui.state()`),
`tui.seed` (the fixture's `demo.env`), `with tui.step(label):` and
`tui.check(ok, message)`. No registration is needed. Keep step names and
messages free of private data.

```python
def run(tui):
    with tui.step("open the palette"):
        tui.keys("C-f", ":")
        tui.wait(appears="Commands")
```

To look at a change by hand, run `scripts/demo-tui` in one terminal and
drive it with `scripts/tui_control.py` from another, or start
`rampant-tui` on a dev channel in a real terminal.
