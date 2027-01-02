# End-to-end VM test of the suggestions in Seance (Kex1016/almanac
# plans/Kex1016/hecate/seance-suggestions.md, task S8): a real nushell and carapace in Seance in
# hecate, with keys through the compositor's seat. One step per behaviour, in
# seance-suggestions/steps.py: typing, taking a row, Enter, what must show nothing (a full-screen
# program, a password question, a nested shell, SSH), folders that try to run something with the
# real git and make, a stopped Seance, and a quiet prompt.
#
# The list is drawn inside Seance's window, so the test sees it as what is drawn under the line
# being typed on a clear screen. hecate is headless with a software renderer and one 1280x800
# output (e2e-hecate.nix: the patch is for tests only).
#
# Every step runs even when one before it failed; the failures are listed at the end.
# Screenshots of failed steps land in $out/shots.
#
# With KVM: `nix build .#checks.x86_64-linux.vm-seance-suggestions`. Some steps alone: build
# `.#checks.x86_64-linux.vm-seance-suggestions.driver` and run
# `HECATE_SUGGEST_STEPS=typing,planted result/bin/nixos-test-driver --output_directory <dir>`.
{
  self,
  pkgs,
}:
let
  inherit (pkgs.stdenv.hostPlatform) system;
  packages = self.packages.${system};
  hecate = import ./e2e-hecate.nix { inherit (packages) hecate; };
  # The nushell and carapace that CakeOS has: hecate's own nixpkgs has an older nushell.
  new = import ./seance-suggestions/nushell.nix { inherit system; };
  fifo = "/run/user/1000/e2e-keys";

  hecateConfig = (pkgs.formats.toml { }).generate "hecate-suggestions.toml" {
    autostart = [
      [
        "sh"
        "-c"
        "env > /tmp/session-env.new && mv /tmp/session-env.new /tmp/session-env"
      ]
    ];
    # Nothing moves and nothing costs much to draw: without a graphics card a frame takes long.
    general.background_color = "#191724";
    animations.enable = false;
    blur.enable = false;
    background.blobs.enable = false;
    # Room for the list beside its details.
    window_rules = [
      {
        match.app_id = "hecate-seance";
        size = [
          1200
          720
        ];
      }
    ];
  };
in
import ./vm-test.nix pkgs {
  name = "hecate-vm-seance-suggestions";
  # Without KVM every step is many times slower: the timeouts are generous.
  globalTimeout = 3 * 3600;

  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];
      virtualisation = {
        memorySize = 4096;
        cores = 2;
      };
      programs.hecate = {
        enable = true;
        package = hecate;
        xwayland.enable = false;
      };
      hardware.bluetooth.enable = false;
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        # The tty's shell stays bash; Seance is started with nushell as $SHELL.
        linger = true;
      };
      # On the far side of SSH.
      users.users.bob = {
        isNormalUser = true;
        uid = 1001;
        shell = new.nushell;
        # No password, but not a locked account: sshd lets nobody in to one of those.
        hashedPassword = "*";
      };
      services.openssh.enable = true;

      # tty1 runs hecate and ends with it.
      services.getty.autologinUser = "alice";
      environment.loginShellInit = ''
        if [ "$(tty)" = /dev/tty1 ] && [ "$USER" = alice ]; then
          mkfifo -m 600 ${fifo}
          export HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=1 HECATE_E2E_SIZE=1280x800
          export HECATE_E2E_KEYS=${fifo} LIBGL_ALWAYS_SOFTWARE=1 RUST_BACKTRACE=1
          export XDG_CURRENT_DESKTOP=hecate XDG_SESSION_TYPE=wayland
          HECATE_CONFIG=${hecateConfig} hecate --backend headless >> /tmp/hecate.log 2>&1
          exit
        fi
      '';

      environment.systemPackages = [
        packages.hecate-seance
        new.nushell
        new.carapace
        pkgs.curl
        pkgs.gitMinimal
        pkgs.gnumake
        pkgs.grim
        pkgs.python3
        pkgs.strace
      ];
    };

  # Read as a file, so that it is plain Python to an editor and a linter.
  testScript = ''
    FIFO = "${fifo}"
    CONFIG = "${hecateConfig}"
    NU = "${new.nushell}/bin/nu"
    NU_CONFIG = "${./seance-suggestions/config.nu}"
    KEYS = "${./portal/keys.py}"
    INK = "${./seance-suggestions/ink.py}"
    INJECT = "${./seance-suggestions/inject.py}"
    PLANT = "${./seance-suggestions/plant.sh}"
    FULLSCREEN = "${./seance-suggestions/fullscreen.py}"
    PASSWORD_SH = "${./seance-suggestions/password.sh}"
    OUTSIDER = "${./seance-suggestions/outsider.sh}"
  ''
  + builtins.readFile ./seance-suggestions/steps.py;
}
