# <picture><source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg"><img src="assets/logo-light.svg" alt="Rampant" width="224"></picture>

> Cross-harness agent session manager

A terminal coding agent workspace with a built-in terminal multiplexer.

Rampant is a fork of [Chasm](https://github.com/raine/chasm) by Raine Virta, the spiritual successor to [workmux](https://github.com/raine/workmux). Workmux runs CLI agents in git worktrees inside tmux. Chasm keeps that worktree workflow and moves it into a native app backed by a local daemon, trading agent TUIs for a consistent chat UI alongside your terminals and diffs. Rampant keeps Chasm's daemon and brings the UI back into your terminal: one terminal UI for every harness, its shells and its diffs.

It's built to replace tmux without breaking muscle memory. There are prefix-based shortcuts, splits, popups (YES!), and sessions that stay alive when you quit the UI or close the terminal.

## What it does

- Runs Claude Code, Codex, Antigravity, Pi, and OpenCode in the same chat UI, with session rewind (including files), fork, `/side` chats, and cross-harness handoff.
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
- Scriptable like tmux via the `rampant` CLI: automate worktrees, tabs, splits, terminals, and browser previews, and let agents start workers, message each other, and watch CI.

## Install

**Homebrew on macOS (Apple silicon) and Linux (x86-64)**

```sh
brew install sentzel-labs/rampant/rampant
```

**Shell installer for macOS (Apple silicon) and Linux (x86-64)**

```sh
curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash
```

**Windows (x64, preview)**

```powershell
irm https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.ps1 | iex
```

Then run `rampant` in a terminal. It starts `rampantd` if needed and opens
the terminal UI (`rampant-tui`); `rampant open <dir>` opens a project in it.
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
| **Platforms** | macOS (arm64), Linux and Windows (x64) | macOS, Linux, Windows, web, iOS/Android | macOS, Linux, Windows, web, iOS/Android |
| **Chat UI agents** | Claude Code, Codex, Antigravity, Pi, OpenCode | 20+ structured chat + any terminal CLI | 9 built-in + any ACP agent |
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
- **Every harness has its own TUI.** Switching between Claude Code, Codex, etc. in tmux means having to deal with different terminal interfaces, shortcuts, and tooling. Rampant has them behind a consistent chat UI with shared commands, shortcuts, and skills, so switching harnesses feels like switching models rather than switching apps. Pi was partially a solution to this, but who wants to run a harness within a harness.
- **Everything beyond panes is a hack.** Tmux only gives you terminal panes, so even a [project sidebar](https://workmux.dev/guide/sidebar/) means running a separate TUI process in a split inside every single window. In Rampant, the sidebar, diff panel, search, and notifications are part of one terminal UI that a daemon keeps fed, however many windows and splits you have.

## Credits

- [Chasm](https://github.com/raine/chasm) by Raine Virta (MIT), which Rampant is forked from.
- [ratatui](https://ratatui.rs/) and [crossterm](https://github.com/crossterm-rs/crossterm) for the terminal UI.
- [`alacritty_terminal`](https://github.com/alacritty/alacritty) and [`vte`](https://github.com/alacritty/vte) for terminal emulation.
- [Orca](https://github.com/stablyai/orca) and [t3code](https://github.com/pingdotgg/t3code) for design and architecture inspiration.
