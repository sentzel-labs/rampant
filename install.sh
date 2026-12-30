#!/usr/bin/env bash
#
# rampant installer
# Usage: curl -fsSL https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.sh | bash
#
# Installs the latest rampant release, its binaries, into ~/.local/lib/rampant
# on Apple silicon Macs and x86-64 Linux, with the CLI linked as
# ~/.local/bin/rampant; `rampant` then opens the terminal UI. An installed
# rampant updates itself; run on an existing installation, this updates it.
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
silicon Macs and x86-64 Linux, with the CLI linked as ~/.local/bin/rampant.
Run `rampant` in a terminal to open it. On an existing installation it
updates rampant instead. Homebrew installs it too:
brew install sentzel-labs/rampant/rampant

Environment variables:
  RAMPANT_VERSION       Install this version (0.1.0) rather than the latest
  RAMPANT_HEADLESS      Set to 1 on Linux to install only the headless server
                      binaries and systemd user service (no terminal UI);
                      required on arm64, which has only the server release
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
          [[ "${RAMPANT_HEADLESS:-0}" == 1 ]] ||
            die "rampant's Linux release is for x86-64 only. Set RAMPANT_HEADLESS=1 to install only the server on this $arch machine."
          echo linux-aarch64
          return
          ;;
      esac
      die "rampant's Linux release is for x86-64 and arm64 only; this machine is $arch."
      ;;
  esac
  die "rampant supports macOS (Apple silicon) and Linux (x86-64), not $os."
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

path_hint() {
  local found
  found="$(command -v rampant 2>/dev/null || true)"
  if [[ ":$PATH:" != *":$bin_dir:"* ]]; then
    log_warning "$bin_dir isn't on your PATH. Add it to your shell profile:"
    echo "  export PATH=\"$bin_dir:\$PATH\""
  elif [[ -n "$found" && "$found" != "$bin_dir/rampant" ]]; then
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
  # Installations before the terminal UI were Rampant.app.
  local app
  for app in "$HOME/Applications/Rampant.app" /Applications/Rampant.app; do
    [[ -d "$app" ]] || continue
    log_warning "$app is the desktop app rampant had before its terminal UI; quit it and delete it"
    # A newer rampant replaces the app's rampantd; agents keep running.
    "$cli" ctl upgrade </dev/null >/dev/null 2>&1 || true
    if [[ -f "$HOME/Library/LaunchAgents/com.sentzel.rampant.rampantd.plist" ]]; then
      log_warning "Your LaunchAgent runs the app's rampantd; have it run this one with:"
      echo "  rampant ctl launch-agent install"
    fi
    break
  done
  echo
  log_success "rampant $("$cli" --version | awk '{ print $2 }') is installed. Open it in a terminal with:"
  echo "  rampant"
  path_hint
}

install_linux() {
  local dest="${RAMPANT_INSTALL_DIR:-$HOME/.local/lib}" archive=$1
  local headless="${RAMPANT_HEADLESS:-0}"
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
  local install_args=(--dest "$dest" --bin-dir "$bin_dir")
  [[ "$headless" == "1" ]] && install_args=(--headless "${install_args[@]}")
  [[ "$channel" != "stable" ]] && install_args+=(--channel "$channel")
  # The archive's installer replaces an existing installation in one step.
  rampant-linux/install "${install_args[@]}" </dev/null >/dev/null
  # As rampant update does: a running rampantd moves to the new build, and its
  # agents and terminals keep running.
  if $upgrade; then
    "$cli" ctl upgrade </dev/null >/dev/null || log_warning "rampantd still runs the previous build; run rampant ctl restart"
  fi
  echo
  if [[ "$headless" == "1" ]]; then
    log_success "rampant $("$cli" --version | awk '{ print $2 }') (headless) is installed in $dest/$dir_name."
  else
    log_success "rampant $("$cli" --version | awk '{ print $2 }') is installed in $dest/$dir_name. Open it in a terminal with:"
    echo "  $dir_name"
  fi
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
    linux-x86_64) install_linux rampant-linux-x86_64.tar.gz ;;
    linux-aarch64) install_linux rampant-linux-aarch64-headless.tar.gz ;;
  esac
}

version=""
bin_dir=""
work=""
stage_dirs=()
main "$@"
