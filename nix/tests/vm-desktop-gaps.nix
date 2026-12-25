# End-to-end VM test of the everyday desktop (Kex1016/almanac plans/Kex1016/hecate/desktop-gaps.md,
# task T1): what has to work across the compositor, the shell, systemd and logind at once, and
# that no crate's own tests can show. One step per behaviour, in desktop-gaps/steps.py.
#
# Unlike the other VM tests this is a real session: alice's login on tty1 runs hecate, hecate
# starts hecate-session.target, and Home Manager's units bring up the shell, the tray and the
# autostart entries. Logging out ends the login, and tty1 logs her in again. hecate is headless
# with a software renderer and one 1280x800 output (e2e-hecate.nix: the patch is for tests only);
# keys, the pointer and swipes go through its seat (portal/keys.py).
#
# The computer also goes to sleep once, with an alarm due meanwhile. That is the kernel's own test
# of a suspend (pm_test), which stops at the frozen programs: the store shared from the host doesn't
# survive more.
#
# Every step runs even when one before it failed; the failures are listed at the end.
# Screenshots land in $out/shots.
#
# With KVM: `nix build .#checks.x86_64-linux.vm-desktop-gaps`. Some steps alone: build
# `.#checks.x86_64-linux.vm-desktop-gaps.driver` and run
# `HECATE_GAPS_STEPS=menu,snap result/bin/nixos-test-driver --output_directory <dir>`.
{
  self,
  pkgs,
}:
let
  inherit (pkgs) lib;
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};
  hecate = import ./e2e-hecate.nix { inherit (packages) hecate; };
  fifo = "/run/user/1000/e2e-keys";
  password = "e2e-pass-1";

  python = pkgs.python3.withPackages (p: [ p.dbus-next ]);

  # An autostart entry's program: says that it ran, and whether the tray was there.
  probe = pkgs.writeShellScript "autostart-probe" ''
    if ${pkgs.systemd}/bin/busctl --user status org.kde.StatusNotifierWatcher > /dev/null 2>&1; then
      echo tray >> /tmp/autostart-probe
    else
      echo no tray >> /tmp/autostart-probe
    fi
  '';

  shellConfig = pkgs.writeText "config.json" (
    builtins.toJSON {
      # No idle lock, screen-off or suspend in the middle of a slow run.
      hyprland.idle = {
        lock = 0;
        screenOff = 0;
        suspend = 0;
      };
      apps.terminal = "foot";
      motion.reduced = true;
      # A popup stays until the test closes it, however slow the run.
      notifications.timeout = 600000;
      sound.step = 10;
      startupApps.reopen = true;
      # Each is turned on by its own step.
      health = {
        disk = false;
        portal = false;
      };
    }
  );

  # One page with a rectangle and a line of text, and a file that only claims to be a PDF.
  papers = pkgs.runCommand "hecate-gaps-papers" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    mkdir $out
    python3 ${./desktop-gaps/papers.py} $out
  '';

  # What a gesture and a corner run: it leaves a file behind.
  touch = name: {
    spawn = [
      "${pkgs.coreutils}/bin/touch"
      "/tmp/did-${name}"
    ];
  };
in
pkgs.testers.runNixOSTest {
  name = "hecate-vm-desktop-gaps";
  # Without KVM every step is many times slower: the timeouts are generous.
  globalTimeout = 4 * 3600;

  nodes.machine =
    { ... }:
    {
      imports = [
        self.nixosModules.default
        self.inputs.home-manager.nixosModules.home-manager
      ];
      virtualisation = {
        memorySize = 6144;
        cores = 2;
        # Home Manager puts its generation there.
        writableStore = true;
        # The disk that fills up.
        emptyDiskImages = [
          {
            size = 256;
            driveConfig.deviceExtraOpts.serial = "fills";
          }
        ];
        # A sound card with a microphone, which hears silence.
        qemu.options = [
          "-audiodev none,id=snd0"
          "-device intel-hda"
          "-device hda-duplex,audiodev=snd0"
        ];
      };
      programs.hecate = {
        enable = true;
        package = hecate;
        shell.enable = true;
        crossroads.enable = true;
        xwayland.enable = false;
        satchel.enable = true;
      };
      hardware.bluetooth.enable = false;
      services.pipewire = {
        enable = true;
        pulse.enable = true;
        wireplumber.enable = true;
      };
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        extraGroups = [ "wheel" ];
        initialPassword = password;
      };

      # The login: tty1 runs hecate and ends with it, and getty logs alice in again.
      services.getty.autologinUser = "alice";
      environment.loginShellInit = ''
        if [ "$(tty)" = /dev/tty1 ] && [ "$USER" = alice ] && [ ! -e /tmp/no-session ]; then
          rm -f ${fifo}
          mkfifo -m 600 ${fifo}
          export HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=1 HECATE_E2E_SIZE=1280x800
          export HECATE_E2E_KEYS=${fifo} LIBGL_ALWAYS_SOFTWARE=1 RUST_BACKTRACE=1
          export XDG_CURRENT_DESKTOP=hecate XDG_SESSION_TYPE=wayland
          systemctl --user set-environment LIBGL_ALWAYS_SOFTWARE=1 RUST_BACKTRACE=1
          hecate --backend headless >> /tmp/hecate.log 2>&1
          exit
        fi
      '';

      environment.systemPackages = [
        packages.hecate-lectern
        packages.hecate-seance
        python
        pkgs.foot
        pkgs.grim
        pkgs.imagemagick
        pkgs.libnotify
        pkgs.pulseaudio
        pkgs.wl-clipboard
        pkgs.wlrctl
      ];

      home-manager = {
        useGlobalPkgs = true;
        useUserPackages = true;
        users.alice = {
          imports = [ self.homeManagerModules.default ];
          home.stateVersion = "25.11";
          xdg.configFile = {
            "autostart/gaps-probe.desktop".text = ''
              [Desktop Entry]
              Type=Application
              Name=gaps-probe
              Exec=${probe}
            '';
            # An app with a window that starts at login: reopening must not open it twice.
            "autostart/hecate-lectern.desktop".source =
              "${packages.hecate-lectern}/share/applications/hecate-lectern.desktop";
            "hecate-seance/config.toml".text = ''
              toast_after = 1
            '';
          };
          wayland.windowManager.hecate = {
            enable = true;
            package = hecate;
            shell = {
              enable = true;
              portalServices.enable = true;
              theming.qt = false;
              theming.folderIcons = false;
            };
            settings = {
              # Nothing moves, so the screenshots don't depend on timing, and nothing costs much to
              # draw: without a graphics card a frame can take seconds.
              general.background_color = lib.mkForce "#191724";
              blur.enable = lib.mkForce false;
              splash.enable = lib.mkForce false;
              animations.enable = false;
              background.blobs.enable = false;
              gesture_binds."swipe:4:up" = touch "swipe";
              hot_corners.top_left = touch "corner";
              # It asks for as much as this screen has, and there would be no place to move it to.
              window_rules = [
                {
                  match.app_id = "hecate-satchel";
                  size = [
                    900
                    560
                  ];
                }
              ];
            };
          };
        };
      };
    };

  # Read as a file, so that it is plain Python to an editor and a linter.
  testScript = ''
    PASSWORD = "${password}"
    FIFO = "${fifo}"
    KEYS = "${./portal/keys.py}"
    NOTIFY = "${./desktop-gaps/notify.py}"
    PAPERS = "${papers}"
    SHELL_CONFIG = "${shellConfig}"
  ''
  + builtins.readFile ./desktop-gaps/steps.py;
}
