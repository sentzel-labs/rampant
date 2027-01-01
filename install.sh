#!/usr/bin/env bash
#
# rampant installer
# Usage: curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash
#
# Installs the latest rampant release, its binaries, into ~/.local/lib/rampant
# on Apple silicon Macs, with the CLI linked as `rampant` on your PATH;
# `rampant` then opens the terminal UI. An installed rampant updates itself;
# run on an existing installation, this updates it. On a Linux server
# (x86-64 or arm64) it installs the headless server, rampantd and its
# systemd user service, which a Mac's rampant connects to over SSH.
#
# curl marks no download for quarantine, so macOS's Gatekeeper lets the
# binaries, which are signed ad hoc, run. A release archive downloaded with a
# browser is quarantined: install it with this script or Homebrew
# (brew install sentzel-labs/rampant/rampant) instead, or clear the mark
# with `xattr -dr com.apple.quarantine` on the extracted directory.
#
# Environment variables: see usage below.
#
# Run it, don't source it: bash install.sh, or curl ... | bash.

set -euo pipefail

# The releases to install from; scripts/test-install-sh points it at a local
# feed.
RELEASES="${RAMPANT_RELEASES_URL:-https://github.com/sentzel-labs/rampant/releases}"

if [[ -t 1 ]]; then
  RED='\033[0;31m' GREEN='\033[0;32m' YELLOW='\033[1;33m' BLUE='\033[0;34m' NC='\033[0m'
else
  RED='' GREEN='' YELLOW='' BLUE='' NC=''
fi

log_info() { printf '%b==>%b %s\n' "$BLUE" "$NC" "$1"; }
log_success() { printf '%b==>%b %s\n' "$GREEN" "$NC" "$1"; }
log_warning() { printf '%b==>%b %s\n' "$YELLOW" "$NC" "$1"; }
die() {
  printf '%bError:%b %s\n' "$RED" "$NC" "$1" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Usage: curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash

Installs the latest rampant release into ~/.local/lib/rampant on Apple
silicon Macs, with the CLI linked as `rampant` on your PATH. Run `rampant` in
a terminal to open it. On an existing installation it updates rampant
instead. Homebrew installs it too: brew install sentzel-labs/rampant/rampant

On a Linux server (x86-64 or arm64) it installs the headless server for a
Mac to connect to over SSH: rampant, rampantd and a systemd user service.

Environment variables:
  RAMPANT_VERSION       Install this version (0.1.0) rather than the latest
  RAMPANT_CHANNEL       Channel name on Linux (default stable)
  RAMPANT_INSTALL_DIR   The parent of rampant/ (default ~/.local/lib)
  RAMPANT_BIN_DIR       Where the rampant CLI is linked. By default, on macOS,
                        a writable directory already on your login shell's
                        PATH (~/.local/bin, ~/bin, /opt/homebrew/bin,
                        /usr/local/bin), else /usr/local/bin with sudo if
                        you agree, else ~/.local/bin; on Linux ~/.local/bin.
                        Outside PATH, an export line goes in your shell's
                        startup file.
  RAMPANT_NO_SUDO=1     Don't offer to link with sudo
USAGE
}

# Prints the release platform name, or explains why there is none.
detect_platform() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin)
      # A shell under Rosetta reports x86_64 on Apple silicon.
      if [[ "$arch" == arm64 ]] || [[ "$(sysctl -n hw.optional.arm64 2>/dev/null)" == 1 ]]; then
        echo macos-aarch64
        return
      fi
      die "rampant runs on Apple silicon Macs only; this Mac is $arch."
      ;;
    Linux)
      case "$arch" in
        x86_64 | amd64)
          echo linux-x86_64
          return
          ;;
        aarch64 | arm64)
          echo linux-aarch64
          return
          ;;
      esac
      die "rampant's Linux server release is for x86-64 and arm64 only; this machine is $arch."
      ;;
  esac
  die "rampant runs on macOS (Apple silicon), and its server on Linux, not $os."
}

download() {
  curl -fsSL --retry 3 --retry-connrefused --connect-timeout 10 -o "$2" "$1" ||
    die "cannot download $1"
}

# Downloads the platform's archive into the current directory and checks it
# against its .sha256.
fetch() {
  local archive=$1 url
  if [[ -n "$version" ]]; then
    url="$RELEASES/download/v$version"
  else
    url="$RELEASES/latest/download"
  fi
  log_info "Downloading $archive ${version:+(v$version)}"
  download "$url/$archive" "$archive"
  download "$url/$archive.sha256" "$archive.sha256"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c "$archive.sha256" >/dev/null
  else
    shasum -a 256 -c "$archive.sha256" >/dev/null
  fi || die "the checksum of $archive doesn't match; try again"
  log_success "Checksum verified"
}

# Links the CLI as $bin_dir/rampant (with sudo when $sudo_link), replacing
# an earlier link but not a file.
link_cli() {
  local target=$1 link="$bin_dir/rampant"
  if [[ -e "$link" || -L "$link" ]] && [[ ! -L "$link" ]]; then
    log_warning "$link exists and isn't a link; leaving it"
    return
  fi
  if $sudo_link; then
    sudo_link "$link" "$target" || log_warning "couldn't link $link; run sudo ln -sfn $target $link"
  else
    mkdir -p "$bin_dir"
    ln -sfn "$target" "$link"
  fi
}

# Sets bin_dir, and sudo_link, to where the CLI goes: RAMPANT_BIN_DIR, else
# a writable directory on the login shell's PATH, else /usr/local/bin with
# sudo if you agree, else ~/.local/bin.
choose_bin_dir() {
  local picked
  if [[ -n "${RAMPANT_BIN_DIR:-}" ]]; then
    bin_dir=$RAMPANT_BIN_DIR
    return
  fi
  picked="$(pick_bin_dir)"
  if [[ -n "$picked" ]]; then
    bin_dir=$picked
  elif want_sudo_link; then
    bin_dir=/usr/local/bin sudo_link=true
  else
    bin_dir="$HOME/.local/bin"
  fi
}

# >>> ensure-path (install.sh has a copy; scripts/test-install-sh checks they match)
# The account's login shell; $SHELL can be another shell (nix develop, sudo).
login_shell() {
  local sh="${RAMPANT_LOGIN_SHELL:-}"
  if [[ -n "$sh" ]]; then :
  elif command -v dscl >/dev/null 2>&1; then
    sh="$(dscl . -read "/Users/$(id -un)" UserShell 2>/dev/null | awk '{print $2}')"
  elif command -v getent >/dev/null 2>&1; then
    sh="$(getent passwd "$(id -un)" | cut -d: -f7)"
  fi
  [[ -n "$sh" && -x "$sh" ]] || sh="${SHELL:-}"
  printf %s "$sh"
}

# The login shell's PATH, or this one's when $SHELL isn't installed.
login_path() {
  local path
  local lsh; lsh="$(login_shell)"
  # shellcheck disable=SC2016 # the login shell expands it
  if [[ -n "$lsh" ]] && command -v "$lsh" >/dev/null 2>&1 &&
    path="$(env -i HOME="$HOME" USER="${USER:-}" LOGNAME="${LOGNAME:-${USER:-}}" SHELL="$lsh" TERM="${TERM:-dumb}" "$lsh" -lc 'printf %s "$PATH"' </dev/null 2>/dev/null)"; then
    printf '%s' "$path"
  else
    printf '%s' "$PATH"
  fi
}

# Whether directory $2 is on PATH-like list $1.
on_path_list() {
  [[ ":$1:" == *":$2:"* || ":$1:" == *":$2/:"* ]]
}

# Prints the first of ~/.local/bin, ~/bin, /opt/homebrew/bin and
# /usr/local/bin that is on the login shell's PATH and writable (a missing
# one under $HOME will do if its parent is), or nothing. Tests set
# RAMPANT_SYSTEM_BIN_DIRS in place of the last two.
pick_bin_dir() {
  local path dir
  path="$(login_path)"
  # shellcheck disable=SC2086 # a space-separated list
  for dir in "$HOME/.local/bin" "$HOME/bin" ${RAMPANT_SYSTEM_BIN_DIRS-/opt/homebrew/bin /usr/local/bin}; do
    on_path_list "$path" "$dir" || continue
    if [[ -d "$dir" && -w "$dir" ]] ||
      [[ ! -e "$dir" && ! -L "$dir" && "$dir" == "$HOME"/* && -w "$(dirname "$dir")" ]]; then
      printf '%s\n' "$dir"
      return
    fi
  done
}

# Whether to link into /usr/local/bin with sudo: asks, default yes, when
# there is a terminal and sudo, unless RAMPANT_NO_SUDO=1.
want_sudo_link() {
  local answer
  [[ "${RAMPANT_NO_SUDO:-}" != 1 && -t 1 ]] && command -v sudo >/dev/null 2>&1 &&
    (: </dev/tty) 2>/dev/null || return 1
  read -r -p "Link rampant into /usr/local/bin (needs sudo)? [Y/n] " answer </dev/tty || return 1
  [[ -z "$answer" || "$answer" == [yY]* ]]
}

# Links $2 as $1 with sudo, creating its directory.
sudo_link() {
  sudo mkdir -p "$(dirname "$1")" && sudo ln -sfn "$2" "$1"
}

# Makes sure login shells find $1, where rampant ($2, the installed CLI) is
# linked, and says so in one line: appends one export line to the first of
# the shell's startup files (zsh: .zprofile, .zlogin, .zshrc; bash:
# .bash_profile, .profile, .bashrc; else .profile) that is a regular file it
# may write, or absent, skipping links such as home-manager's into the Nix
# store; never twice. With none, it says what to run instead.
ensure_on_path() {
  local dir=$1 cli=${2:-} shell file line target=""
  shell="$(basename "$(login_shell)")"; [[ -n "$shell" ]] || shell="sh"
  local files=()
  case "$shell" in
    zsh) files=("${ZDOTDIR:-$HOME}/.zprofile" "${ZDOTDIR:-$HOME}/.zlogin" "${ZDOTDIR:-$HOME}/.zshrc") ;;
    bash) files=("$HOME/.bash_profile" "$HOME/.profile" "$HOME/.bashrc") ;;
    *) files=("$HOME/.profile") ;;
  esac
  if [[ "$dir" == "$HOME/.local/bin" ]]; then
    # shellcheck disable=SC2016
    line='export PATH="$HOME/.local/bin:$PATH"'
  else
    line="export PATH=\"$dir:\$PATH\""
  fi
  if on_path_list "$(login_path)" "$dir"; then
    echo "rampant is linked in $dir, on your PATH"
    return
  fi
  for file in "${files[@]}"; do
    # Added already: a new terminal has it.
    [[ -f "$file" ]] && grep -qxF "$line" "$file" && return
  done
  for file in "${files[@]}"; do
    if [[ -L "$file" ]]; then continue; fi
    if [[ -f "$file" && -w "$file" ]] || [[ ! -e "$file" && -w "$(dirname "$file")" ]]; then
      target=$file
      break
    fi
  done
  if [[ -z "$target" ]]; then
    echo "rampant is linked in $dir, which isn't on your PATH, and no startup file (${files[*]}) may be changed; run sudo ln -sfn ${cli:-$dir/rampant} /usr/local/bin/rampant, or with home-manager set home.sessionPath = [ \"$dir\" ];"
    return
  fi
  printf '\n# Added by the rampant installer\n%s\n' "$line" >>"$target"
  echo "rampant is linked in $dir: added $line to $target; open a new terminal to use it"
}
# <<< ensure-path

path_hint() {
  local found
  if $sudo_link; then
    echo "rampant is linked in $bin_dir, on the default PATH; open a new terminal if rampant isn't found"
  else
    ensure_on_path "$bin_dir" "$1"
  fi
  found="$(command -v rampant 2>/dev/null || true)"
  if [[ -n "$found" && "$found" != "$bin_dir/rampant" ]]; then
    log_warning "rampant on your PATH is $found, not $bin_dir/rampant"
  fi
}

# $1 as a JSON string.
json_string() {
  local text=${1//\\/\\\\}
  printf '"%s"' "${text//\"/\\\"}"
}

install_macos() {
  local dest="${RAMPANT_INSTALL_DIR:-$HOME/.local/lib}" tree cli recorded=""
  mkdir -p "$dest"
  dest="$(cd "$dest" && pwd -P)"
  tree="$dest/rampant"
  cli="$tree/rampant"
  # An installation keeps the link it has, unless RAMPANT_BIN_DIR moves it.
  [[ ! -f "$tree/.rampant-links" ]] ||
    recorded="$(sed -n 's/^\["\(.*\)"\]$/\1/p' "$tree/.rampant-links")"
  if [[ -n "$recorded" && -z "${RAMPANT_BIN_DIR:-}" ]]; then
    bin_dir="$(dirname "$recorded")"
    [[ -w "$bin_dir" ]] || sudo_link=true
  else
    choose_bin_dir
  fi
  $sudo_link || mkdir -p "$bin_dir"
  [[ ! -d "$bin_dir" ]] || bin_dir="$(cd "$bin_dir" && pwd -P)"
  if [[ -e "$tree" || -L "$tree" ]]; then
    # rampant update swaps the tree in place and restarts rampantd into it.
    [[ -x "$cli" && -f "$tree/.rampant-channel" ]] ||
      die "$tree exists but isn't a rampant installation; move it away and rerun"
    local current
    current="$("$cli" --version | awk '{ print $2 }')"
    if [[ -n "$version" ]]; then
      [[ "$current" == "$version" ]] ||
        die "rampant $current is installed in $tree; remove it to install $version, or run rampant update"
      log_success "rampant $version is already installed in $tree"
    else
      log_info "rampant $current is installed in $tree; updating it"
      "$cli" update --yes </dev/null
    fi
  else
    local archive=rampant-macos-aarch64.tar.gz stage
    fetch "$archive"
    stage="$(mktemp -d "$dest/.rampant-install.XXXXXX")"
    stage_dirs+=("$stage")
    /usr/bin/tar -xzf "$archive" -C "$stage"
    (cd "$stage/rampant-macos" && shasum -a 256 -c --quiet SHA256SUMS) ||
      die "the archive's files don't match its SHA256SUMS"
    rm "$stage/rampant-macos/SHA256SUMS"
    # What the updater reads to update this tree: its channel and the CLI
    # link.
    echo stable >"$stage/rampant-macos/.rampant-channel"
    printf '[%s]\n' "$(json_string "$bin_dir/rampant")" >"$stage/rampant-macos/.rampant-links"
    "$stage/rampant-macos/rampant" --version >/dev/null ||
      die "the downloaded rampant doesn't run on this Mac"
    mv "$stage/rampant-macos" "$tree"
    log_success "Installed $tree"
  fi
  [[ "$recorded" == "$bin_dir/rampant" || ! -d "$tree" ]] ||
    printf '[%s]\n' "$(json_string "$bin_dir/rampant")" >"$tree/.rampant-links"
  link_cli "$cli"
  echo
  log_success "rampant $("$cli" --version | awk '{ print $2 }') is installed. Open it in a terminal with:"
  echo "  rampant"
  path_hint "$cli"
}

install_linux() {
  local dest="${RAMPANT_INSTALL_DIR:-$HOME/.local/lib}" archive=$1
  local channel="${RAMPANT_CHANNEL:-stable}"
  if [[ "$channel" != "stable" && ! "$channel" =~ ^[a-z0-9][a-z0-9_-]*$ ]]; then
    die "RAMPANT_CHANNEL isn't a valid channel name: $channel"
  fi
  fetch "$archive"
  tar -xzf "$archive"
  (cd rampant-linux && sha256sum -c --quiet SHA256SUMS) ||
    die "the archive's files don't match its SHA256SUMS"
  local dir_name="rampant"
  [[ "$channel" != "stable" ]] && dir_name="rampant-$channel"
  local cli="$dest/$dir_name/rampant"
  local upgrade=false
  [[ -x "$cli" ]] && upgrade=true
  local install_args=(--headless --dest "$dest" --bin-dir "$bin_dir")
  [[ "$channel" != "stable" ]] && install_args+=(--channel "$channel")
  # The archive's installer replaces an existing installation in one step.
  rampant-linux/install "${install_args[@]}" </dev/null >/dev/null
  # As rampant update does: a running rampantd moves to the new build, and its
  # agents and terminals keep running.
  if $upgrade; then
    "$cli" ctl upgrade </dev/null >/dev/null || log_warning "rampantd still runs the previous build; run rampant ctl restart"
  fi
  echo
  log_success "rampant $("$cli" --version | awk '{ print $2 }') (headless) is installed in $dest/$dir_name."
  path_hint "$cli"
}

main() {
  case "${1:-}" in
    -h | --help)
      usage
      exit 0
      ;;
    "") ;;
    *) die "unknown argument $1 (see --help)" ;;
  esac
  command -v curl >/dev/null 2>&1 || die "curl is required"
  version="${RAMPANT_VERSION:-}"
  version="${version#v}"
  if [[ -n "$version" && ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    die "RAMPANT_VERSION isn't a version like 0.1.0: $version"
  fi
  # macOS picks its own (choose_bin_dir); Linux's installer records the
  # directory, so it stays where `install --uninstall` looks by default.
  bin_dir="${RAMPANT_BIN_DIR:-$HOME/.local/bin}"
  local platform
  platform="$(detect_platform)"
  log_info "Installing rampant for $platform"

  work="$(mktemp -d)"
  stage_dirs=()
  trap 'rm -rf "$work" ${stage_dirs[@]+"${stage_dirs[@]}"}' EXIT
  cd "$work"
  case "$platform" in
    macos-aarch64) install_macos ;;
    linux-x86_64) install_linux rampant-linux-x86_64-headless.tar.gz ;;
    linux-aarch64) install_linux rampant-linux-aarch64-headless.tar.gz ;;
  esac
}

version=""
bin_dir=""
sudo_link=false
work=""
stage_dirs=()
main "$@"
