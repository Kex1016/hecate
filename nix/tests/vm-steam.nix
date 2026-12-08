# NixOS VM test for hecate-steam: hecate runs headless, `steam` and `gamescope` are stand-ins that
# log what they were started with. Checks the gamescope command (output size and refresh from
# hecate, SteamOS flags), the transient unit, handing a game to a running session, desktop Steam
# being shut down (but never when a game runs in it), and the SteamOS shims' exit codes.
{ self, pkgs }:
let
  system = pkgs.stdenv.hostPlatform.system;
  hecate = self.packages.${system}.hecate;
  hecateSteam = self.packages.${system}.hecate-steam;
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
    echo $$ > /tmp/steam.pid
    while sleep 0.2; do :; done
  '';
in
pkgs.testers.runNixOSTest {
  name = "hecate-steam";
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate.enable = true;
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
        assert "-gamepadui -steamos3 -steampal -steamdeck" in steam_log(), steam_log()
        assert unit_active("hecate-steam.service")
        # Steam's PATH starts with the shims.
        path = machine.succeed("cat /tmp/steam.path").strip().split(":")
        assert path[0].endswith("/libexec/hecate-steam/shims"), path

    with subtest("--run with the session up goes to its Steam"):
        machine.succeed(as_alice("hecate-steam --run 620"))
        machine.wait_until_succeeds("grep -q 'steam steam://rungameid/620' /tmp/steam.log", timeout=10)
        # no second session
        assert machine.succeed("grep -c gamepadui /tmp/steam.log").strip() == "1"

    with subtest("the SteamOS shims answer the way Steam expects"):
        shim = "export PATH=$(cat /tmp/steam.path);"
        def code(cmd):
            return machine.execute(as_alice(f"{shim} {cmd}", display=False))
        assert code("steamos-update check")[0] == 7
        assert code("steamos-update-os")[0] == 7
        assert code("pkexec --disable-internal-agent /usr/bin/steamos-polkit-helpers/steamos-update check")[0] == 7
        assert code("steamos-select-branch -c")[1].strip().endswith("main")
        for helper in ["steamos-format-sdcard /dev/vda", "steamos-set-hostname x", "jupiter-biosupdate", "steamos-factory-reset-config"]:
            assert code(f"pkexec --disable-internal-agent {helper}")[0] == 1, helper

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

    with subtest("--stop ends it"):
        machine.succeed(as_alice("hecate-steam --stop", display=False))
        assert not unit_active("hecate-steam.service")
        assert machine.execute(as_alice("hecate-steam --status", display=False))[0] == 1
  '';
}
