# <img src="assets/rampant-icon.svg" alt="" width="48" align="top"> Rampant

> Agent session manager for Claude Code and Pi

A terminal coding agent workspace with a built-in terminal multiplexer.

Rampant is a fork of [Chasm](https://github.com/raine/chasm) by Raine Virta, the spiritual successor to [workmux](https://github.com/raine/workmux). Workmux runs CLI agents in git worktrees inside tmux. Chasm keeps that worktree workflow and moves it into a native app backed by a local daemon, trading agent TUIs for a consistent chat UI alongside your terminals and diffs. Rampant keeps Chasm's daemon and brings the UI back into your terminal: one terminal UI for every harness, its shells and its diffs.

It's built to replace tmux without breaking muscle memory. There are prefix-based shortcuts, splits, popups (YES!), and sessions that stay alive when you quit the UI or close the terminal.

## What it does

- Runs Claude Code and Pi in the same chat UI, with session rewind (including files), fork, `/side` chats, and cross-harness handoff.
- Runs shells (`alacritty_terminal` in per-process shims) alongside agent chats in tabs, splits, and popups, with each worktree keeping its own layout.
- Keyboard-first! tmux-style prefix keys, direct shortcuts, numbered sidebar jumps, and a command palette. No mouse required.
- Stores session transcripts in SQLite (including sessions from external CLIs) and starts each harness on demand, so chats stay visible and searchable without keeping idle agent processes running in memory.
- Keeps every agent and terminal running inside per-process shims under `rampantd`, so quitting the UI, closing the terminal or restarting the daemon never interrupts active work.
- Reads `.rampant.yaml` project settings and handles PR checkouts, serialized rebases, merges, cleanup, and 30-day worktree snapshots.
- Shows your projects and worktrees in a sidebar, notifies you through your terminal (OSC 9/777) when an agent finishes or needs input, and includes a diff panel (branch, commit, turn and uncommitted diffs) with inline review comments, discard, rebase, merge and push.
- Opens an agent's localhost pages in your browser, while the agent reads, clicks through and screenshots the same page in a headless browser.
- Gives each worktree an iOS Simulator of its own on a Mac, which agents drive and you see in Simulator.app.
- Runs agents and terminals on Linux servers over SSH, where they keep working while your computer sleeps.
- Isolates work and personal accounts into separate profiles, each with its own harness config directories, credentials, project roots, sidebar, and live usage meters.
- Checks sessions against the Rule of Two, for profiles that opt in with a `capabilities` block: such a profile that gives an agent untrusted input (web pages, GitHub issues), secrets and external actions (push, `gh` writes, deploys) all at once gets a notice, or no session with `agents.rule_of_two: refuse`. Declare what a profile holds with `profiles.<id>.capabilities: { untrusted_input, secrets, external_actions }`; `external_actions: false` also makes Rampant refuse the pushes it runs for that profile. This is hygiene that lowers risk, not a security boundary: an agent can still run shell commands with your machine's credentials.
- Measures outcomes of agent work per project and agent (`show-metrics`, `rampant ctl metrics [--project P] [--days N] [--json]`): merges, lead time from a worktree's first session to its merge, merges later reverted, files changed again on the base within a week, CI results and token cost. No PR or line counts.
- Scriptable like tmux via the `rampant` CLI: automate worktrees, tabs, splits, terminals, and browser previews, and let agents start workers, message each other, and watch CI.

## Install

Rampant runs on macOS (Apple silicon).

**Homebrew**

```sh
brew install sentzel-labs/rampant/rampant
```

**Shell installer**

```sh
curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash
```

The installer links `rampant` into a writable directory already on your
login shell's `PATH` (`~/.local/bin`, `~/bin`, `/opt/homebrew/bin` or
`/usr/local/bin`). With none, it offers to link it into `/usr/local/bin` with
`sudo` (`RAMPANT_NO_SUDO=1` skips that; `RAMPANT_BIN_DIR` picks the
directory). Otherwise it uses `~/.local/bin` and adds one
`export PATH=…` line to the first startup file of your shell it may change
(zsh: `.zprofile`, `.zlogin`, `.zshrc`; bash: `.bash_profile`, `.profile`,
`.bashrc`). It skips links, such as home-manager's into the Nix store. If
none of them may be changed, it prints what to run instead. It says where
it linked `rampant` and whether you need a new terminal.

Then run `rampant` in a terminal. It starts `rampantd` if needed and opens
the terminal UI (`rampant-tui`); `rampant open <dir>` opens a project in it.
Rampant installs its headless server on Linux machines you add as servers;
[dev/linux-install.md](dev/linux-install.md) covers installing one by hand.
Homebrew installs update with `brew upgrade rampant`; the others update
themselves with `rampant update`.

Release binaries aren't notarised yet. Homebrew and the shell installer
download with tools that don't mark files with macOS's quarantine, so
Gatekeeper doesn't stop them. A tarball downloaded with a browser is
quarantined: clear it with `xattr -dr com.apple.quarantine` on the extracted
directory before running it.

### Your terminal

Any modern terminal works, best with true colour. Pictures in chats draw with the
terminal's own graphics where it has them (kitty, iTerm2, sixel) and in
half blocks elsewhere. Notifications are the terminal's, by OSC 9 or 777,
as Ghostty, iTerm2, kitty and WezTerm show them: inside tmux, turn on
`allow-passthrough` so they reach the terminal outside.

## Performance

The benchmarks earlier versions of this README showed measured the desktop
app that the terminal UI replaced, so they're gone until the terminal UI has
numbers of its own. `rampantd` and the shims, which keep agents and terminals
running, are the same.

## How it compares to Orca and T3 Code

Rampant covers most of the day-to-day workflow of [Orca](https://github.com/stablyai/orca) and [T3 Code](https://github.com/pingdotgg/t3code), including git worktrees, diffs with inline comments, rewind/fork/side chats, browser previews, multi-agent orchestration, searchable history, and multi-account usage tracking.

<details>
<summary>Full feature comparison</summary>

| | Rampant | Orca | T3 Code |
| --- | --- | --- | --- |
| **Runtime** | Rust terminal UI (ratatui) + daemon | Electron + web | Electron + web |
| **Platforms** | macOS (arm64), with Linux servers over SSH | macOS, Linux, Windows, web, iOS/Android | macOS, Linux, Windows, web, iOS/Android |
| **Chat UI agents** | Claude Code, Pi | 20+ structured chat + any terminal CLI | 9 built-in + any ACP agent |
| **Persistence** | Per-process shims (agents & terminals survive quitting the UI and daemon upgrades) | Daemon + Rust PTY host (terminals survive upgrades; chats auto-resume) | Background server (survives client close; threads auto-continue on restart) |
| **Layout** | Free tabs & nested splits (agents + terminals) | Free tabs & nested splits (any pane type) | Main thread + tabbed right panel (+ terminal splits, pop-outs) |
| **Keyboard / tmux** | Tmux prefix keys, direct shortcuts, command palette, overlay popups, scripted layouts | Direct shortcuts, command palette | Direct shortcuts, command palette |
| **Worktrees & Git** | `.rampant.yaml`, PR checkout, serialized rebase/merge, 30-day snapshots | `orca.yaml`, PR checkout & stacked PRs, GitHub/GitLab/Linear/Jira views | `t3.json`, multi-host PR review & merge, Linear/Jira views |
| **Diffs & review** | Uncommitted/branch/commit/turn diffs, file viewer, inline comments | Uncommitted/branch/commit/turn diffs, Monaco editor, inline comments | Uncommitted/branch/turn/commit diffs, file editor, inline comments |
| **Session tools** | Rewind (+ files), fork, `/side` chats, handoff | Rewind (+ files), fork, `/side` chats, handoff, chat ↔ CLI, image/video markup | Rewind (+ files), fork, `/side` chats, mid-thread switch, image markup |
| **Browser preview** | Localhost pages in your browser, agent control in a headless browser | Embedded Chromium, agent control, Design Mode/annotations, extensions | Embedded/streamed browser, agent control, picker/annotations, recordings |
| **Orchestration** | `rampant` CLI, `/coordinator`, worker auto-reports, heartbeats | `orca` CLI, workers, automations, Slack/GitHub/Linear bots | Subagents, `t3` CLI, schedules, workflows |
| **History & accounts** | SQLite search (incl. external CLIs), isolated profiles, usage meters | Cross-agent history (incl. external CLIs), account switching, usage tracking | Cross-host search, multi-account, usage tracking |
| **Remote & mobile** | Linux servers over SSH (x86-64 and arm64) | SSH, remote server, cloud VMs, web, mobile | LAN/Tailscale, SSH, T3 Connect, web, mobile |

</details>

## Bro, why leave tmux??? (my tmux pain points)

- **Sessions get lost, and keeping them open eats RAM.** In tmux, an agent session is just a process sitting in a pane somewhere. You have to choose between leaving idle agents eating memory so you don't lose them, or closing panes and having to dig them back up later with each CLI's resume command or [claude-history](https://github.com/raine/claude-history). In Rampant, sessions are first-class. Transcripts live in SQLite, stay searchable and easy to reopen, and the harness CLI only runs when you actually use it.
- **Every harness has its own TUI.** Switching between Claude Code and Pi in tmux means having to deal with different terminal interfaces, shortcuts, and tooling. Rampant has them behind a consistent chat UI with shared commands, shortcuts, and skills, so switching harnesses feels like switching models rather than switching apps. Pi was partially a solution to this, but who wants to run a harness within a harness.
- **Everything beyond panes is a hack.** Tmux only gives you terminal panes, so even a [project sidebar](https://workmux.dev/guide/sidebar/) means running a separate TUI process in a split inside every single window. In Rampant, the sidebar, diff panel, search, and notifications are part of one terminal UI that a daemon keeps fed, however many windows and splits you have.

## Developing

`just dev` runs this checkout like a dev server. It builds the debug binaries into `target/debug`, starts their `rampantd` as a child of the script (no LaunchAgent, nothing installed or linked), and opens the terminal UI in the foreground. Everything the run stores (data, `config.yaml`, logs) lives in `target/dev-home`; sockets go in `target/dev-home/run`, or, when the checkout's path is too deep for a socket path, in a hashed directory under `/tmp/rampant-UID` that is removed when the run ends. Agents and terminals the run starts find `target/debug`'s `rampant` first on `PATH`.

The sources are watched. When a change builds, `rampantd` restarts as the new build (agents and terminals keep running) and the TUI restarts into it where you were. When a build fails, the last good one keeps running, and the errors go to `target/dev-home/build.log`. Quitting the TUI or pressing ⌃C stops `rampantd` and every shim, agent and terminal of the run. `just dev --headless` runs without a TUI (`just dev-tui` opens one on it), and `just dev-clean` deletes `target/dev-home`.

Only an installed `rampant` (`just install`, or `install.sh`) goes on your `PATH`.

## Credits

- [Chasm](https://github.com/raine/chasm) by Raine Virta (MIT), which Rampant is forked from.
- [ratatui](https://ratatui.rs/) and [crossterm](https://github.com/crossterm-rs/crossterm) for the terminal UI.
- [`alacritty_terminal`](https://github.com/alacritty/alacritty) and [`vte`](https://github.com/alacritty/vte) for terminal emulation.
- [Orca](https://github.com/stablyai/orca) and [t3code](https://github.com/pingdotgg/t3code) for design and architecture inspiration.
