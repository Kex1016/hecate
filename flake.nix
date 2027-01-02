{
  description = "hecate: a stacking Wayland compositor";

  # CakeOS's Attic cache, which this repository's CI pushes to (.github/workflows/ci.yml).
  # Only asked for when building this flake directly; a flake that has hecate as an input
  # (cakeos) ignores it and brings its own.
  nixConfig = {
    extra-substituters = [ "https://attic.haiiro.moe/cakeos" ];
    extra-trusted-public-keys = [ "cakeos:YT2vPHhA+R6JUREc4X8PYPgkzswRbCra2g/risqzCMI=" ];
  };

  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixpkgs-unstable/nixexprs.tar.xz";
    crane.url = "git+https://github.com/ipetkov/crane?shallow=1";
    # Only used by the Home Manager module check.
    home-manager = {
      url = "git+https://github.com/nix-community/home-manager?shallow=1";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      home-manager,
    }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      common =
        pkgs:
        pkgs.callPackage ./nix/common.nix {
          craneLib = crane.mkLib pkgs;
          rev = self.shortRev or self.dirtyShortRev or "unknown";
        };
    in
    {
      packages = forAllSystems (pkgs: rec {
        hecate = pkgs.callPackage ./nix/package.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        # The dependency builds, one per set of packages (nix/common.nix): compositor, shell,
        # whole workspace (clippy and tests). Outputs so CI can time and cache them.
        hecate-deps = (common pkgs).cargoArtifacts;
        hecate-shell-deps = (common pkgs).shellArtifacts;
        hecate-workspace-deps = (common pkgs).workspaceArtifacts;
        # The shell binary on its own (crates/hecate-shell), which hecate-greetd runs for the
        # login screen.
        hecate-shell-native = pkgs.callPackage ./nix/shell-native.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts;
        };
        # The shell: that binary with the commands it runs on its PATH.
        hecate-shell = pkgs.callPackage ./nix/shell-package.nix {
          inherit
            hecate-shell-native
            haiiro-fonts
            hecate-ocr
            hecate-memento
            ;
          inherit (common pkgs) scripts;
        };
        # The screen translator's and region tool's OCR (crates/hecate-ocr), with the PaddleOCR
        # models it reads with.
        hecate-ocr = pkgs.callPackage ./nix/ocr.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit hecate-ocr-models;
        };
        hecate-ocr-models = pkgs.callPackage ./nix/ocr-models.nix { };
        # Lens's CLI (crates/hecate-lens): list, offer, still, cast and preview from a terminal.
        hecate-lens = pkgs.callPackage ./nix/lens.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        # Memento, the screen recorder the shell runs (crates/hecate-memento).
        hecate-memento = pkgs.callPackage ./nix/memento.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        hecate-memento-deps = hecate-memento.cargoArtifacts;
        # Crossroads, the xdg-desktop-portal backend (crates/hecate-crossroads).
        hecate-crossroads = pkgs.callPackage ./nix/portal.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        hecate-crossroads-deps = hecate-crossroads.cargoArtifacts;
        # Satchel, the file manager (crates/hecate-satchel).
        hecate-satchel = pkgs.callPackage ./nix/satchel.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts hecate-lectern-helper;
        };
        hecate-satchel-deps = hecate-satchel.cargoArtifacts;
        # Scribe, the text editor, and its save-as-root helper (crates/hecate-scribe).
        hecate-scribe = pkgs.callPackage ./nix/scribe.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts;
        };
        hecate-scribe-deps = hecate-scribe.cargoArtifacts;
        # Scry, the viewer (crates/hecate-scry).
        hecate-scry = pkgs.callPackage ./nix/scry.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts;
        };
        # Wisp, the process monitor (crates/hecate-wisp): the window and its desktop entry.
        hecate-wisp = pkgs.callPackage ./nix/wisp.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts;
        };
        hecate-wisp-deps = hecate-wisp.cargoArtifacts;
        # Wisp's privileged helper (crates/hecate-wisp/helper) and its D-Bus, systemd and polkit files.
        hecate-wisp-helper = pkgs.callPackage ./nix/wisp-helper.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        hecate-wisp-helper-deps = hecate-wisp-helper.cargoArtifacts;
        # Lectern, the PDF viewer (crates/hecate-lectern).
        hecate-lectern = pkgs.callPackage ./nix/lectern.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts hecate-lectern-helper;
        };
        # The process that reads PDF files for Lectern (crates/hecate-lectern/helper).
        hecate-lectern-helper = pkgs.callPackage ./nix/lectern-helper.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
        };
        hecate-lectern-helper-deps = hecate-lectern-helper.cargoArtifacts;
        hecate-ocr-deps = (common pkgs).ocrArtifacts;
        # Seance, the terminal (crates/hecate-seance).
        hecate-seance = pkgs.callPackage ./nix/seance.nix {
          craneLib = crane.mkLib pkgs;
          common = common pkgs;
          inherit haiiro-fonts;
        };
        hecate-seance-deps = hecate-seance.cargoArtifacts;
        # The terminal core Seance is built on (crates/hecate-seance), newer than nixpkgs' own.
        libghostty-vt = (common pkgs).libghosttyVt;
        # The haiiro faces and their fontconfig fallback order, for the system, the login
        # screen and the installer.
        haiiro-fonts = pkgs.callPackage ./nix/fonts.nix { };
        # Just the MCP server from the hecate package (grim and notify-send on its PATH), for
        # Claude Code setups that don't want the whole compositor in their profile.
        hecate-mcp = pkgs.runCommand "hecate-mcp-${hecate.version}" { meta.mainProgram = "hecate-mcp"; } ''
          mkdir -p $out/bin
          ln -s ${hecate}/bin/hecate-mcp $out/bin/hecate-mcp
        '';
        # Steam's big-screen UI fullscreen in gamescope, with the SteamOS shims it needs.
        hecate-steam = pkgs.callPackage ./nix/steam-session { inherit hecate; };
        # Decky Loader (Jovian-NixOS's package, pinned), for programs.hecate.gaming.decky.
        decky-loader = pkgs.callPackage ./nix/decky/package.nix { };
        default = hecate;
      });

      nixosModules.default = import ./nix/nixos-module.nix self;
      homeManagerModules.default = import ./nix/hm-module.nix self;

      overlays.default = final: _prev: {
        hecate = self.packages.${final.stdenv.hostPlatform.system}.hecate;
        hecate-shell = self.packages.${final.stdenv.hostPlatform.system}.hecate-shell;
        haiiro-fonts = self.packages.${final.stdenv.hostPlatform.system}.haiiro-fonts;
        hecate-steam = self.packages.${final.stdenv.hostPlatform.system}.hecate-steam;
      };

      devShells = forAllSystems (
        pkgs:
        let
          inherit (common pkgs) workspaceArgs ortEnv;
        in
        {
          default = pkgs.mkShell (
            ortEnv
            // {
              packages = with pkgs; [
                cargo
                rustc
                clippy
                rustfmt
                rust-analyzer
                wayland-utils
                foot
                xwayland-satellite
              ];
              # What clippy and the tests build against, so a crate that adds a system library
              # adds it here too (nix/common.nix).
              inherit (workspaceArgs) buildInputs;
              # bindgenHook is in there for pipewire-sys and libspa-sys.
              inherit (workspaceArgs) nativeBuildInputs;
              LD_LIBRARY_PATH = lib.makeLibraryPath (
                with pkgs;
                [
                  libGL
                  libxkbcommon
                  wayland
                ]
              );
              # Software EGL for the headless render tests.
              __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
              LIBGL_ALWAYS_SOFTWARE = "1";
              GALLIUM_DRIVER = "llvmpipe";
            }
          );
        }
      );

      checks = forAllSystems (
        pkgs:
        {
          hecate = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate;
          hecate-shell = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-shell;
          hecate-shell-native = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-shell-native;
          hecate-ocr = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-ocr;
          hecate-crossroads = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-crossroads;
          hecate-memento = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-memento;
          hecate-scribe = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-scribe;
          hecate-satchel = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-satchel;
          hecate-scry = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-scry;
          hecate-wisp = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-wisp;
          hecate-wisp-helper = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-wisp-helper;
          hecate-lectern = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-lectern;
          hecate-lectern-helper = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-lectern-helper;
          hecate-steam = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-steam;
          hecate-seance = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-seance;
          # What it does is tested through the Rust bindings, in `test` (crates/hecate-seance/tests).
          libghostty-vt = self.packages.${pkgs.stdenv.hostPlatform.system}.libghostty-vt;
          # The session wiring: portal backends and the power daemon, by evaluation only.
          session-eval = import ./nix/tests/session-eval.nix { inherit self pkgs; };
          # docs/keybinds.md's shell table lists exactly the shell profile's binds (the base
          # table is checked by a Rust test).
          keybind-docs =
            pkgs.runCommand "keybind-docs"
              {
                nativeBuildInputs = [ pkgs.python3 ];
                binds = builtins.toJSON (builtins.attrNames (import ./nix/shell-binds.nix { shell = "/shell"; }));
                passAsFile = [ "binds" ];
              }
              ''
                python3 ${./nix/tests/keybind-docs.py} ${./docs/keybinds.md} "$bindsPath"
                touch $out
              '';
          # Old installs move to Cantrip once, and a font the person chose stays.
          cantrip-switch = import ./nix/tests/cantrip-switch.nix { inherit pkgs; };
          # The volume keys work with and without a running shell.
          volume-keys = import ./nix/tests/volume-keys.nix { inherit pkgs; };
          # The Home Manager module with the shell: builds the home and validates the generated
          # config (shell binds included) with `hecate validate`.
          hm =
            (home-manager.lib.homeManagerConfiguration {
              inherit pkgs;
              modules = [
                self.homeManagerModules.default
                {
                  home = {
                    username = "alice";
                    homeDirectory = "/home/alice";
                    stateVersion = "25.11";
                  };
                  wayland.windowManager.hecate = {
                    enable = true;
                    shell.enable = true;
                    gaming.steamSession.enable = true;
                    settings.binds."Mod+T".spawn = [ "foot" ];
                  };
                  programs.hecate.seance = {
                    enable = true;
                    settings.text_size = 32;
                  };
                }
              ];
            }).activationPackage;
        }
        //
          removeAttrs
            (pkgs.callPackage ./nix/checks.nix {
              craneLib = crane.mkLib pkgs;
              common = common pkgs;
            })
            [
              "override"
              "overrideDerivation"
            ]
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
          # The shell end to end: every panel driven and screenshotted (TCG: slow).
          vm-native-shell = import ./nix/tests/vm-native-shell.nix { inherit self pkgs; };
          vm = import ./nix/tests/vm.nix { inherit self pkgs; };
          # Pads, Steam stand-ins and the owner rules without a person holding a pad (G8).
          vm-gamepad = import ./nix/tests/gamepad.nix { inherit self pkgs; };
          vm-steam = import ./nix/tests/vm-steam.nix { inherit self pkgs; };
          # XDG autostart in the session, after the tray.
          vm-session = import ./nix/tests/vm-session.nix { inherit self pkgs; };
          # programs.hecate.gaming.decky: the service, its user, state dir and CEF file.
          vm-decky = import ./nix/tests/vm-decky.nix { inherit self pkgs; };
          # A password change from the settings also changes the login keyring's.
          vm-passwd = import ./nix/tests/vm-passwd.nix { inherit self pkgs; };
          # An update from the shell survives the shell's own restart.
          vm-updater = import ./nix/tests/vm-updater.nix { inherit self pkgs; };
          # programs.hecate.scribe: the save-as-root helper through D-Bus and polkit.
          vm-scribe-helper = import ./nix/tests/vm-scribe-helper.nix { inherit self pkgs; };
          # programs.hecate.wisp: the privileged helper through D-Bus and polkit.
          vm-wisp-helper = import ./nix/tests/vm-wisp-helper.nix { inherit self pkgs; };
          # The portal plan end to end (T1): every portal through xdg-desktop-portal, and the apps.
          vm-portal-services = import ./nix/tests/portal-services.nix { inherit self pkgs; };
          # The everyday desktop in a real session: logging out and in, the lock, alarms, sleep, sound.
          vm-desktop-gaps = import ./nix/tests/vm-desktop-gaps.nix { inherit self pkgs; };
          # Suggestions while typing in Seance, with a real nushell, git and make.
          vm-seance-suggestions = import ./nix/tests/vm-seance-suggestions.nix { inherit self pkgs; };
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
