# Version compatibility and upgrades

What each Rampant process does when it meets one from another build. An
upgrade replaces processes at different times:

- **rampant-tui**, the terminal UI, restarts itself when a newer rampantd
  refuses it, and otherwise runs the old build until the user restarts it.
- **rampantd** can restart at any time; a newer client replaces an older one.
- **rampant-shim**, one per agent run or terminal, is never replaced: it runs
  the build that started it until its run ends. After an upgrade an older
  shim routinely talks to a newer rampantd and UI.
- **rampant-device-shim**, one per device run, is never replaced either. Only
  the macOS release carries it.
- **rampant**, the CLI, is one process per command.

Wire rules are in the rustdoc of `rampant-protocol` (UI and CLI to rampantd),
`rampant-shim-protocol` (rampantd and UI to a shim) and `rampant-device-protocol`
(rampantd and UI to a device shim).

| Version | Where | Role |
| --- | --- | --- |
| Build ID | `rampant_build::BUILD_ID` | Diagnostic only; never refuses or replaces anything. |
| Build sequence | `rampant_build::BUILD_SEQ` | Orders builds: a newer client may replace an older rampantd, never the reverse. |
| rampantd protocol | `rampant_protocol::PROTOCOL` | Bumped for any change the previous version can't read. |
| Shim protocol | `rampant_shim_protocol::PROTOCOL` | Kept at 1; new messages are negotiated per connection with `Features` bits. |
| Device protocol | `rampant_device_protocol::PROTOCOL` | As the shim protocol, with `Features` bits of its own. |
| Device journal | `rampant_device_protocol::journal::FORMAT` | Kept at 1; readers pass over kinds of records they don't know. |
| Database schema | `PRAGMA user_version` | Migrations only go forward. |

## UI or CLI and rampantd

rampantd speaks one protocol and refuses a `Hello` whose range lacks it with
`Refused { Protocol { .. } }`. The client then:

| Client | Build vs rampantd | What happens |
| --- | --- | --- |
| `rampant-tui` | Same or newer | Sends `ShutdownForUpgrade`; rampantd exits leaving every shim running, and the TUI starts its own rampantd. Once per retry, so a stale rampantd beside the TUI can't loop. |
| `rampant-tui` | Older | [Restarts itself](#the-terminal-ui-restarting-itself) as the build installed at its path. Never stops a newer rampantd. |
| `rampant ctl start`, `stop`, `restart` | Same or newer | As the TUI: rampantd is asked to exit, and `start` starts this build's. |
| `rampant ctl start`, `stop`, `restart` | Older | rampantd refuses with `OlderBuild` and keeps running. |
| `rampant ctl upgrade` | Newer, any protocol | Sends `ShutdownForUpgrade` (on the welcomed connection when the protocol matches), then starts this build's rampantd. Run by `rampant update` from the new installation. |
| `rampant ctl upgrade` | Same or older | Leaves rampantd running. |
| Any other command | Any | Fails with the refusal. |

rampantd accepts `ShutdownForUpgrade` only from a build sequence at least its
own, on a welcomed connection or right after refusing its `Hello`. Plain
`Shutdown` works between builds of the same protocol. `Hello`, `Refused` and
`ShutdownForUpgrade` never change shape, so any later client can ask any
earlier rampantd to make way. A rampantd that finds a newer database schema
refuses to start. Downgrades aren't supported.

A new format of the files in `sessions/` needs a migration too, so that an
older rampantd refuses the data instead of showing it as missing or empty. The
output of ended runs is one: rampantd compresses `out.bin` to `out.bin.zst`
once the run's end is recorded and no shim holds the run's lock, so a shim
of any build only ever sees the `out.bin` it writes.

### The terminal UI restarting itself

A refused TUI can do nothing, so it starts again as the build installed at
its path (`crates/rampant-tui/src/updates/relaunch.rs`): once the binary on
disk says it is another build (`--version`), waiting up to 15 s for an
install still replacing it, the TUI restores the terminal and executes the
new binary in its place, on the same terminal with the same arguments.
`tui-relaunch.json` in the channel's data directory records the rampantd
build it restarted for: each is tried once, and a TUI refused again says so
and waits for the user. A refusal by an older rampantd, for another channel
or for `UiLocked` never restarts it. Windows can't execute in place, so
there the TUI runs the new binary on the same console and exits with it.

rampantd takes no save from a UI it refused. Drafts are rampantd's already;
what else is typed and isn't with rampantd waits in `tui-unsaved.json` beside
it (`crates/rampant-tui/src/kept.rs`), readable only by the user: answers
being written to an agent's requests, review comments on changes, and a
launch sheet's new worktree fields. The new TUI takes each up as its view
opens. Answers to private agent forms and secrets are never written to disk.

When the protocol still matches, the old TUI keeps working and is never
restarted without being asked: its status bar offers to restart into the new
version.

## rampantd or UI and a shim

On start, rampantd recovers every run: it finds each live shim by its lock and
attaches with a new epoch. New runs use the `rampant-shim` beside the running
rampantd. `rampant ctl status` shows each run's shim `build_id=`.

- Both sides ignore unknown fields and send new ones only after negotiating
  their `Features` bit, so any pairing of shim protocol 1 builds works.
- A shim refuses a `Hello` from another channel, for another run, or of a
  protocol it doesn't speak (`rampant_shim_protocol::speaks`). rampantd shows a
  run whose shim it can't attach as blocked; the child keeps running and is
  never killed to make way.
- A shim protocol 2 must ship with a rampantd and UI that still speak 1.

## rampantd or UI and a device shim

`rampant-device-shim` owns one device for one run and keeps the build that
started it, like `rampant-shim`. The same rules hold: epochs, refusals of
another channel, run or protocol, and messages negotiated by feature. What
differs:

- The device goes on without its shim, so a run outlives a shim that died.
  rampantd starts another one, of its own build, on the same run directory. It
  takes the journal up where it stopped, with the control as it was: a
  crash or an upgrade never hands an agent what the user took.
- A newer shim therefore reads a journal an older one wrote, and must keep
  reading every `FORMAT` before its own. It refuses a newer `FORMAT` and
  leaves the run alone.
- A run doesn't outlive a restart of the machine, which stops the device and
  the clock the journal counts on. The shim refuses it, and rampantd ends it
  with `run::end_dead` and starts another run.
- An action has an ID and is performed at most once. A rampantd that lost its
  connection sends it again to get the result.

## Channels and installations

Binaries on different channels never talk; `rampant_core::channel` says how a
process picks its channel. `RAMPANT_CHANNEL` comes first for every
binary, so a `rampant` or `rampant-tui` run in a rampant terminal talks to the
rampant it runs in. Then comes the `.rampant-channel` of the installed tree
the executable runs from, so every binary of an installation agrees on its
channel, then the build's default.

See [Linux installation](linux-install.md). The TUI, CLI and daemon save
their executable paths at startup because Linux follows a running
executable into the old tree during replacement.

Run `rampant ctl channel` to print the channel and both directories. Set XDG
variables for the whole login session: every shell that runs `rampant`
needs the same data home. On Linux, rampantd records its runtime directory in
the data directory's `rampantd.lock`. A client with a different runtime
environment reuses that directory when it passes the ownership, path and
channel checks and still contains a daemon or shim socket. The runtime
lock records the device and inode of the data lock so a stale path cannot
redirect a client to a different database. rampantd passes
`RAMPANT_CHANNEL_DATA_DIR` and `RAMPANT_CHANNEL_RUNTIME_DIR` to shims, terminals
and agents so their own XDG settings can differ.

| Platform | Persistent data | Runtime |
| --- | --- | --- |
| Linux | `$XDG_DATA_HOME/rampant/<channel>` | `$XDG_RUNTIME_DIR/rampant/<channel>` |
| macOS | `~/Library/Application Support/rampant/<channel>` | `/tmp/rampant-<uid>/<channel>` |

The headless browser that answers agents' `rampant browser` calls keeps
cookies and site data per project ID in `headless-browser/<project>/` of
the channel's data directory, apart from the user's own browser, where the
pages they look at open.

On Linux, unset, empty or relative `XDG_DATA_HOME` means
`~/.local/share`. Keep data outside the runtime tree. Rampant rejects unsafe
data paths instead of opening a different database. Use absolute UTF-8
paths without control characters, `..` or symlinks. A root-owned top-level
link such as `/home` is resolved for data. Existing directories must belong
to you or root. Group or world write access requires a sticky directory
such as `/tmp` with an existing protected child.

Linux falls back to `/tmp/rampant-<uid>/<channel>` when `XDG_RUNTIME_DIR`
is absent, relative, missing, unsafe or too long. The runtime root must
be an existing directory owned by your effective uid with mode `0700`.
All socket names, including rampantd's temporary socket, must fit in 107
bytes including the path. Rampant creates its own runtime directories with
mode `0700` and refuses existing ones with the wrong owner or mode.

Quit the TUI, and stop rampantd and the shims, before clearing runtime files. Removing
the sockets and other runtime state or uninstalling the binaries leaves
`rampant.sqlite`, `history.sqlite`, logs and `sessions/<id>/runs/` in the
data directory. Linux does not move or remove data from earlier builds
under `~/Library/Application Support/rampant`.

### macOS installations

- Replace an installed tree of binaries in one rename, as the updater does
  (`renamex_np(RENAME_SWAP)`).
  Never copy over a signed binary in place: macOS kills the next launch of an
  executable whose signed pages changed. Running processes keep the old
  files.
- The LaunchAgent restarts rampantd after a crash but leaves it stopped after a
  clean exit, including `ShutdownForUpgrade`. While it's loaded, clients
  start the replacement with `launchctl kickstart`, so it stays supervised.
  `rampant ctl launch-agent install` holds `rampantd.lock` while it swaps the
  job, so an open TUI of any version starts no rampantd of its own meanwhile.
- `just install`, `just signing-identity` and `just upgrade-test` document
  themselves (`--help`). `scripts/upgrade-test` upgrades from the commit
  before the latest change to `rampant_protocol::PROTOCOL` by default.
