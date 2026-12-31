set positional-arguments
set shell := ["bash", "-euo", "pipefail", "-c"]

# List available commands
default:
    @just --list

# Serve the documentation locally
docs:
    bun install --cwd docs --frozen-lockfile
    bun run --cwd docs dev

# Formatting is left to the pre-commit hook.
# Lint the default members and test the packages this checkout changes
check:
    @scripts/route-check run check

# Lint the default members and run all of their tests
check-all:
    @scripts/route-check run check-all

# Lint and test only the given packages, reusing `just check`'s builds
check-pkg +packages:
    @scripts/route-check run check-pkg -- "$@"

# Run CI's Linux checks here, without routing, and fail if they leave
# uncommitted changes
check-ci:
    #!/usr/bin/env bash
    set -euo pipefail
    RROUTE=0 checkle run ci
    if ! git diff --quiet || ! git diff --cached --quiet; then
        echo "check-ci: the checks changed tracked files:" >&2
        git diff --stat >&2
        exit 1
    fi

# Install rampant's pinned check tools on the Linux worker
install-worker-tools:
    @scripts/install-worker-tools

# Run cheap read-only checks in parallel
check-fast-readonly:
    @checkle run fast-readonly

# Run clippy and fail on any warnings
clippy:
    @checkle run clippy

# Run the tests of the packages this checkout changes against main
test:
    @checkle run test

# Generate THIRD_PARTY_LICENSES with cargo-about into target/, as the
# releases do (see `scripts/third-party-licenses --help`)
third-party-licenses *args:
    scripts/third-party-licenses "$@"

# Install or upgrade rampant's binaries in ~/.local/lib, with a CLI link in
# ~/.local/bin (see scripts/install --help)
install *args:
    scripts/install "$@"

# Keep a dev install (`rampant-dev`) up to date as you edit: rebuilds and
# reinstalls on every change, and its TUI restarts into each new build
# (see scripts/dev --help)
dev *args:
    scripts/dev "$@"

# Remove the installation and its links, keeping channel data
uninstall *args:
    scripts/install --uninstall "$@"

# Commit and tag release X.Y.Z once CI has passed: set the version and date
# the changelog; builds nothing and pushes nothing (see dev/releasing.md)
release version:
    scripts/release "$1"

# After `just release`, before pushing the tag: build the macOS binaries
# tarball on this Mac (signed and notarized when the Developer ID is there),
# upload it and name it in the tag, so the release needs no macOS runner
release-macos-build tag *args:
    scripts/macos-release-build prepare "$@"

# Upgrade live sessions from the previous rampantd protocol's binaries to this
# checkout's on a throwaway channel and check they survive and reattach
upgrade-test *args:
    scripts/upgrade-test "$@"

# Update a packaged 0.2.0 installation to 0.2.1 from a local signed feed, on a
# throwaway channel, and check rampantd and live runs
update-test *args:
    scripts/update-test "$@"

# Benchmark rampant on a scaled fixture: `just bench run`, then `compare` or
# `report` its JSON (see `scripts/bench --help`)
bench *args:
    scripts/bench "$@"

# Time a one-letter History browse over a heavy user's index; its wall-clock
# budget is kept out of `just check`, where parallel load skews it
bench-history:
    scripts/nextest --target-dir target/test -p rampant-history --lib \
      --locked --run-ignored ignored-only --no-capture -E 'test(a_one_letter_browse_answers_within_50_ms)'

# Soak rampant on a throwaway channel: fake agents, floods, kill -9 of rampantd
# and shims, restarts, with invariant checks (see `scripts/soak --help`)
soak *args:
    scripts/soak "$@"

# Lint the GitHub workflows, their scripts with shellcheck
# (.github/actionlint.yaml holds the ignored findings)
actionlint:
    actionlint

# Lint the shell scripts and hooks
shellcheck:
    #!/usr/bin/env bash
    set -euo pipefail
    files=(install.sh)
    shebang='^#!/.*[[:space:]/](ba|da|k)?sh([[:space:]]|$)'
    list="$(mktemp)"
    trap 'rm -f "$list"' EXIT
    find scripts hooks -name __pycache__ -prune -o -type f -print0 | LC_ALL=C sort -z >|"$list"
    while IFS= read -r -d '' f; do
      if [[ "$f" == *.sh ]]; then
        files+=("$f")
      else
        IFS= read -r first <"$f" || true
        if [[ "$first" =~ $shebang ]]; then
          files+=("$f")
        fi
      fi
    done <"$list"
    shellcheck -x "${files[@]}"

# Configure Git to use the repository hooks
install-hooks:
    scripts/install-git-hook-shims

# checkle 0.1.2 and later stop a group's other checks when one fails,
# which `just check` relies on to fail fast.
# Install local tools used by quality gates
install-quality-tools:
    cargo install checkle cargo-machete cargo-nextest
