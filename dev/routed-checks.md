# Routed checks

`just check`, `just check-all` and `just check-pkg` use
the installed `rroute` client. On macOS, direct calls of `scripts/nextest`,
`scripts/clippy` and `scripts/clippy-darwin` route too, from any directory
of their checkout, with the same arguments, output and exit code. So do
`just clippy` and `just test`, which call them. On Linux, in CI and inside a
route they run in place. The routes live in `rroute.toml`.

With a worker configured, no check falls back to the Mac:

| What happens | Checks and tests | Merge gate |
| --- | --- | --- |
| The worker is busy | Waits, saying so, for up to 30 minutes (`RAMPANT_ROUTE_WAIT_S`, in seconds), then fails | The same |
| The connection breaks | Runs again there, twice at most, then fails | The same |
| The worker is off or runs Windows (changed SSH host key) | Fails with `NOT CHECKED` and the reason | Skips the checks and merges |
| Sync, SSH or setup error, missing pinned tools (exit 78), checkout outside the mirror root | Fails with the reason | Blocks the merge |
| A check fails | Its exit code | Blocks the merge |

A run without a result exits 125. nextest's exit 4 (no tests ran) is passed
on: macOS-only tests don't exist on the worker. `RROUTE=0` runs a check on
this machine; agents set it only when the user asks. `RROUTE=1` requires a
worker.

The worker is `RROUTE_HOST`, or the `cachy-remote` SSH alias, and
`RROUTE_WAKE_RELAY` or the `wake-relay` alias wakes it. Set either variable to
an empty value to disable its default. Without a worker, as on other people's
machines and in CI, checks run locally. A machine whose rroute has reached a
worker before (`~/.cache/rroute-client`) but finds no alias, or that has the
alias but no `rroute` client, is broken: checks fail there and say what is
missing.

Some work stays on the Mac because it edits the checkout, and compiles there:
`scripts/clippy --fix`, and tests with `RAMPANT_BLESS` set, even to an empty
value. To rewrite golden files on the worker instead, run
`scripts/bless PACKAGE...`, which copies the packages' `tests/` directories
back. Clippy ignores `RAMPANT_BLESS`.

Run doctests with
`scripts/route-check exec --exclude history -- cargo test --doc -p PACKAGE`.
`just check-ci` never routes: it is CI's own entry point. Neither do
builds of binaries the Mac needs, such as `just install` and the benchmark, soak, upgrade and update tests.

Every gate also type-checks the workspace for Windows on the worker. To run
that alone:
`scripts/route-check exec --exclude history -- scripts/check-windows --locked`.

Commands from one checkout take turns on the worker, so clippy waits while
that checkout's tests run there.

### The merge gate

A branch that changes only Markdown outside `crates/` and `vendor/` (Rust
embeds Markdown there) needs no checks. Any other runs the checkle group
`check`, as `just check`.

The gate clears `RAMPANT_BLESS` so checks always compare fixtures. When a branch
needs checks, it probes the worker and, if that fails to connect, calls
`rroute machine wake` once and waits up to one minute. Without a configured
worker, or after `rroute disable`, it runs the checks locally. Other checks
still need `RROUTE=0` for that.

If the worker can't be reached, the gate says why, skips the checks and lets
the merge through. CI checks `main` when it is pushed.

rampant stops a hook after `worktree.hook_timeout` (10 minutes by default),
waiting included, and doesn't merge then.

Checkle logs are written to `target/check-logs/` in the client checkout,
including on remote check failures.

## Terminal UI scenarios

`python3 scripts/tui_test.py` runs the terminal UI's scenarios on this
machine, each against a headless `rampant-tui` on a throwaway channel
(`scripts/demo-tui`). It doesn't route: the TUI draws into ratatui's
`TestBackend`, so it needs no display or GPU on either machine. Run it on
the worker with
`scripts/route-check exec --exclude history -- python3 scripts/tui_test.py`.
See [the terminal UI](ui.md#scenarios) for the scenarios and how to add one.

## Temporary checkouts

The worker mirrors a checkout at its absolute path. For a merge preview or
other throwaway checkout, start in a checkout that already routes to Linux
and create a sibling under the same parent.

```sh
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d "$(dirname "$root")/rampant-check.XXXXXXXX")
git worktree add --detach "$scratch" HEAD
```

Apply the changes you want to test in that worktree. When the result must
come from Linux, use `(cd "$scratch" && RROUTE=1 just check)` so a routing
failure is visible. After saving any results and discarding any temporary
edits, remove the worktree with `git worktree remove "$scratch"`.

The same placement rule applies to a temporary clone. A plain `mktemp -d`
usually puts it outside the worker's mirror root, where checks fail.
Ordinary test fixtures and logs can still
use the system temporary directory.

## Linux worker setup

Install client and worker builds from the same rroute revision, including
named routes and their replay policy. Follow rroute's machine setup
instructions for the mirror root, SSH, mbx and its Cargo shim, slots, cache,
and optional idle timer. Worker setup needs Rustup and a C toolchain.
Install Bash, Python 3.11 or newer, jq, just, curl, clang, llvm-ar and
[Bun](https://bun.sh) 1.5 or newer on the worker, and link `bun` from
`~/.local/bin`, which routed commands have on PATH.
Install fd and fzf to exercise the file-picker tests.

Run these commands from the client checkout after configuring the worker.

```sh
scripts/route-check machine status
RROUTE=1 scripts/route-check exec --exclude history -- scripts/install-worker-tools
RROUTE=1 just check
```

`just install-worker-tools` runs the same provisioner from a Rampant checkout
on the worker. It installs the Rust version in `rust-toolchain.toml` with
Clippy, rustfmt and the Darwin target. It installs the pinned checkle,
cargo-nextest, cargo-machete, workmux and shellcheck in
`~/.local/share/rampant/check-tools/`. Each set of pins has its own directory.
Routed checks select that directory while keeping the worker's mbx Cargo
shim first. Rerun provisioning when the Rampant tool pins change.

Before handing an existing legacy mirror path to rroute, stop legacy
checks for the checkout and verify that the mirror and its registry entry
belong to Rampant. Clean its mbx state and retire both the legacy mirror and
its registry entry before the first rroute run at that path. Use the
rroute idle timer once legacy checks have drained and the legacy timer
has been disabled.
