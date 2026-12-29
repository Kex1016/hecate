# Gamepad VM test and budgets (plan part 12, task G8): no person holding a pad. Two uinput pads
# (a 360 pad, 045e:028e, and Steam's virtual pad, 28de:11ff) driven through a FIFO, stand-ins
# for the Steam client, a native game, a Proton game behind a `gamescope` window and Wine's
# winedevice.exe, and a Steam folder from a fixture (VDF files, a binary shortcuts.vdf,
# placeholder art). What each part is: gamepad/README.md.
#
# The harness steps check the stand-ins against hecate and the plan's owner rules
# (gamepad/owner.py, the oracle the shell's owner check is compared with) and measure the
# owner-scan budget. The shell's steps join by themselves as the pad wave lands: each is on
# when the source it drives is in the tree (G1's gamepad service, G5's controller home and
# square menu, G7's shell menu). gamepad/README.md lists every step and what it needs.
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

  # The pad wave's parts, on once their source is in the tree.
  shellSrc = ../../crates/hecate-shell/src;
  has = path: builtins.pathExists (shellSrc + "/${path}");
  withShell = has "services/gamepad";
  withHome = withShell && has "panels/gamepad/home";
  withSquare = withShell && has "panels/gamepad/square";
  withMenu = withShell && has "panels/gamepad/menu";
  # G2: hecate reports keyboard and pointer activity, which is how a key press leaves pad mode.
  withActivity = withShell && builtins.pathExists ../../crates/hecate/src/ipc/activity.rs;
  py = b: if b then "True" else "False";
  shell = self.packages.${system}.hecate-shell;
  # No idle lock, screen-off or suspend in the middle of a slow run; no desktop widgets.
  shellConfig = pkgs.writeText "gamepad-shell-config.json" (
    builtins.toJSON {
      hyprland.idle = {
        lock = 0;
        screenOff = 0;
        suspend = 0;
      };
    }
  );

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
    for name in fake-game steam hecate-steam winedevice.exe; do
      ln -s $out/libexec/fakes.py "$out/bin/$name"
    done
    printf '#!${pkgs.runtimeShell}\necho yes > /tmp/gamepad/rebooted\n' > $out/bin/reboot
    chmod +x $out/bin/reboot
  '';

  # The lock step unlocks with it.
  password = "pad-pass-1";

  toml = pkgs.formats.toml { };
  hecateConfig = toml.generate "hecate-gamepad.toml" (
    {
      general.background_color = "#191724";
      splash.enable = false;
      animations.enable = false;
      background.blobs.enable = false;
      blur.enable = false;
    }
    // lib.optionalAttrs withShell {
      shell_binds = import ../shell-binds.nix { inherit shell; };
      layer_rules = lib.filter (rule: removeAttrs rule [ "match" ] != { }) (
        map (rule: removeAttrs rule [ "animation" ]) (import ../shell-layer-rules.nix)
      );
    }
  );
in
import ./vm-test.nix pkgs {
  name = "hecate-vm-gamepad";
  globalTimeout = 2 * 3600;
  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];
      virtualisation = {
        memorySize = 3072;
        cores = 4;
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
        initialPassword = password;
      };
      # A seat session on tty1: logind's uaccess gives it the joystick nodes, as on a desktop.
      services.getty.autologinUser = "alice";
      environment.systemPackages = [
        fakes
        python
        pkgs.acl
        pkgs.foot
        pkgs.grim
        pkgs.imagemagick
        pkgs.jq
      ]
      ++ lib.optional withShell shell;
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
          HECATE_E2E_KEYS = "/run/user/1000/e2e-keys";
          LIBGL_ALWAYS_SOFTWARE = "1";
        };
        serviceConfig = {
          ExecStartPre = "${pkgs.bash}/bin/sh -c 'rm -f /run/user/1000/e2e-keys; ${pkgs.coreutils}/bin/mkfifo -m 600 /run/user/1000/e2e-keys'";
          ExecStart = "${hecate}/bin/hecate --backend headless";
        };
      };
      systemd.user.services.hecate-shell-gamepad = lib.mkIf withShell {
        description = "hecate-shell (native, for the gamepad test)";
        environment = {
          # The stand-ins first: the home launches through `hecate-steam`.
          PATH = lib.mkForce "${fakes}/bin:/run/wrappers/bin:/run/current-system/sw/bin";
          HECATE_TEST_PADS = "1";
          HECATE_SHELL_LOG = "info,hecate_shell::panels::gamepad=debug,hecate_shell::services::gamepad=debug,hecate_shell::panels::launcher=debug";
          GAMEPAD_TEST_DIR = "/tmp/gamepad";
          LIBGL_ALWAYS_SOFTWARE = "1";
          RUST_BACKTRACE = "1";
        };
        serviceConfig.ExecStart = "${shell}/bin/hecate-shell";
      };
    };

  testScript = ''
    import json
    import os
    import shlex
    import time

    OWNER = "${fakes}/libexec/owner.py"
    KEYS = "${./native-shell/keys.py}"
    # Not in the installed package, which wraps the shell alone.
    TESTPAD = "${if withShell then "${shell.native}/bin/hecate-testpad" else ""}"
    SHELL, HOME, SQUARE, MENU = ${py withShell}, ${py withHome}, ${py withSquare}, ${py withMenu}
    ACTIVITY = ${py withActivity}
    PASSWORD = "${password}"
    print(f"shell steps: gamepad service {SHELL}, home {HOME}, square menu {SQUARE}, shell menu {MENU}, input activity {ACTIVITY}")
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

    # HECATE_E2E_STEPS=pads,shell-start,...: only these, for a run by hand.
    only = [s for s in os.environ.get("HECATE_E2E_STEPS", "").split(",") if s]

    def step(name, fn):
        if only and name not in only:
            return
        print(f"=== {name}", flush=True)
        started = time.monotonic()
        try:
            fn()
            print(f"=== {name}: ok ({time.monotonic() - started:.0f}s)", flush=True)
        except Exception as err:
            failures.append(f"{name}: {err}")
            print(f"=== {name}: FAILED: {err}", flush=True)

    def pad(cmd):
        # Opening the FIFO waits for a reader: without the pads service, for ever.
        machine.succeed(f"echo {shlex.quote(cmd)} > /run/gamepad-pads", timeout=60)

    def pads_off():
        machine.systemctl("stop gamepad-test-pads")
        machine.succeed("rm -f /run/gamepad-pads")

    def pads_on():
        machine.systemctl("start gamepad-test-pads")
        machine.wait_until_succeeds("test -p /run/gamepad-pads", timeout=60)

    def owner(focused=None, repeat=1, test_pads=True):
        env = "" if test_pads else "HECATE_TEST_PADS= "
        arg = f" --focused-pid {focused}" if focused else ""
        return json.loads(sh(f"{env}python3 {OWNER} --repeat {repeat}{arg}"))

    def focused():
        return json.loads(sh("hecate msg --json focused-window") or "null")

    def focused_pid():
        w = focused()
        assert w, f"no window has the keyboard; layers {[l.get('namespace') for l in json.loads(sh('hecate msg --json layers'))]}"
        return w["pid"]

    def wait_focused(app_id, timeout=300):
        deadline = time.monotonic() + timeout
        while True:
            w = focused()
            if w and w.get("app_id") == app_id:
                return w
            if time.monotonic() >= deadline:
                windows = [(x.get("app_id"), x.get("is_focused")) for x in json.loads(sh("hecate msg --json windows"))]
                ls = [l.get("namespace") for l in json.loads(sh("hecate msg --json layers"))]
                raise AssertionError(f"{app_id} never focused (focused: {w and w.get('app_id')}; windows {windows}; layers {ls})")
            time.sleep(2)

    def shot(name, settle=3, tries=6):
        """A screenshot once the output has held still for `settle` seconds (TCG: a panel is
        mapped long before it is drawn), or after `tries` frames: the home redraws while its
        art loads, and under TCG that can take minutes."""
        path = f"/tmp/out/shots/{name}.png"
        prev = None
        for n in range(tries):
            h = sh(f"grim -l 1 {path} && md5sum < {path}").split()[0]
            if h == prev or n == tries - 1:
                if h != prev:
                    notes.append(f"{name}: still changing after {tries} frames")
                return path
            prev = h
            time.sleep(settle)

    # --- the shell (G1 on) -----------------------------------------------------------------
    def layers():
        return json.loads(sh("hecate msg --json layers"))

    def wait_layer(ns, timeout=300, gone=False):
        deadline = time.monotonic() + timeout
        while True:
            ls = layers()
            if any(l.get("namespace") == ns for l in ls) != gone:
                return
            assert time.monotonic() < deadline, f"layer {ns} {'still mapped' if gone else 'never mapped'} after {timeout}s: {[l.get('namespace') for l in ls]}"
            time.sleep(1)

    def msg(*args, tries=6):
        """`hecate-shell msg`, again while the shell is too busy to answer in its 10 s (TCG)."""
        cmd = "hecate-shell msg " + " ".join(shlex.quote(a) for a in args)
        out = ""
        for _ in range(tries):
            rc, out = sh(cmd + " 2>&1", check=False)
            if rc == 0:
                return out
            if "no answer" not in out:
                break
            time.sleep(5)
        raise AssertionError(f"{cmd}: {out.strip()}")

    def state(recheck=True):
        if recheck:
            msg("gamepad", "recheck")
        return json.loads(msg("gamepad", "state"))

    def wait_mode(mode, timeout=120):
        deadline = time.monotonic() + timeout
        while True:
            st = state(recheck=False)
            if st["mode"] == mode:
                return st
            assert time.monotonic() < deadline, f"mode never {mode}: {st}"
            time.sleep(1)

    def agree(focused_pid, timeout=30):
        """The shell's owner check and the oracle's agree (G1 on). `recheck` is asynchronous,
        so the shell gets `timeout` seconds to come round."""
        if not SHELL:
            return
        deadline = time.monotonic() + timeout
        while True:
            o = owner(focused=focused_pid)
            st = state()
            kind = st["owner"]["kind"]
            if o["owner"] == "free":
                ok = kind == "free"
            else:
                ok = kind == "game" and st["owner"]["pid"] == o["game"]
            if ok:
                break
            assert time.monotonic() < deadline, f"shell says {st['owner']}, oracle {o['owner']} {o['game']}: {o}"
            time.sleep(3)
        budgets.setdefault("shell owner check under TCG (us)", []).append(st["last_check_us"])

    def keys(*args):
        sh(f"python3 {KEYS} /run/user/1000/e2e-keys " + " ".join(shlex.quote(str(a)) for a in args))

    def locked():
        """hecate's lock state: the event stream starts with it."""
        for t in (10, 30, 60):
            out = sh(f"timeout {t} hecate msg event-stream || true").replace(" ", "")
            if '"locked":true' in out:
                return True
            if '"locked":false' in out:
                return False
        raise AssertionError("hecate's event stream never said whether the session is locked")

    def wait_locked(want, timeout=180):
        deadline = time.monotonic() + timeout
        while locked() != want:
            assert time.monotonic() < deadline, f"the session never {'locked' if want else 'unlocked'}"
            time.sleep(2)

    def lines(path):
        return int(machine.succeed(f"wc -l < {path} 2>/dev/null || echo 0").strip() or 0)

    def game_log(appid):
        return sh(f"cat /tmp/gamepad/game-{appid}.log 2>/dev/null || true")

    def wait_log(path, text, timeout=120):
        machine.wait_until_succeeds(f"grep -qF -e {shlex.quote(text)} {path}", timeout=timeout)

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
        pads_on()
        deadline = time.monotonic() + 120
        while True:
            o = owner()
            if sorted(o["pads"].values()) == ["045e:028e", "045e:028e", "28de:11ff", "28de:11ff"]:
                break
            assert time.monotonic() < deadline, f"pads: {o['pads']}"
            time.sleep(2)
        names = {"045e:028e": "Microsoft X-Box 360 pad", "28de:11ff": "Microsoft X-Box 360 pad 0"}
        for node, ids in o["pads"].items():
            n = node.rsplit("/", 1)[1]
            # Each pad: an event node and a js node, with the name xpad (or Steam) gives it.
            name = machine.succeed(f"cat /sys/class/input/{n}/device/name").strip()
            assert name == names[ids], f"{node} ({ids}) is named {name!r}"
            # logind's uaccess: alice (the seat's session) can read it.
            machine.wait_until_succeeds(f"getfacl -p {node} | grep -q '^user:alice:rw'", timeout=120)
            sh(f"python3 -c 'open(\"{node}\", \"rb\")'")
        for ids in names:
            kinds = sorted(n.rsplit("/", 1)[1].rstrip("0123456789") for n, i in o["pads"].items() if i == ids)
            assert kinds == ["event", "js"], f"{ids}: nodes {kinds}"
        js = next(n for n, i in o["pads"].items() if i == "045e:028e" and "/js" in n)
        props = machine.succeed(f"udevadm info {js}")
        assert "ID_INPUT_JOYSTICK=1" in props, props
        # Without the test's allowance the uinput 360 pad is a virtual non-Steam device: ignored.
        o = owner(test_pads=False)
        assert sorted(o["pads"].values()) == ["28de:11ff", "28de:11ff"], o["pads"]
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

    if SHELL:
        def shell_start():
            sh("mkdir -p ~/.config/illogical-impulse")
            machine.succeed("install -o alice -m 644 ${shellConfig} /home/alice/.config/illogical-impulse/config.json")
            sh("systemctl --user start hecate-shell-gamepad")
            wait_layer("hecate-shell:bar", timeout=900)
            st = state()
            assert st["enabled"] and st["mode"] == "desktop", st
            ids = sorted(f"{p['vendor']}:{p['product']}" for p in st["pads"])
            assert ids == ["045e:028e", "28de:11ff"], f"the shell's pads: {st['pads']}"
            agree(None)
            shot("desktop")

        step("shell-start", shell_start)

        def wait_pads(n, timeout):
            start = time.monotonic()
            while len(state(recheck=False)["pads"]) != n:
                assert time.monotonic() < start + timeout, f"not {n} pads within {timeout}s: {state()}"
            return time.monotonic() - start

        def pad_threads():
            """The pad threads sleep while nothing happens, with pads and without, a pad plugged in
            wakes them, and a rumble reaches the pad."""
            pid = sh("systemctl --user show -p MainPID --value hecate-shell-gamepad").strip()

            def woke(seconds=10):
                # thread id and name, how often it went to sleep
                count = (
                    f"for t in /proc/{pid}/task/*; do read -r n < $t/comm; case $n in hecate-pads|gilrs) "
                    "echo ''${t##*/}-$n $(awk '/^voluntary/{print $2}' $t/status);; esac; done"
                )
                out = machine.succeed(f"({count}); echo --; sleep {seconds}; ({count})")
                before, after = (dict(l.split() for l in part.split("\n") if l) for part in out.split("--\n"))
                assert any("hecate-pads" in t for t in after), f"no pad thread: {out}"
                return {t: int(n) - int(before.get(t, n)) for t, n in after.items()}

            quiet = {"with two pads": woke()}
            pads_off()
            wait_pads(0, 60)
            quiet["with no pad"] = woke()
            pads_on()
            took = wait_pads(2, 20)
            budgets["pad thread wakeups in 10 s"] = quiet
            budgets["pads listed after a replug (s)"] = round(took, 1)
            for when, threads in quiet.items():
                assert all(n < 20 for n in threads.values()), f"{when}: {threads}"
            node = next(p for p in state()["pads"] if p["vendor"] == "045e")["nodes"][0]
            sh(f"{TESTPAD} rumble {node} 120")
            machine.succeed("grep -q '360 rumble 40000 0 120$' /run/gamepad-marks")
            time.sleep(3)  # the shell menu's reader looks for new pads every 2 s

        step("pad-threads", pad_threads)

        def pads_together():
            """Two pads that go, then come, at the same moment: the shell hears of both. gilrs
            alone loses the second (services/gamepad/hotplug.rs). By chance that takes a fast
            machine, so here the shell sleeps while the pads change, and gilrs's udev thread
            then has the one processor it shares with the pad thread until it has read both."""
            pid = sh("systemctl --user show -p MainPID --value hecate-shell-gamepad").strip()

            def threads(name):
                return machine.succeed(f"grep -lx {name} /proc/{pid}/task/*/comm | cut -d/ -f5").split()

            udev, own = threads("gilrs"), threads("hecate-pads")
            assert udev and own, f"gilrs {udev}, hecate-pads {own}"
            before = {t: machine.succeed(f"taskset -p {t}").split()[-1] for t in udev + own}

            def asleep(change):
                machine.succeed(f"kill -STOP {pid}")
                try:
                    change()
                    machine.succeed("udevadm settle --timeout=60")
                finally:
                    machine.succeed(f"kill -CONT {pid}")

            try:
                for t in udev + own:
                    machine.succeed(f"taskset -pc 0 {t}")
                for t in udev:
                    machine.succeed(f"chrt -f -p 50 {t}")
                for _ in range(3):
                    asleep(pads_off)
                    wait_pads(0, 60)
                    asleep(pads_on)
                    wait_pads(2, 60)
            finally:
                for t in udev:
                    machine.succeed(f"chrt -o -p 0 {t}")
                for t, mask in before.items():
                    machine.succeed(f"taskset -p {mask} {t}")
            time.sleep(3)  # the shell menu's reader looks for new pads every 2 s

        step("pads-together", pads_together)

        # Nothing focused, a pad press: gamepad mode, and the home opens with it (G5).
        def enter_pad_mode():
            pad("tap 360 a")
            wait_mode("pad")
            if HOME:
                wait_layer("hecate-shell:padHome")
                shot("pad-home")
            else:
                shot("pad-mode")

        step("enter-pad-mode", enter_pad_mode)

        if HOME:
            def home_moves():
                for d in ("right", "right", "down", "up", "left"):
                    pad(f"dpad 360 {d}")
                    shot(f"pad-home-{d}")
                pad("tap 360 rb")
                shot("pad-games-page")
                pad("tap 360 lb")
                pad("tap 360 b")
                wait_layer("hecate-shell:padHome", gone=True)
                msg("shortcut", "trigger", "padHomeOpen")
                wait_layer("hecate-shell:padHome")

            step("home-moves", home_moves)

            def chord_over_home():
                """View+Menu+RB takes a screenshot and doesn't turn the home's page as well."""

                def differ(a, b):
                    out = sh(f"magick compare -metric AE -fuzz 5% {a} {b} null: 2>&1 || true")
                    return float(out.split()[0])

                first = shot("pad-home-before-chord")
                pad("tap 360 rb")
                turned = differ(first, shot("pad-home-turned"))
                assert turned > 20000, f"RB alone changed only {turned} pixels: is the page turned?"
                pad("tap 360 lb")
                first = shot("pad-home-before-chord")
                pad("hold 360 view+menu\nwait 150\ntap 360 rb\nwait 100\nrelease 360 view+menu")
                # alice has no `user-dirs.dirs`, so her pictures go to her home
                machine.wait_until_succeeds("ls /home/alice/Screenshots/*.png", timeout=400)
                # the notice of the screenshot goes by itself
                deadline = time.monotonic() + 400
                while (n := differ(first, shot("pad-home-after-chord"))) > turned / 4:
                    assert time.monotonic() < deadline, f"the chord changed {n} pixels of the home, a page {turned}"
                    time.sleep(2)

            step("chord-over-home", chord_over_home)

            def dpad_release():
                """A D-pad that is a hat (xpad, every XInput dongle) comes up again: tapped, then
                held past the repeat delay, the shell has no button left down afterwards. The
                centre's release once went missing and the home repeated the move for ever."""
                for hold_ms in (80, 900):
                    for d in ("down", "up"):
                        pad(f"dpad 360 {d} {hold_ms}")
                # `pad` only queues the line: pads.py is still holding the arms for about 2 s.
                # A lost release never comes, so waiting well past that still catches one.
                deadline = time.monotonic() + 15
                while (held := state(recheck=False)["held"]) and time.monotonic() < deadline:
                    time.sleep(1)
                assert held == [], f"buttons still down after the D-pad came up: {held}"
                shot("pad-home-dpad-released")

            step("dpad-release", dpad_release)

            def launcher_b():
                """B closes the launcher. With nothing searched there is no result to leave the
                field for, and B, B closes (it once only ever left the field). With a result:
                D-pad down to it and back up onto the field, B leaves the field, B closes."""
                msg("shortcut", "trigger", "padHomeClose")
                wait_layer("hecate-shell:padHome", gone=True)
                msg("shortcut", "trigger", "searchToggle")
                wait_layer("hecate-shell:launcher")
                shot("launcher-open")
                # two quick presses: the second may come before the first is answered
                pad("tap 360 b")  # leaves the field
                pad("tap 360 b")
                try:
                    wait_layer("hecate-shell:launcher", gone=True, timeout=60)
                except Exception:
                    shot("launcher-after-b-b")
                    raise
                # nothing searched, the D-pad pressed first (it has nowhere to go), then B, B
                msg("shortcut", "trigger", "searchToggle")
                wait_layer("hecate-shell:launcher")
                pad("dpad 360 down")
                pad("dpad 360 up")
                pad("tap 360 b")
                pad("tap 360 b")
                try:
                    wait_layer("hecate-shell:launcher", gone=True, timeout=90)
                except Exception:
                    shot("launcher-empty-after-dpad-b-b")
                    raise
                msg("shortcut", "trigger", "searchToggle")
                wait_layer("hecate-shell:launcher")
                shot("launcher-open-again")
                keys("type", "steam")  # a result (the web search) for the D-pad to go to
                time.sleep(2)
                pad("dpad 360 down")
                pad("dpad 360 up")  # back on the field, with the caret
                time.sleep(1)
                pad("tap 360 b")
                pad("tap 360 b")
                try:
                    wait_layer("hecate-shell:launcher", gone=True, timeout=90)
                except Exception:
                    shot("launcher-after-dpad-b-b")
                    raise
                assert state(recheck=False)["held"] == []
                msg("shortcut", "trigger", "padHomeOpen")
                wait_layer("hecate-shell:padHome")

            step("launcher-b", launcher_b)

        if SQUARE:
            def square_menu():
                msg("shortcut", "trigger", "padHomeClose")
                wait_layer("hecate-shell:padHome", gone=True)
                pad("hold 360 view+menu")
                wait_layer("hecate-shell:padSquare", timeout=120)
                pad("stick 360 left 0 -1")
                shot("pad-square-up")
                pad("stick 360 left 0 0")
                pad("release 360 view+menu")
                # Released in the centre: cancelled, nothing opens.
                wait_layer("hecate-shell:padSquare", gone=True)
                assert state(recheck=False)["mode"] == "pad"

            step("square-menu", square_menu)

    if HOME:
        def locked_pad():
            """N18 #2: under the lock the pad drives nothing. Locking leaves pad mode and closes
            the home; pad presses then neither enter pad mode, open the home nor launch the
            game on its first tile. After the unlock the next press enters pad mode again."""
            msg("shortcut", "trigger", "padHomeOpen")
            wait_layer("hecate-shell:padHome")
            assert state(recheck=False)["mode"] == "pad"
            msg("lock", "activate")
            wait_locked(True)
            wait_mode("desktop")
            wait_layer("hecate-shell:padHome", gone=True)
            launched = lines("/tmp/gamepad/hecate-steam.log")
            for b in ("a", "a", "rb", "a", "x", "y"):
                pad(f"tap 360 {b}")
                time.sleep(2)
            pad("dpad 360 down")
            pad("tap 360 a")
            time.sleep(10)
            st = state(recheck=False)
            assert st["mode"] == "desktop", f"a pad press under the lock entered {st['mode']}"
            assert not any(l.get("namespace", "").startswith("hecate-shell:pad") for l in layers()), [l.get("namespace") for l in layers()]
            assert lines("/tmp/gamepad/hecate-steam.log") == launched, "a pad press under the lock launched a game"
            assert locked(), "the pad unlocked the session"
            shot("pad-under-lock")
            keys("type", PASSWORD)
            keys("key", "enter")
            wait_locked(False)
            pad("tap 360 a")
            wait_mode("pad")
            wait_layer("hecate-shell:padHome")

        step("locked-pad", locked_pad)

    # --- a native game, launched the way the controller home will -----------------------------
    def native_game():
        if HOME:
            # A on the home's first tile: the most recently played game, Lantern Hollow.
            msg("shortcut", "trigger", "padHomeOpen")
            wait_layer("hecate-shell:padHome")
            pad("tap 360 a")
            try:
                wait_log("/tmp/gamepad/hecate-steam.log", "--run 400100", timeout=300)
            except Exception as err:
                # Recorded, then launched by hand so the steps after this one still run.
                failures.append(f"native-game: A on the home launched nothing ({err})")
                sh("steam steam://rungameid/400100")
        else:
            sh("steam steam://rungameid/400100")
        w = wait_focused("steam_app_400100")
        wait_log("/tmp/gamepad/game-400100.log", "open /dev/input/event")
        o = owner(focused=w["pid"])
        assert o["owner"] == "game", o
        holder = next(h for h in o["holders"] if h["pid"] == o["game"])
        assert holder["comm"] == "fake-game" and holder["appid"] == "400100", holder
        agree(w["pid"])
        if SHELL:
            wait_mode("game")
            if HOME:
                wait_layer("hecate-shell:padHome", gone=True)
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
        agree(w["pid"])
        sh("systemctl --user stop plain-foot")
        wait_focused("steam_app_400100")

    step("background-game", background_game)

    # --- unplug and replug: the game loses the pad and opens it again -------------------------
    def unplug():
        pads_off()
        try:
            wait_log("/tmp/gamepad/game-400100.log", "lost /dev/input/event")
            o = owner(focused=focused_pid())
            assert o["owner"] == "free" and not o["pads"], o
        finally:
            pads_on()  # the steps after this one need them
        machine.wait_until_succeeds("test $(grep -c 'open /dev/input/event' /tmp/gamepad/game-400100.log) -ge 2", timeout=120)
        o = owner(focused=focused_pid())
        assert o["owner"] == "game", o
        agree(focused_pid())
        # The shell menu's reader looks for new pads every 2 s (evdev.rs RESCAN): a chord sent
        # before its next scan goes to a pad it hasn't opened yet and is lost.
        time.sleep(3)

    step("unplug", unplug)

    if MENU:
        GAME = "/tmp/gamepad/game-400100.log"

        def quiet_while_open(what):
            """While the menu is open the game reads nothing (EVIOCGRAB). The menu lets go after
            30 s without pad input (G7's never-strand deadline), so this runs right after the
            chord, before anything slow under TCG."""
            time.sleep(1)
            before = lines(GAME)
            pad("dpad 360 down")
            pad("dpad 360 up")
            time.sleep(3)
            after = lines(GAME)
            assert after == before, f"{what}: the game read {after - before} lines with the shell menu open"

        def reads_again(what):
            before = lines(GAME)
            pad("dpad 360 down")
            machine.wait_until_succeeds(f"test $(wc -l < {GAME}) -gt {before}", timeout=60)

        def logged(text):
            """How often the shell's journal has said `text` (G7's debug lines)."""
            out = sh(f"journalctl --user -u hecate-shell-gamepad -o cat | grep -cF -e {shlex.quote(text)} || true")
            return int(out.strip() or 0)

        def wait_logged(text, more_than, timeout=120):
            deadline = time.monotonic() + timeout
            while logged(text) <= more_than:
                assert time.monotonic() < deadline, f"the shell never logged {text!r} within {timeout}s"
                time.sleep(1)

        def open_menu():
            """The chord; the menu grabs the pads on its release (the game sees the chord itself).
            Under TCG that takes seconds, so this waits for the shell to say it grabbed."""
            grabs = logged("pads grabbed")
            pad("chord 360 view+menu 150")
            wait_logged("pads grabbed", grabs)

        def shell_menu():
            open_menu()
            try:
                quiet_while_open("open")
                wait_layer("hecate-shell:pad-menu", timeout=120)
                # Pad input keeps the menu open past its 30 s deadline. Without KVM one frame can take
                # longer than that, so the pad is pressed all the while.
                presses = "while test -e /tmp/pressing; do echo 'dpad 360 down' > /run/gamepad-pads; sleep 5; done"
                machine.succeed(f"touch /tmp/pressing; systemd-run --collect --setenv=PATH --unit=presses sh -c {shlex.quote(presses)}")
                try:
                    # the first ones may be from before it is drawn
                    for _ in range(3):
                        shot("pad-shell-menu", tries=1)
                finally:
                    machine.succeed("rm /tmp/pressing")
                assert any(l.get("namespace") == "hecate-shell:pad-menu" for l in layers()), "the menu closed under the pad"
                pad("tap 360 b")
                wait_layer("hecate-shell:pad-menu", gone=True)
                reads_again("after B")
            finally:
                msg("shortcut", "trigger", "padMenuClose")

        step("shell-menu", shell_menu)

        def shell_menu_releases():
            """RG1 #1: the menu takes its grab only once the shell button's buttons are all up, so
            the game sees the release of every press it saw. View comes up first and Menu a few
            seconds later (long enough for the old code to have grabbed in between); then every
            View/Menu the game saw pressed must have come up again."""
            start = lines(GAME)
            grabs = logged("pads grabbed")
            # One write, so View comes up 150 ms after the press inside the VM: from here the
            # second command can land after the shell button's 250 ms hold, a square-menu hold.
            pad("hold 360 view+menu\nwait 150\nrelease 360 view")
            time.sleep(5)
            pad("release 360 menu")
            try:
                wait_logged("pads grabbed", grabs)
                wait_layer("hecate-shell:pad-menu", timeout=120)
            finally:
                msg("shortcut", "trigger", "padMenuClose")
            wait_layer("hecate-shell:pad-menu", gone=True)
            reads_again("after the menu")
            down = {}
            for line in game_log(400100).splitlines()[start:]:
                w = line.split()
                # "<ns> event <node> <type> <code> <value>"
                if len(w) == 6 and w[1] == "event" and w[3] == "1" and w[4] in ("314", "315"):
                    down[(w[2], w[4])] = w[5] != "0"
            assert down, "the game saw neither View nor Menu"
            stuck = [k for k, v in down.items() if v]
            assert not stuck, f"the game was left with {stuck} held down after the shell menu"

        step("shell-menu-releases", shell_menu_releases)

        def restart_question():
            """An update is installed: the question comes up over the game with the pads its own, and
            B is later. The shell menu that was open makes way."""
            open_menu()
            msg("restart", "ask")
            try:
                wait_layer("hecate-shell:restart", timeout=120)
                wait_layer("hecate-shell:pad-menu", gone=True, timeout=120)
                quiet_while_open("open")
                shot("pad-restart")
                # past the 30 s after which the menu would have let the pads go
                time.sleep(35)
                quiet_while_open("still open")
                assert any(l.get("namespace") == "hecate-shell:restart" for l in layers()), "it closed by itself"
                # A let go too early is no yes
                pad("tap 360 a")
                time.sleep(2)
                machine.fail("test -e /tmp/gamepad/rebooted")
                pad("tap 360 b")
                wait_layer("hecate-shell:restart", gone=True)
                reads_again("after later")
                machine.fail("test -e /tmp/gamepad/rebooted")
            finally:
                msg("restart", "close")

        step("restart-question", restart_question)

        def shell_menu_idle():
            """No pad input for 30 s: the menu lets the pad go and closes (never strands it)."""
            # Two clocks close it at the same 30 s: the reader's grab deadline ("pads released",
            # then the menu follows) and the UI watchdog ("no pad input"); either may win.
            releases = logged("pads released")
            open_menu()
            try:
                quiet_while_open("open")
                wait_logged("pads released", releases, timeout=180)
                wait_layer("hecate-shell:pad-menu", gone=True, timeout=120)
                reads_again("after the idle close")
            finally:
                msg("shortcut", "trigger", "padMenuClose")

        step("shell-menu-idle", shell_menu_idle)

        def shell_menu_killed():
            open_menu()
            try:
                quiet_while_open("before the kill")
                game = machine.succeed("pgrep -x fake-game | head -1").strip()
                pid = sh("systemctl --user show -p MainPID --value hecate-shell-gamepad").strip()
                # The shell crashing: SIGKILL to its process alone (systemd then stops the unit,
                # which takes whatever else runs in its cgroup).
                machine.succeed(f"kill -9 {pid}")
                machine.wait_until_fails(f"kill -0 {pid}", timeout=60)
                time.sleep(5)
                assert machine.execute(f"kill -0 {game}")[0] == 0, (
                    "the game died with the shell: games started from the home run in the shell's cgroup"
                )
                reads_again("after kill -9")
            finally:
                sh("systemctl --user reset-failed hecate-shell-gamepad; systemctl --user restart hecate-shell-gamepad")
                wait_layer("hecate-shell:bar", timeout=900)
                if machine.execute("pgrep -x fake-game")[0] != 0:
                    notes.append("shell-menu-killed: relaunched the game the shell took with it")
                    sh("steam steam://rungameid/400100")
                    wait_focused("steam_app_400100")

        step("shell-menu-killed", shell_menu_killed)

        def shell_menu_unplug():
            """Every pad gone while the menu holds them: it closes, and the replugged pad is
            the game's again."""
            open_menu()
            try:
                quiet_while_open("open")
                pads_off()
                pads_on()
                machine.wait_until_succeeds(f"test $(grep -c 'open /dev/input/event' {GAME}) -ge 3", timeout=120)
                wait_layer("hecate-shell:pad-menu", gone=True, timeout=120)
                reads_again("after a replug")
            finally:
                msg("shortcut", "trigger", "padMenuClose")

        step("shell-menu-unplug", shell_menu_unplug)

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
        agree(w["pid"])
        launches = sh("cat /tmp/gamepad/steam-launches.log")
        assert "rungameid/400100" in launches and "rungameid/400200" in launches, launches
        shot("proton-game")

    step("proton-game", proton_game)


    # --- budget: the owner scan with a busy process table -------------------------------------
    def scan_budget():
        w = focused()
        for n in (0, 300):
            if n:
                sh(f"for i in $(seq {n}); do setsid -f sleep 3600 </dev/null >/dev/null 2>&1; done")
            o = owner(focused=w["pid"], repeat=50)
            assert o["owner"] == "game", o
            budgets[f"owner scan, reference Python, {o['processes']} processes (ms)"] = {
                k: round(v, 2) if isinstance(v, float) else v for k, v in o["scan_ms"].items()
            }
        sh("pkill -u alice -x sleep || true")

    step("owner-scan-budget", scan_budget)

    if SHELL:
        # The games end: the next pad press enters gamepad mode; a key press leaves it.
        def games_exit():
            sh("pkill -x fake-game; pkill -x winedevice.exe; pkill -x foot; true")
            machine.wait_until_fails("pgrep -x fake-game", timeout=60)
            agree(None)
            pad("tap 360 a")
            wait_mode("pad")

        step("games-exit", games_exit)

        def restart_held_a():
            msg("restart", "ask")
            wait_layer("hecate-shell:restart", timeout=120)
            shot("pad-restart-desktop")
            # A press before the question was drawn is no answer, and under TCG that takes minutes:
            # hold it again.
            deadline = time.monotonic() + 600
            while machine.execute("test -e /tmp/gamepad/rebooted")[0] != 0:
                assert time.monotonic() < deadline, "a held A didn't restart"
                pad("hold 360 a")
                machine.execute("for _ in $(seq 60); do test -e /tmp/gamepad/rebooted && break; sleep 1; done")
                pad("release 360 a")
            wait_layer("hecate-shell:restart", gone=True)
            # It left pad mode, as every dialog that takes the pad does; the next press is back in it.
            pad("tap 360 a")
            wait_mode("pad")

        step("restart-held-a", restart_held_a)

        def leave_pad_mode():
            """A key leaves pad mode. With the home open it has the keyboard (an exclusive
            layer), so hecate's activity stream stays quiet (RG1 #2) and the shell itself has
            to count the key."""
            if HOME:
                wait_layer("hecate-shell:padHome")
            # A key within 300 ms of pad input counts as Steam's echo of it and keeps pad
            # mode (services/gamepad/mode.rs ECHO, hecate #39). games-exit's tap is the last
            # pad input: on a fast run the key landed 362 ms after pad mode began, inside the
            # window of the tap's release (CI runs 248 and 250).
            time.sleep(1)
            keys("key", "escape")
            wait_mode("desktop")
            shot("desktop-after-key")

        if ACTIVITY:
            step("leave-pad-mode", leave_pad_mode)

        def terminal_server():
            """A game started from a window of `foot --server`, one process for all its windows: the
            game's own window is the game's, the terminal's windows are not."""
            sh("systemd-run --user --collect --unit=one-terminal foot --server")
            # started from the first terminal window, so the game descends from the server
            game = "SteamAppId=400300 foot --app-id own-window -e fake-game"
            machine.wait_until_succeeds("ls /run/user/1000/foot-*.sock", timeout=120)
            sh(f"setsid -f footclient --app-id term-a sh -c {shlex.quote(game)} >/dev/null 2>&1 </dev/null")
            sh("setsid -f footclient --app-id term-b >/dev/null 2>&1 </dev/null")
            wait_log("/tmp/gamepad/game-400300.log", "open /dev/input/event")

            def owner_with(app_id, kind):
                sh(f"hecate msg focus --app-id {app_id}")
                wait_focused(app_id, timeout=60)
                deadline = time.monotonic() + 30
                while (st := state())["owner"]["kind"] != kind:
                    assert time.monotonic() < deadline, f"{app_id} focused: the shell says {st['owner']}, not {kind}"
                    time.sleep(2)
                return st["owner"]

            for _ in range(2):
                owner_with("term-b", "free")
                held = owner_with("own-window", "game")
                assert held["pid"] == int(machine.succeed("pgrep -x fake-game")), held
            owner_with("term-a", "free")
            sh("systemctl --user stop one-terminal; pkill -x foot; true")

        step("terminal-server", terminal_server)

    if SHELL:
        sh("journalctl --user -u hecate-shell-gamepad --no-pager -o short-monotonic > /tmp/out/shell-journal.txt || true")
    machine.succeed("cp /run/gamepad-marks /tmp/gamepad/* /tmp/out/ 2>/dev/null || true")
    machine.succeed(f"echo {shlex.quote(json.dumps(budgets, indent=1))} > /tmp/out/budgets.json; chmod -R a+r /tmp/out")
    machine.copy_from_machine("/tmp/out", "")
    print(f"budgets: {json.dumps(budgets, indent=1)}")
    print(f"total {time.monotonic() - t0:.0f}s")
    print("notes:\n" + "\n".join(notes))
    assert not failures, "failed steps:\n" + "\n".join(failures)
  '';
}
