# Install Rampant on Linux

## Requirements

The experimental archive targets x86-64 Linux with glibc 2.35 or later. The
headless server archive also comes for arm64.
Use **Git 2.36 or later** for `git worktree list --porcelain -z`. Ubuntu
22.04 ships Git 2.34, so upgrade Git first (for example with the Ubuntu
Git maintainers' `ppa:git-core/ppa`). No compiler is needed.

Rampant runs in a terminal: no desktop, display server or graphics driver
is needed. A terminal that understands OSC 9 or
OSC 777 also shows Rampant's notifications.

All programs use libc and libgcc_s. The daemon, CLI and TUI also use libm.
On Ubuntu, install the following packages after configuring a current Git
source.

```sh
sudo apt install bash python3 git ca-certificates libgcc-s1
git --version
```

Web pages open in your own browser, through `xdg-open` when it is installed.

Install the CLI for each agent provider you use. The optional file picker
requires `fd` or `fdfind` and an `fzf` with `--freeze-right`. Its
`--zoxide` mode also needs `zoxide`.

## Install

Run these commands as your regular user in a directory containing the
archive and its checksum. Substitute the version you downloaded.

```sh
archive=rampant-0.1.0-test.2-linux-x86_64.tar.gz
sha256sum -c "$archive.sha256" &&
  dest=$(mktemp -d) &&
  tar -xzf "$archive" -C "$dest" &&
  cd "$dest/rampant-linux" &&
  sha256sum -c SHA256SUMS &&
  ./install
```

The installer needs Python 3.8 or later at `/usr/bin/python3` and Bash.
Add `~/.local/bin` to your shell's PATH if needed, then run `rampant` in a
terminal to open it, and `rampant ctl channel` to see the channel and its
paths.

From a source checkout, `just install` builds the release binaries first.
Use `just install --no-build` to install existing binaries from
`target/release`.
With [cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3
installed, the installation also gets `THIRD_PARTY_LICENSES`, the notices of
the crates Rampant uses. Without it, the installer warns and leaves that file
out.

## Locations and channels

| Stable install | Contents |
| --- | --- |
| `~/.local/lib/rampant/` | CLI, TUI, daemon, shim, file picker and license notices (`LICENSE`, `THIRD_PARTY_LICENSES`) |
| `~/.local/bin/rampant` | Link to the CLI |

Use the same options for installation, upgrades and removal.
The installer refuses to replace another file at these paths.

Installations made with the desktop app also linked a desktop entry and
icons into `$XDG_DATA_HOME` (by default `~/.local/share`). Upgrading or
removing them, with the data home they were installed with, removes the app,
its entry and icons, and refreshes an existing desktop entry cache and icon
theme cache with `update-desktop-database` and `gtk-update-icon-cache`.
Keep the application directory separate from other installs. Paths must
be printable without colons, and the installation path cannot contain `=`.

```sh
./install --channel preview --dest "$HOME/apps" --bin-dir "$HOME/bin"
```

This installs `~/apps/rampant-preview/` and `~/bin/rampant-preview`. The
programs read the channel from the installation. `RAMPANT_CHANNEL` overrides
it for the CLI and rampantd.

## Daemon and sessions

`rampant` starts a detached rampantd on demand. From a shell, use
`rampant ctl start`, `rampant ctl status`, `rampant ctl stop` and `rampant ctl restart`.
A lock allows one daemon per channel. Quitting Rampant leaves rampantd
running. There is no systemd service or automatic crash restart. Start
rampantd again to reconnect to surviving agents and terminals. Their shims
run independently of rampantd. Logging out can end those processes and a
reboot always does. Saved session history stays on disk.

The first launcher determines rampantd's environment. Installed launches
append missing `~/.local/bin` and `~/.cargo/bin` directories to PATH.
For agents available only after shell initialization, run `rampant ctl restart`
from that shell. Managed children get the installation directory first
on PATH so they can find `rampant` and `rampant-file-picker`. Terminals use
the account's login shell unless you set `terminal.shell` in the config.

## Upgrade and remove

Run `./install` from the new distribution. It stages the whole tree and
exchanges directories atomically on filesystems that support it. Elsewhere
two renames leave a brief gap during which launches can fail. The installer
restores the previous directory if the second rename fails. If a launch
overlaps the exchange and reports that the installation changed, retry it.

Run `rampant ctl restart` to switch an already running daemon immediately,
and reopen Rampant. `rampant update` downloads and installs a newer release
in place. See `dev/compatibility.md` in
the source checkout for protocol changes and recovery.

Before uninstalling, quit Rampant, end any runs you no longer need and
run `rampant ctl stop`. Run `./install --uninstall` from the distribution
or `just uninstall` from source. Removal leaves processes, config and
channel data alone. Reinstall before launching new runs.

## Building and checking archives from source

On an x86-64 Linux host with rootless Podman and rustup, install the
toolchain in `rust-toolchain.toml` with the minimal profile. From a clean
checkout, give each build a unique version and increasing numeric build
sequence (for example, commit time in Unix seconds). To exercise a
same-protocol upgrade, build one revision twice.

```sh
scripts/release-linux build 0.1.0-test.1 1797198914
scripts/release-linux build 0.1.0-test.2 1797198915
scripts/release-linux check \
  target/linux-release/rampant-0.1.0-test.1-linux-x86_64.tar.gz \
  target/linux-release/rampant-0.1.0-test.2-linux-x86_64.tar.gz
```

Builds need cargo-about 0.9.3 on the host, which generates
`THIRD_PARTY_LICENSES` outside the container.
Builds use the pinned Ubuntu 22.04 base, Rust toolchain and Cargo lockfile.
The version becomes the build ID. Archive timestamps, owners and order are
fixed. System packages receive updates, so separate builds need not be
byte-identical. Each build writes the archive and a headless
server archive, `rampant-VERSION-linux-x86_64-headless.tar.gz`, from the same
binaries. It also cross-compiles the arm64 server archive,
`rampant-VERSION-linux-aarch64-headless.tar.gz`, adding Rust's
`aarch64-unknown-linux-gnu` target to the toolchain. The archives, SHA-256
files and Cargo cache stay under `target/linux-release/`. Nothing is
published.

Check trusted local archives with the newer archive's `.fake-claude`
test executable alongside it. Keep this fixture out of the distribution.
The check uses a fresh compiler-free Jammy container with networking
disabled. It checks ELF dependencies, installs the newer build, upgrades to
it from the older one with a live agent and terminal, reads history and
uninstalls. The older archive may be one with the desktop app; upgrading
from it removes the app. This is separate from the merge gate.

Check the arm64 server archive on an arm64 Linux machine with Podman:

```sh
scripts/release-linux check-arm64 0.1.0-test.2 \
  target/linux-release/rampant-0.1.0-test.2-linux-aarch64-headless.tar.gz
```

It installs the archive in an arm64 Ubuntu 22.04 container with networking
disabled, starts rampantd, talks to it through `rampant bridge` and runs a
terminal. An x86-64 machine can run it once `qemu-aarch64-static` is
registered in `binfmt_misc` with the `F` flag.

The archive contains one `rampant-linux/` directory with this guide as
`README.md`, `SHA256SUMS` and executable `scripts/install-linux` as `install`,
the license notices `scripts/bundle-files --notices` lists (`LICENSE` and the
`THIRD_PARTY_LICENSES` that `scripts/third-party-licenses` generates), and the
executable files listed by `scripts/bundle-files target/release` using their
basenames. The installer checks that the binaries run with `--version` and
report the same build ID, and checks the picker's Bash syntax.
Run `scripts/test-linux-install` on Linux for ownership and rollback tests.
`scripts/nextest -p rampant --test linux_install` exercises an installation
with a real daemon, a terminal and a fake agent.
