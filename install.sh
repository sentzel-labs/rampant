#!/usr/bin/env bash
#
# rampant installer
# Usage: curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash
#
# Installs the latest rampant release, its binaries, into ~/.local/lib/rampant
# on Apple silicon Macs, with the CLI linked as ~/.local/bin/rampant;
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
silicon Macs, with the CLI linked as ~/.local/bin/rampant. Run `rampant` in
a terminal to open it. On an existing installation it updates rampant
instead. Homebrew installs it too: brew install sentzel-labs/rampant/rampant

On a Linux server (x86-64 or arm64) it installs the headless server for a
Mac to connect to over SSH: rampant, rampantd and a systemd user service.

Environment variables:
  RAMPANT_VERSION       Install this version (0.1.0) rather than the latest
  RAMPANT_CHANNEL       Channel name on Linux (default stable)
  RAMPANT_INSTALL_DIR   The parent of rampant/ (default ~/.local/lib)
  RAMPANT_BIN_DIR       Where the rampant CLI is linked (default ~/.local/bin)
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

# Links the CLI as $bin_dir/rampant, replacing an earlier link but not a file.
link_cli() {
  local target=$1 link="$bin_dir/rampant"
  mkdir -p "$bin_dir"
  if [[ -e "$link" || -L "$link" ]] && [[ ! -L "$link" ]]; then
    log_warning "$link exists and isn't a link; leaving it"
    return
  fi
  ln -sfn "$target" "$link"
}

# A copy of scripts/lib/ensure-path; keep the two alike.
# Makes sure login shells find $1 on PATH: says so if they do, else appends
# one export line to the shell's startup file (~/.zprofile for zsh,
# ~/.bash_profile or ~/.profile for bash, ~/.profile otherwise) when that
# is a regular file it may write or there is none, never twice; a file it
# can't change, such as a link into a Nix store, gets an instruction instead.
ensure_on_path() {
  local dir=$1 shell file line login_path
  shell="$(basename "${SHELL:-sh}")"
  case "$shell" in
    zsh) file="${ZDOTDIR:-$HOME}/.zprofile" ;;
    bash)
      file="$HOME/.bash_profile"
      [[ -e "$file" || -L "$file" || ! -e "$HOME/.profile" ]] || file="$HOME/.profile"
      ;;
    *) file="$HOME/.profile" shell=sh ;;
  esac
  if [[ "$dir" == "$HOME/.local/bin" ]]; then
    # shellcheck disable=SC2016
    line='export PATH="$HOME/.local/bin:$PATH"'
  else
    line="export PATH=\"$dir:\$PATH\""
  fi
  # shellcheck disable=SC2016 # the login shell expands it
  login_path="$("$shell" -lc 'printf %s "$PATH"' </dev/null 2>/dev/null)" || login_path=$PATH
  if [[ ":$login_path:" == *":$dir:"* || ":$login_path:" == *":$dir/:"* ]]; then
    return
  fi
  if [[ -f "$file" && ! -L "$file" ]] && grep -qxF "$line" "$file"; then
    echo "$dir is added to PATH in $file; open a new terminal to use it"
    return
  fi
  if [[ -L "$file" || (-e "$file" && (! -f "$file" || ! -w "$file")) ||
    (! -e "$file" && ! -w "$(dirname "$file")") ]]; then
    echo "$dir isn't on your PATH, and $file isn't a file rampant may change; add $line to your shell's startup (with home-manager: home.sessionPath = [ \"$dir\" ];)"
    return
  fi
  printf '\n# Added by the rampant installer\n%s\n' "$line" >>"$file"
  echo "$dir isn't on your PATH: added $line to $file; open a new terminal to use it"
}

path_hint() {
  local found
  ensure_on_path "$bin_dir"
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
  local dest="${RAMPANT_INSTALL_DIR:-$HOME/.local/lib}" tree cli
  mkdir -p "$dest" "$bin_dir"
  dest="$(cd "$dest" && pwd -P)"
  bin_dir="$(cd "$bin_dir" && pwd -P)"
  tree="$dest/rampant"
  cli="$tree/rampant"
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
  link_cli "$cli"
  echo
  log_success "rampant $("$cli" --version | awk '{ print $2 }') is installed. Open it in a terminal with:"
  echo "  rampant"
  path_hint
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
  path_hint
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
work=""
stage_dirs=()
main "$@"
