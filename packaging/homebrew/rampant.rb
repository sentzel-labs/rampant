# The Homebrew formula of rampant, as a template. At each stable release
# release.yml fills in the version and the archives' SHA-256 with
# scripts/homebrew-formula and pushes the result to the tap,
# sentzel-labs/homebrew-rampant, as Formula/rampant.rb, from which
#
#   brew install sentzel-labs/rampant/rampant
#
# installs it. Homebrew downloads with curl, so macOS doesn't quarantine
# the binaries and Gatekeeper lets them run although they are signed ad hoc.
class Rampant < Formula
  desc "Your coding agents and terminals, side by side, in the terminal"
  homepage "https://github.com/sentzel-labs/rampant"
  version "@VERSION@"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/sentzel-labs/rampant/releases/download/v@VERSION@/rampant-@VERSION@-macos-aarch64.tar.gz"
      sha256 "@MACOS_AARCH64_SHA256@"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/sentzel-labs/rampant/releases/download/v@VERSION@/rampant-@VERSION@-linux-x86_64.tar.gz"
      sha256 "@LINUX_X86_64_SHA256@"
    end
  end

  def install
    # The release's own list of its files; Homebrew checks the archive.
    rm "SHA256SUMS"
    programs = %w[rampant rampantd rampant-shim rampant-tui rampant-file-picker]
    programs << "rampant-device-shim" if OS.mac?
    bin.install programs
    prefix.install "LICENSE", "THIRD_PARTY_LICENSES"
  end

  def caveats
    <<~EOS
      Run `rampant` in a terminal to open it. Homebrew updates it:
      `brew upgrade rampant`, and `rampant update` says so. A rampantd that
      still runs the previous version moves to the new one with:
        rampant ctl upgrade
    EOS
  end

  test do
    assert_equal "rampant #{version}", shell_output("#{bin}/rampant --version").strip
    assert_equal "rampant-tui #{version}", shell_output("#{bin}/rampant-tui --version").strip
  end
end
