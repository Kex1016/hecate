# NixOS VM test for hecate-steam: hecate runs headless, `steam` and `gamescope` are stand-ins that
# log what they were started with. Checks the gamescope command (output size and refresh from
# hecate, SteamOS flags), the transient unit, handing a game to a running session, desktop Steam
# being shut down (but never when a game runs in it), and the SteamOS shims' exit codes.
{ self, pkgs }:
let
  system = pkgs.stdenv.hostPlatform.system;
  hecate = self.packages.${system}.hecate;
  hecateSteam = self.packages.${system}.hecate-steam;
  fhsHelpers = hecateSteam.fhsHelpers;
  # The NixOS module puts the helpers into Steam's FHS environment when gaming and Steam are on.
  steamExtra =
    (self.inputs.nixpkgs.lib.nixosSystem {
      inherit system;
      modules = [
        self.nixosModules.default
        {
          programs.hecate.enable = true;
          programs.hecate.gaming.enable = true;
          programs.steam.enable = true;
          nixpkgs.config.allowUnfree = true;
          boot.loader.grub.enable = false;
          fileSystems."/".device = "none";
          system.stateVersion = "26.05";
        }
      ];
    }).config;
  # gamescope's stand-in: log the arguments, then run what follows `--` like the real one.
  gamescope = pkgs.writeShellScriptBin "gamescope" ''
    printf '%s\n' "$@" > /tmp/gamescope.args
    while [ "$1" != -- ]; do shift; done
    shift
    exec "$@"
  '';
  # steam's stand-in. `steam -shutdown` ends the running one; started with arguments it logs them
  # and the PATH it got (to find the shims); `steam steam://...` reaches the running one.
  steam = pkgs.writeShellScriptBin "steam" ''
    echo "steam $*" >> /tmp/steam.log
    case "$1" in
      -shutdown) kill "$(cat /tmp/steam.pid)"; exit 0 ;;
      steam://*) exit 0 ;;
    esac
    echo "$PATH" > /tmp/steam.path
    env | grep -E '^(STEAM_|MANGOHUD_|GAMESCOPE_|SRT_|ENABLE_GAMESCOPE)' | sort > /tmp/steam.env
    echo $$ > /tmp/steam.pid
    while sleep 0.2; do :; done
  '';
  # The shell's stand-in: log what it is asked.
  hecateShell = pkgs.writeShellScriptBin "hecate-shell" ''
    echo "$*" >> /tmp/shell.log
  '';
in
assert builtins.any (p: p.name == fhsHelpers.name) steamExtra.programs.steam.extraPackages;
assert steamExtra.programs.gamescope.enableWsi;
import ./vm-test.nix pkgs {
  name = "hecate-steam";
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate.enable = true;
      # Updates from Steam: a unit of root's that alice may start, and nothing else.
      programs.hecate.gaming.steamSession = {
        enable = true;
        update = {
          check = pkgs.writeShellScript "check" "exit $(cat /tmp/check)";
          unit = "os-update.service";
          log = "/run/os-update.log";
          begins = "==> Rebuilding";
        };
      };
      systemd.services.os-update = {
        serviceConfig.Type = "oneshot";
        script = ''
          {
            echo "==> Rebuilding"
            echo "these 2 paths will be fetched (1 MiB)"
            echo "copying path 'a' from 'b'..."
          } > /run/os-update.log
          until [ -e /tmp/go ]; do sleep 0.2; done
          id -u > /tmp/updated
          exit "$(cat /tmp/go)"
        '';
      };
      security.polkit.enable = true;
      security.polkit.extraConfig = ''
        polkit.addRule(function (action, subject) {
          if (subject.user == "alice" && action.id == "org.freedesktop.systemd1.manage-units" &&
              action.lookup("unit") == "os-update.service" && action.lookup("verb") == "start")
            return polkit.Result.YES;
        });
      '';
      services.displayManager.enable = true;
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
      };
      environment.systemPackages = [
        pkgs.jq
        hecate
        hecateSteam
        gamescope
        steam
        hecateShell
      ];
      systemd.user.services.hecate-headless = {
        description = "hecate (headless, for testing)";
        environment = {
          HECATE_NO_SESSION = "1";
        };
        serviceConfig.ExecStart = "${hecate}/bin/hecate --backend headless";
      };
    };

  testScript = ''
    import shlex

    machine.wait_for_unit("multi-user.target")
    machine.succeed("loginctl enable-linger alice")
    machine.wait_for_unit("user@1000.service")

    def as_alice(cmd, display=True):
        env = "export XDG_RUNTIME_DIR=/run/user/1000;"
        if display:
            env += " export HECATE_SOCKET=$(ls /run/user/1000/hecate.*.sock | head -1);"
            env += " export WAYLAND_DISPLAY=$(basename $(ls /run/user/1000/wayland-? | head -1));"
        return "su - alice -c " + shlex.quote(f"{env} {cmd}")

    machine.succeed(as_alice("systemctl --user start hecate-headless", display=False))
    machine.wait_until_succeeds("ls /run/user/1000/wayland-* /run/user/1000/hecate.*.sock", timeout=60)
    # The stand-ins write /tmp files alice must be able to replace.
    machine.succeed("touch /tmp/gamescope.args /tmp/steam.log /tmp/steam.pid /tmp/steam.path && chmod 666 /tmp/gamescope.args /tmp/steam.*")

    def steam_log():
        return machine.succeed("cat /tmp/steam.log")

    def unit_active(name):
        return machine.execute(as_alice(f"systemctl --user is-active --quiet {name}", display=False))[0] == 0

    # What hecate reports for the focused output is what gamescope is told.
    out = machine.succeed(as_alice("hecate msg --json focused-output"))
    print(out)
    want = machine.succeed(as_alice(
        "hecate msg --json focused-output | jq -r '.modes[.current_mode] | [.width, .height, ((.refresh_rate + 500) / 1000 | floor)] | @tsv'"
    )).split()

    with subtest("dry run prints the command and starts nothing"):
        cmd = machine.succeed(as_alice("hecate-steam --dry-run --run 620"))
        assert "gamescope --backend wayland -f -W" in cmd, cmd
        assert "-gamepadui -steamos3 -steampal -steamdeck steam://rungameid/620" in cmd, cmd
        assert not unit_active("hecate-steam.service")

    with subtest("a rotated output gets its logical size"):
        machine.succeed(as_alice("mkdir -p ~/.config/hecate && printf '[outputs.headless-1]\\ntransform = \"90\"\\n' > ~/.config/hecate/config.toml && cat ~/.config/hecate/config.toml && hecate msg reload"))
        machine.wait_until_succeeds(as_alice("hecate msg --json focused-output | jq -e '.logical.transform == \"90\"'"), timeout=10)
        cmd = machine.succeed(as_alice("hecate-steam --dry-run"))
        print(cmd)
        assert f"-W {want[1]} -H {want[0]} -r {want[2]}" in cmd, (cmd, want)
        machine.succeed(as_alice("printf '[outputs.headless-1]\\ntransform = \"normal\"\\n' > ~/.config/hecate/config.toml && hecate msg reload"))
        machine.wait_until_succeeds(as_alice("hecate msg --json focused-output | jq -e '.logical.transform == \"normal\"'"), timeout=10)

    with subtest("--run takes a number and nothing else"):
        machine.fail(as_alice("hecate-steam --run '620;touch /tmp/pwned'"))
        machine.fail("test -e /tmp/pwned")

    with subtest("start: gamescope on the focused output, Steam in SteamOS mode, in a unit"):
        machine.succeed(as_alice("hecate-steam"))
        machine.wait_until_succeeds("grep -q gamepadui /tmp/steam.log", timeout=30)
        args = machine.succeed("cat /tmp/gamescope.args").split()
        assert args[:4] == ["--backend", "wayland", "-f", "-W"], args
        assert args[args.index("-W") + 1] == want[0], (args, want)
        assert args[args.index("-H") + 1] == want[1], (args, want)
        assert args[args.index("-r") + 1] == want[2], (args, want)
        assert "-e" in args and "--force-grab-cursor" not in args, args
        # The quick access menu's performance overlay: gamescope runs mangoapp, Steam knows it
        # does and where the preset file is (outside /tmp, which Steam's sandbox hides).
        assert "--mangoapp" in args, args
        senv = dict(l.split("=", 1) for l in machine.succeed("cat /tmp/steam.env").splitlines())
        print(senv)
        assert senv.get("STEAM_USE_MANGOAPP") == "1", senv
        assert senv.get("STEAM_MANGOAPP_PRESETS_SUPPORTED") == "1", senv
        assert "STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER" not in senv, senv
        assert senv.get("ENABLE_GAMESCOPE_WSI") == "1", senv
        cfgfile = senv["MANGOHUD_CONFIGFILE"]
        assert cfgfile.startswith("/run/user/1000/"), cfgfile
        assert machine.succeed(f"cat {cfgfile}").strip() == "no_display"
        assert "-gamepadui -steamos3 -steampal -steamdeck" in steam_log(), steam_log()
        assert unit_active("hecate-steam.service")
        # Steam's PATH starts with the shims.
        path = machine.succeed("cat /tmp/steam.path").strip().split(":")
        assert path[0].endswith("/libexec/hecate-steam/shims"), path
        machine.succeed(as_alice("export PATH=$(cat /tmp/steam.path); command -v mangoapp", display=False))

    with subtest("--run with the session up goes to its Steam"):
        machine.succeed(as_alice("hecate-steam --run 620"))
        machine.wait_until_succeeds("grep -q 'steam steam://rungameid/620' /tmp/steam.log", timeout=10)
        # no second session
        assert machine.succeed("grep -c gamepadui /tmp/steam.log").strip() == "1"

    with subtest("the SteamOS shims answer the way Steam expects"):
        shim = "export PATH=$(cat /tmp/steam.path);"
        def code(cmd):
            return machine.execute(as_alice(f"{shim} {cmd}", display=False))
        machine.succeed("echo 7 > /tmp/check")
        assert code("steamos-update check")[0] == 7
        assert code("steamos-update-os")[0] == 7
        assert code("pkexec --disable-internal-agent /usr/bin/steamos-polkit-helpers/steamos-update check")[0] == 7
        assert code("steamos-select-branch -c")[1].strip().endswith("main")
        for helper in ["steamos-format-sdcard /dev/vda", "steamos-set-hostname x", "steamos-factory-reset-config"]:
            assert code(f"pkexec --disable-internal-agent {helper}")[0] == 1, helper
        # Firmware checks run on every "Check for updates": "nothing to update", or Steam pops an error.
        for helper in ["jupiter-biosupdate", "jupiter-dock-updater"]:
            assert code(f"pkexec --disable-internal-agent {helper}")[0] == 0, helper

    with subtest("the same helpers at Steam's absolute path, for its FHS environment"):
        h = "${fhsHelpers}/bin/steamos-polkit-helpers"
        assert machine.execute(f"{h}/jupiter-biosupdate --check-only")[0] == 0
        assert machine.execute(f"{h}/jupiter-dock-updater --check")[0] == 0
        assert machine.execute(as_alice(f"{h}/steamos-update check", display=False))[0] == 7
        assert machine.execute(f"{h}/steamos-format-sdcard /dev/vda")[0] == 1

    with subtest("an update from Steam: checked, installed by root, then the shell asks"):
        def update(args):
            return machine.execute(as_alice(f"${fhsHelpers}/bin/steamos-polkit-helpers/steamos-update {args}", display=False))
        assert update("--supports-duplicate-detection") == (0, "")
        machine.succeed("echo 0 > /tmp/check")
        assert update("--enable-duplicate-detection check")[0] == 0
        machine.fail("systemctl is-active os-update.service")
        # Steam goes away in the middle: the update doesn't
        machine.succeed(as_alice("systemd-run --user --unit=quits bash -c '${fhsHelpers}/bin/steamos-polkit-helpers/steamos-update > /tmp/progress'", display=False))
        machine.wait_until_succeeds("grep -qx 50% /tmp/progress", timeout=60)
        machine.succeed(as_alice("systemctl --user stop quits.service", display=False))
        assert "activating" in machine.execute("systemctl is-active os-update.service")[1]
        machine.succeed("echo 7 > /tmp/check")
        assert update("check")[0] == 0, "one that is being installed is still there"
        machine.fail("test -e /tmp/shell.log")
        # a second "install" follows the one that runs
        machine.succeed(as_alice("systemd-run --user --unit=follows bash -c '${fhsHelpers}/bin/steamos-polkit-helpers/steamos-update --enable-duplicate-detection > /tmp/follows; echo $? > /tmp/followed'", display=False))
        machine.wait_until_succeeds("grep -qx 50% /tmp/follows", timeout=60)
        machine.succeed("echo 0 > /tmp/go")
        machine.wait_until_succeeds("grep -qx 0 /tmp/followed", timeout=60)
        assert machine.succeed("tail -n 1 /tmp/follows") == "100%\n"
        assert machine.succeed("cat /tmp/updated").strip() == "0"
        machine.wait_until_succeeds("grep -qx 'msg restart ask' /tmp/shell.log", timeout=30)
        assert machine.succeed("wc -l < /tmp/shell.log").strip() == "1"
        # nothing left to install
        assert update("")[0] == 7
        assert update("check")[0] == 7
        assert update("")[0] == 7
        # one that fails is said, and nobody is asked
        machine.succeed("echo 1 > /tmp/go; echo 0 > /tmp/check")
        assert update("check")[0] == 0
        assert update("")[0] == 1
        assert machine.succeed("wc -l < /tmp/shell.log").strip() == "1"
        # nothing else of root's
        machine.fail(as_alice("systemctl stop --no-ask-password os-update.service", display=False))
        machine.fail(as_alice("systemctl start --no-ask-password systemd-tmpfiles-clean.service", display=False))

    with subtest("Switch to Desktop ends the session"):
        machine.succeed(as_alice("export PATH=$(cat /tmp/steam.path); steamos-session-select plasma", display=False))
        machine.wait_until_fails(as_alice("systemctl --user is-active --quiet hecate-steam.service", display=False), timeout=30)

    with subtest("a game in desktop Steam is never shut down for the session"):
        machine.succeed("truncate -s0 /tmp/steam.log /tmp/steam.pid")
        machine.succeed(as_alice("systemd-run --user --unit=desktop-steam steam", display=False))
        machine.wait_until_succeeds("test -s /tmp/steam.pid", timeout=10)
        machine.succeed(as_alice("systemd-run --user --unit=desktop-game bash -c 'sleep 600; :' 'reaper SteamLaunch AppId=730 -- game'", display=False))
        try:
            machine.wait_until_succeeds("pgrep -x steam && pgrep -f '[S]teamLaunch AppId=730'", timeout=30)
        except Exception:
            print(machine.execute("ps -eo pid,user,comm,args | grep -i 'steam\\|sleep'")[1])
            print(machine.execute(as_alice("systemctl --user status desktop-steam desktop-game --no-pager", display=False))[1])
            raise
        status, _ = machine.execute(as_alice("hecate-steam"))
        assert status == 3, status
        # same game requested: leave it, no session either
        assert machine.execute(as_alice("hecate-steam --run 730"))[0] == 0
        assert not unit_active("hecate-steam.service")
        assert "-shutdown" not in steam_log(), steam_log()
        assert unit_active("desktop-steam.service") and unit_active("desktop-game.service")

    with subtest("--keep refuses to touch desktop Steam"):
        machine.succeed(as_alice("systemctl --user stop desktop-game.service", display=False))
        assert machine.execute(as_alice("hecate-steam --keep"))[0] == 2
        assert unit_active("desktop-steam.service")

    with subtest("desktop Steam is shut down, then the session starts with the game"):
        machine.succeed(as_alice("hecate-steam --run 620"))
        machine.wait_until_succeeds("grep -q 'gamepadui.*steam://rungameid/620' /tmp/steam.log", timeout=30)
        assert "steam -shutdown" in steam_log()
        assert not unit_active("desktop-steam.service")
        assert unit_active("hecate-steam.service")

    with subtest("--stop leaves a session with a game in it alone, --force ends it"):
        machine.succeed(as_alice("systemd-run --user --unit=session-game bash -c 'sleep 600; :' 'reaper SteamLaunch AppId=620 -- game'", display=False))
        machine.wait_until_succeeds("pgrep -f '[S]teamLaunch AppId=620'", timeout=30)
        machine.succeed("truncate -s0 /tmp/steam.log")
        status, out = machine.execute(as_alice("hecate-steam --stop 2>&1", display=False))
        assert status == 3 and "620" in out, (status, out)
        assert unit_active("hecate-steam.service"), "the session ended under a running game"
        assert "-shutdown" not in steam_log(), steam_log()
        machine.succeed(as_alice("hecate-steam --stop --force", display=False))
        assert not unit_active("hecate-steam.service")
        machine.succeed(as_alice("systemctl --user stop session-game.service", display=False))
        machine.succeed(as_alice("hecate-steam"))
        machine.wait_until_succeeds("systemctl --user -M alice@ is-active -q hecate-steam.service && pgrep -x steam", timeout=30)

    with subtest("--stop ends it"):
        machine.succeed(as_alice("hecate-steam --stop", display=False))
        assert not unit_active("hecate-steam.service")
        assert machine.execute(as_alice("hecate-steam --status", display=False))[0] == 1
  '';
}
