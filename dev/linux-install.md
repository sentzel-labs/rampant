# Run a Rampant server on Linux

Rampant itself runs on macOS. A Linux machine can be a server for it: a
headless `rampantd` that runs agents and terminals, which the Rampant on
your Mac connects to over SSH, so they keep working while the Mac sleeps.
Adding a server in Rampant installs this for you over SSH; this guide is
for installing it by hand.

## Requirements

The server archives target x86-64 and arm64 Linux with glibc 2.35 or
later. Use **Git 2.36 or later** for `git worktree list --porcelain -z`.
Ubuntu 22.04 ships Git 2.34, so upgrade Git first (for example with the
Ubuntu Git maintainers' `ppa:git-core/ppa`). No compiler, desktop or
display server is needed.

All programs use libc and libgcc_s; the daemon and CLI also use libm. On
Ubuntu, install the following packages after configuring a current Git
source.

```sh
sudo apt install bash python3 git ca-certificates libgcc-s1
git --version
```

Install the CLI for each agent provider you use on the server.

## Install

Run these commands as your regular user in a directory containing the
archive and its checksum. Substitute the version and architecture you
downloaded.

```sh
archive=rampant-0.1.0-linux-x86_64-headless.tar.gz
sha256sum -c "$archive.sha256" &&
  dest=$(mktemp -d) &&
  tar -xzf "$archive" -C "$dest" &&
  cd "$dest/rampant-linux" &&
  sha256sum -c SHA256SUMS &&
  ./install --headless
```

`install.sh` does the same on Linux. The installer needs Python 3.8 or
later at `/usr/bin/python3` and Bash. `--headless` is the only kind of
installation and may be left out. The installer writes a systemd user
service, `rampantd.service` (`rampantd-CHANNEL.service` for another
channel), enables and starts it, and waits until rampantd answers. Enable
lingering (`loginctl enable-linger $USER`) so agents keep running after you
log out; the installer warns when it is off.

From a source checkout, `just install` builds the server's release
binaries first. Use `just install --no-build` to install existing binaries
from `target/release`. With
[cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3 installed,
the installation also gets `THIRD_PARTY_LICENSES`, the notices of the
crates Rampant uses.

## Locations and channels

| Stable install | Contents |
| --- | --- |
| `~/.local/lib/rampant/` | CLI, daemon, shim and license notices (`LICENSE`, `THIRD_PARTY_LICENSES`) |
| `~/.local/bin/rampant` | Link to the CLI |
| `~/.config/systemd/user/rampantd.service` | The service that runs rampantd |

Use the same options for installation, upgrades and removal. The installer
refuses to replace another file at these paths. Paths must be printable
without colons.

```sh
./install --headless --channel preview --dest "$HOME/apps" --bin-dir "$HOME/bin"
```

This installs `~/apps/rampant-preview/` and `~/bin/rampant-preview`. The
programs read the channel from the installation.

## Upgrade and remove

A server runs the release of the Mac that connects to it: Rampant on the
Mac installs its own release's server archive when the server's is older.
By hand, run `./install --headless` from the new distribution. It stages
the whole tree, exchanges it atomically where the filesystem can, and
restarts the service; agents and terminals keep running in their shims.
If the new rampantd doesn't start, the installer puts the previous version
back, unless the new one has already converted the database. See
`dev/compatibility.md` for protocol changes and recovery.

Run `./install --headless --uninstall` to remove the installation and its
service. Add `--end-agents` to also end the channel's agents and terminals.
Removal leaves config and channel data alone.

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
  target/linux-release/rampant-0.1.0-test.1-linux-x86_64-headless.tar.gz \
  target/linux-release/rampant-0.1.0-test.2-linux-x86_64-headless.tar.gz
```

Builds need cargo-about 0.9.3 on the host, which generates
`THIRD_PARTY_LICENSES` outside the container. Builds use the pinned Ubuntu
22.04 base, Rust toolchain and Cargo lockfile. The version becomes the
build ID. Archive timestamps, owners and order are fixed. Each build writes
`rampant-VERSION-linux-x86_64-headless.tar.gz` and cross-compiles
`rampant-VERSION-linux-aarch64-headless.tar.gz`, adding Rust's
`aarch64-unknown-linux-gnu` target to the toolchain. The archives, SHA-256
files and Cargo cache stay under `target/linux-release/`. Nothing is
published.

`check` needs the newer archive's `.fake-claude` test executable alongside
it; keep it out of any distribution. It runs in a fresh compiler-free Jammy
container with networking disabled: it checks ELF dependencies, installs
the older build, upgrades to the newer one with a live agent and terminal,
reads history and uninstalls.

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
`README.md`, `SHA256SUMS`, executable `scripts/install-linux` as `install`,
the license notices `scripts/bundle-files --notices` lists, and `rampant`,
`rampantd` and `rampant-shim`. The installer checks that the binaries run
with `--version` and report the same build ID. Run
`scripts/test-linux-install` on Linux for ownership and rollback tests;
`scripts/nextest -p rampant --test linux_install` exercises an installation
with a real daemon.
