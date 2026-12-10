# Gamepad VM test and budgets (plan part 12, task G8): no person holding a pad. Two uinput pads
# (a 360 pad, 045e:028e, and Steam's virtual pad, 28de:11ff) driven through a FIFO, stand-ins
# for the Steam client, a native game, a Proton game behind a `gamescope` window and Wine's
# winedevice.exe, and a Steam folder from a fixture (VDF files, a binary shortcuts.vdf,
# placeholder art). What each part is: gamepad/README.md.
#
# Today it checks the harness against hecate and the plan's owner rules (gamepad/owner.py, the
# oracle G1's owner check is compared with) and measures the owner-scan budget. The shell's
# steps (pad mode, controller home, launch, shell menu over a game, leaving pad mode, the pad
# layouts' screenshots, press-to-frame and home-open budgets) join as G1 to G7 land: the list,
# and what each needs from the shell, is in gamepad/README.md.
#
# With KVM: `nix build .#checks.x86_64-linux.vm-gamepad` (results in result/). Without KVM:
# build `.#checks.x86_64-linux.vm-gamepad.driver` and run
# `result/bin/nixos-test-driver --output_directory <dir>`.
{
  self,
  pkgs,
}:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  hecate = import ./e2e-hecate.nix { inherit (self.packages.${system}) hecate; };

  python = pkgs.python3.withPackages (p: [ p.evdev ]);
  steamFixture = pkgs.runCommand "hecate-gamepad-steam-fixture" {
    nativeBuildInputs = [ (pkgs.python3.withPackages (p: [ p.pillow ])) ];
  } "python3 ${./gamepad/steam-fixture.py} $out";
  # One script, started under the names an owner check sees in /proc/<pid>/comm.
  fakes = pkgs.runCommand "hecate-gamepad-fakes" { } ''
    mkdir -p $out/bin $out/libexec
    cp ${./gamepad/fakes.py} $out/libexec/fakes.py
    cp ${./gamepad/owner.py} $out/libexec/owner.py
    sed -i '1i #!${python}/bin/python3' $out/libexec/fakes.py
    chmod +x $out/libexec/fakes.py
    for name in fake-game steam winedevice.exe; do
      ln -s $out/libexec/fakes.py "$out/bin/$name"
    done
  '';

  toml = pkgs.formats.toml { };
  hecateConfig = toml.generate "hecate-gamepad.toml" {
    general.background_color = "#191724";
    splash.enable = false;
    animations.enable = false;
    background.blobs.enable = false;
    blur.enable = false;
  };
in
pkgs.testers.runNixOSTest {
  name = "hecate-vm-gamepad";
  globalTimeout = 2 * 3600;
  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];
      virtualisation = {
        memorySize = 3072;
        cores = 2;
      };
      programs.hecate = {
        enable = true;
        package = hecate;
        xwayland.enable = false;
      };
      boot.kernelModules = [ "uinput" ];
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
      };
      # A seat session on tty1: logind's uaccess gives it the joystick nodes, as on a desktop.
      services.getty.autologinUser = "alice";
      environment.systemPackages = [
        fakes
        python
        pkgs.acl
        pkgs.foot
        pkgs.grim
        pkgs.jq
      ];
      # The test's uinput 360 pad counts as a real pad (uinput devices are all under
      # /devices/virtual/, where only Steam's count): G1's switch, which owner.py honours too.
      environment.variables.HECATE_TEST_PADS = "1";
      systemd.services.gamepad-test-pads = {
        description = "uinput test pads for the gamepad VM test";
        serviceConfig.ExecStart = "${python}/bin/python3 ${./gamepad/pads.py} /run/gamepad-pads /run/gamepad-marks";
      };
      systemd.user.services.hecate-gamepad = {
        description = "hecate (headless, rendering, for the gamepad test)";
        environment = {
          HECATE_NO_SESSION = "1";
          HECATE_CONFIG = "${hecateConfig}";
          HECATE_E2E_RENDER = "1";
          HECATE_E2E_OUTPUTS = "1";
          HECATE_E2E_SIZE = "1920x1080";
          LIBGL_ALWAYS_SOFTWARE = "1";
        };
        serviceConfig.ExecStart = "${hecate}/bin/hecate --backend headless";
      };
    };

  testScript = ''
    import json
    import shlex
    import time

    OWNER = "${fakes}/libexec/owner.py"
    failures, notes, budgets = [], [], {}
    t0 = time.monotonic()

    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("loginctl list-sessions --no-legend | grep -w alice | grep -q tty1", timeout=300)
    machine.succeed("loginctl enable-linger alice")
    machine.wait_until_succeeds("systemctl is-active user@1000.service", timeout=300)
    machine.succeed("install -d -o alice -m 755 /tmp/out /tmp/out/shots /tmp/gamepad")
    ENV = "/tmp/gamepad.env"

    def sh(cmd, check=True, timeout=600):
        """Run as alice, with the session's environment once it exists."""
        full = "su - alice -c " + shlex.quote(
            f"export XDG_RUNTIME_DIR=/run/user/1000 GAMEPAD_TEST_DIR=/tmp/gamepad; "
            f"[ -f {ENV} ] && . {ENV}; {cmd}"
        )
        if check:
            return machine.succeed(full, timeout=timeout)
        return machine.execute(full, timeout=timeout)

    def step(name, fn):
        print(f"=== {name}")
        started = time.monotonic()
        try:
            fn()
            print(f"=== {name}: ok ({time.monotonic() - started:.0f}s)")
        except Exception as err:
            failures.append(f"{name}: {err}")
            print(f"=== {name}: FAILED: {err}")

    def pad(cmd):
        machine.succeed(f"echo {shlex.quote(cmd)} > /run/gamepad-pads")

    def owner(focused=None, repeat=1, test_pads=True):
        env = "" if test_pads else "HECATE_TEST_PADS= "
        arg = f" --focused-pid {focused}" if focused else ""
        return json.loads(sh(f"{env}python3 {OWNER} --repeat {repeat}{arg}"))

    def focused():
        return json.loads(sh("hecate msg --json focused-window") or "null")

    def wait_focused(app_id, timeout=300):
        deadline = time.monotonic() + timeout
        while True:
            w = focused()
            if w and w.get("app_id") == app_id:
                return w
            assert time.monotonic() < deadline, f"{app_id} never focused (focused: {w and w.get('app_id')})"
            time.sleep(2)

    def shot(name):
        sh(f"grim -l 1 /tmp/out/shots/{name}.png")

    def game_log(appid):
        return sh(f"cat /tmp/gamepad/game-{appid}.log 2>/dev/null || true")

    def wait_log(path, text, timeout=120):
        machine.wait_until_succeeds(f"grep -q {shlex.quote(text)} {path}", timeout=timeout)

    # --- hecate ---------------------------------------------------------------------------
    sh("systemctl --user start hecate-gamepad")
    machine.wait_until_succeeds("ls /run/user/1000/wayland-?", timeout=300)
    machine.wait_until_succeeds("ls /run/user/1000/hecate.*.sock", timeout=60)
    disp = machine.succeed("basename $(ls /run/user/1000/wayland-? | head -1)").strip()
    sock = machine.succeed("ls /run/user/1000/hecate.*.sock | head -1").strip()
    machine.succeed(f"echo 'export WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock}' > {ENV}; chmod 644 {ENV}")
    sh(f"systemctl --user set-environment WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock} "
       "GAMEPAD_TEST_DIR=/tmp/gamepad HECATE_TEST_PADS=1")
    sh("mkdir -p ~/.local/share && cp -r --no-preserve=mode ${steamFixture} ~/.local/share/Steam")

    # --- the pads ---------------------------------------------------------------------------
    def pads():
        machine.systemctl("start gamepad-test-pads")
        machine.wait_until_succeeds("test -p /run/gamepad-pads", timeout=60)
        for ids, name in (("045e:028e", "Microsoft X-Box 360 pad"), ("28de:11ff", "Microsoft X-Box 360 pad 0")):
            vid, pid = ids.split(":")
            # Each pad: an input device with the ids and name, an event node and a js node.
            dev = machine.wait_until_succeeds(
                f"for d in /sys/class/input/input*; do "
                f"[ \"$(cat $d/id/vendor)\" = {vid} ] && [ \"$(cat $d/id/product)\" = {pid} ] && echo $d; done | head -1 | grep .",
                timeout=60,
            ).strip()
            assert machine.succeed(f"cat {dev}/name").strip() == name, f"{ids}: wrong name"
            nodes = machine.succeed(f"ls -d {dev}/event* {dev}/js* | xargs -n1 basename").split()
            assert any(n.startswith("event") for n in nodes) and any(n.startswith("js") for n in nodes), f"{ids}: nodes {nodes}"
            for n in nodes:
                # logind's uaccess: alice can read the pad, nobody else is given it.
                machine.wait_until_succeeds(f"getfacl -p /dev/input/{n} | grep -q '^user:alice:rw'", timeout=60)
                sh(f"python3 -c 'open(\"/dev/input/{n}\", \"rb\")'")
        props = machine.succeed("udevadm info /dev/input/js0")
        assert "ID_INPUT_JOYSTICK=1" in props, props
        o = owner()
        assert sorted(o["pads"].values()) == ["045e:028e", "28de:11ff"], o["pads"]
        # Without the test's allowance the uinput 360 pad is a virtual non-Steam device: ignored.
        o = owner(test_pads=False)
        assert list(o["pads"].values()) == ["28de:11ff"], o["pads"]
        assert o["owner"] == "free" and not o["holders"], o

    step("pads", pads)

    # --- Steam's client holds every pad and never counts -------------------------------------
    def steam_client():
        sh("systemd-run --user --collect --unit=fake-steam steam -silent")
        machine.wait_until_succeeds("test -s /tmp/gamepad/steam.pid", timeout=60)
        wait_log("/tmp/gamepad/steam.log", "open /dev/input/js")
        steam_pid = int(machine.succeed("cat /tmp/gamepad/steam.pid"))
        held = machine.succeed(f"ls -l /proc/{steam_pid}/fd | grep -c /dev/input/ || true").strip()
        assert int(held) >= 4, f"the Steam stand-in holds {held} pad nodes"
        o = owner()
        assert o["owner"] == "free" and not o["holders"], o

    step("steam-client", steam_client)

    # --- a native game, launched the way the controller home will -----------------------------
    def native_game():
        sh("steam steam://rungameid/400100")
        w = wait_focused("fake-game-400100")
        wait_log("/tmp/gamepad/game-400100.log", "open /dev/input/event")
        o = owner(focused=w["pid"])
        assert o["owner"] == "game", o
        holder = next(h for h in o["holders"] if h["pid"] == o["game"])
        assert holder["comm"] == "fake-game" and holder["appid"] == "400100", holder
        # The game reads the pad: A (BTN_A = 304) down and up.
        pad("tap 360 a")
        machine.wait_until_succeeds("grep -q ' 1 304 1$' /tmp/gamepad/game-400100.log", timeout=60)
        machine.wait_until_succeeds("grep -q ' 1 304 0$' /tmp/gamepad/game-400100.log", timeout=60)
        pad("dpad 360 down")
        machine.wait_until_succeeds("grep -q ' 3 17 1$' /tmp/gamepad/game-400100.log", timeout=60)
        shot("native-game")

    step("native-game", native_game)

    # --- the same game in the background: the focused window decides ------------------------
    def background_game():
        sh("systemd-run --user --collect --unit=plain-foot foot --app-id plain-foot")
        w = wait_focused("plain-foot")
        o = owner(focused=w["pid"])
        assert o["owner"] == "free", o
        assert any(h["comm"] == "fake-game" for h in o["holders"]), "the background game stopped holding the pad"
        sh("systemctl --user stop plain-foot")
        wait_focused("fake-game-400100")

    step("background-game", background_game)

    # --- unplug and replug: the game loses the pad and opens it again -------------------------
    def unplug():
        machine.systemctl("stop gamepad-test-pads")
        wait_log("/tmp/gamepad/game-400100.log", "lost /dev/input/event")
        o = owner(focused=focused()["pid"])
        assert o["owner"] == "free" and not o["pads"], o
        machine.succeed("rm -f /run/gamepad-pads")
        machine.systemctl("start gamepad-test-pads")
        machine.wait_until_succeeds("test -p /run/gamepad-pads", timeout=60)
        machine.wait_until_succeeds("test $(grep -c 'open /dev/input/event' /tmp/gamepad/game-400100.log) -ge 2", timeout=120)
        o = owner(focused=focused()["pid"])
        assert o["owner"] == "game", o

    step("unplug", unplug)

    # --- a Proton game: a gamescope window, Wine's service holds Steam's virtual pad -----------
    def proton_game():
        sh("steam steam://rungameid/400200")
        w = wait_focused("gamescope")
        wait_log("/tmp/gamepad/winedevice-400200.log", "open /dev/input/event")
        o = owner(focused=w["pid"])
        assert o["owner"] == "game", o
        holder = next(h for h in o["holders"] if h["pid"] == o["game"])
        assert holder["comm"] == "winedevice.exe" and holder["appid"] == "400200", holder
        assert holder["nodes"] and all(o["pads"][n] == "28de:11ff" for n in holder["nodes"]), holder
        launches = sh("cat /tmp/gamepad/steam-launches.log")
        assert "rungameid/400100" in launches and "rungameid/400200" in launches, launches
        shot("proton-game")

    step("proton-game", proton_game)

    # --- budget: the owner scan with a busy process table -------------------------------------
    def scan_budget():
        w = focused()
        for n in (0, 300):
            if n:
                sh(f"for i in $(seq {n}); do setsid -f sleep 3600; done")
            o = owner(focused=w["pid"], repeat=50)
            assert o["owner"] == "game", o
            budgets[f"owner scan, reference Python, {o['processes']} processes (ms)"] = {
                k: round(v, 2) if isinstance(v, float) else v for k, v in o["scan_ms"].items()
            }
        sh("pkill -u alice -x sleep || true")

    step("owner-scan-budget", scan_budget)

    machine.succeed("cp /run/gamepad-marks /tmp/gamepad/* /tmp/out/ 2>/dev/null || true")
    machine.succeed(f"echo {shlex.quote(json.dumps(budgets, indent=1))} > /tmp/out/budgets.json; chmod -R a+r /tmp/out")
    machine.copy_from_machine("/tmp/out", "")
    print(f"budgets: {json.dumps(budgets, indent=1)}")
    print(f"total {time.monotonic() - t0:.0f}s")
    print("notes:\n" + "\n".join(notes))
    assert not failures, "failed steps:\n" + "\n".join(failures)
  '';
}
