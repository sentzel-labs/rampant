{
  description = "Rampant: a native GPU-accelerated coding agent workspace";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      ...
    }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
            }
          )
        );
    in
    {
      packages = forAllSystems (pkgs: {
        # The check runner behind `just check`; not in nixpkgs. Pinned to the
        # version CI installs (.github/workflows/ci.yml).
        checkle = pkgs.rustPlatform.buildRustPackage rec {
          pname = "checkle";
          version = "0.1.2";
          src = pkgs.fetchCrate {
            inherit pname version;
            hash = "sha256-CGP+MOWtce8qWAhQPB0x6tU6tKZ0/sOXg41EWI38PkQ=";
          };
          cargoHash = "sha256-RTcIF494xH2wJHa88m7b5lkBOI1S0OcTglHLBtiMxuo=";
          doCheck = false;
        };
      });

      devShells = forAllSystems (
        pkgs:
        let
          inherit (pkgs) lib stdenv;
          # The toolchain rust-toolchain.toml pins, with its components and
          # targets, so Nix and rustup builds agree.
          rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          common = [
            rust
            pkgs.cargo-nextest
            pkgs.cargo-machete
            pkgs.cargo-deny
            self.packages.${pkgs.stdenv.hostPlatform.system}.checkle
            # Scripts use bash builtins (compgen) that the non-interactive
            # bash Nix puts on PATH by default leaves out.
            pkgs.bashInteractive
            pkgs.just
            pkgs.bun
            pkgs.python3
            pkgs.jq
            pkgs.shellcheck
            pkgs.fd
            pkgs.fzf
            pkgs.git
            pkgs.gh
            pkgs.curl
          ];
          # Libraries GPUI, the terminal and the browser pane load on Linux
          # (dev/linux-install.md).
          linuxLibs = with pkgs; [
            fontconfig
            freetype
            wayland
            libxkbcommon
            xorg.libX11
            xorg.libxcb
            vulkan-loader
            libGL
            webkitgtk_4_1
            gtk3
          ];
          # Run scripts/nextest, scripts/clippy and `just check` on this machine
          # rather than routing them to a remote check worker (rroute.toml).
          RROUTE = "0";
        in
        {
          default =
            if stdenv.hostPlatform.isDarwin then
              # Swift, Metal and the device crates' build scripts go through
              # Apple's xcrun, which Nix can't provide.
              pkgs.mkShellNoCC {
                packages = common;
                inherit RROUTE;
                shellHook = ''
                  if ! xcrun --find metal >/dev/null 2>&1; then
                    echo "rampant: no full Xcode (xcrun metal). Build the app with --features gpui_platform/runtime_shaders; device and simulator helpers are left out." >&2
                  fi
                '';
              }
            else
              pkgs.mkShell {
                packages =
                  common
                  ++ (with pkgs; [
                    pkg-config
                    clang
                    llvm
                    bubblewrap
                  ]);
                buildInputs = linuxLibs;
                inherit RROUTE;
                LD_LIBRARY_PATH = lib.makeLibraryPath linuxLibs;
              };
        }
      );
    };
}
