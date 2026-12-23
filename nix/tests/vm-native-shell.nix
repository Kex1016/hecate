# End-to-end VM test of the native shell (crates/hecate-shell): every panel drawn, driven and
# screenshotted. hecate runs headless with a software renderer and two 1920x1080 outputs
# (e2e-hecate.nix; the patch is for this test only), the shell runs against it as alice, and
# each panel is opened through the shell's IPC (`hecate-shell msg`), hecate's binds or the
# input FIFO, then checked: its layer is mapped under the expected namespace (`hecate msg
# layers`), the screenshot is not blank, and at the end the shell's journal has no panic and
# no ERROR line. Screenshots land in $out/shots (one PNG per panel and output).
#
# The Claude bridge, `claude`, `update-cakeos` and `hecate-greetd` are stand-ins in
# native-shell/, and the media player is a fake MPRIS service.
#
# With KVM: `nix build .#checks.x86_64-linux.vm-native-shell` (screenshots in result/shots).
# Without KVM (TCG) it takes about two hours on 2 cores: build `.#checks.x86_64-linux.vm-native-shell.driver`
# and run `result/bin/nixos-test-driver --output_directory <dir>` (shots in <dir>/shots).
{
  self,
  pkgs,
}:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  packages = self.packages.${system};
  hecate = import ./e2e-hecate.nix { inherit (packages) hecate; };
  # The shell as the Home Manager module installs it: the native binary wrapped with the
  # commands it runs on its PATH (grim, hecate-ocr, trans, icloudpd and the rest).
  shell = packages.hecate-shell;

  # The desktop widgets the native `background` panel draws (panels/widgets `PORTED`).
  widgets = [
    "clock"
    "vgaClock"
    "sheet"
    "sky"
    "countdown"
    "todo"
    "timer"
    "note"
    "narrator"
    "power"
    "weather"
    "nowPlaying"
    "meters"
    "network"
    "disks"
    "repos"
    "updates"
    "claudeUsage"
    "claudeSessions"
    "claudeBrief"
    "claudeUpdates"
    "claudeDigest"
    "claudeSettings"
    "claudeClipboard"
    "airpods"
    "icloudDrive"
    "lyrics"
    "queue"
    "applePhotos"
  ];
  # `mode`: "blobs" (the default desktop: hecate's blobs, nothing drawn by the shell under the
  # widgets) or "wallpaper" (a picture the test makes).
  shellConfig =
    form: mode:
    pkgs.writeText "config-${form}-${mode}.json" (
      builtins.toJSON {
        # No idle lock, screen-off or suspend in the middle of a slow run.
        hyprland.idle = {
          lock = 0;
          screenOff = 0;
          suspend = 0;
        };
        claude.enable = true;
        background = {
          inherit mode;
          widgets.form = form;
        }
        // lib.optionalAttrs (mode == "wallpaper") {
          wallpaperPath = "/home/alice/wall.png";
          dither = false;
        };
      }
    );
  noWidgets = pkgs.writeText "desktop-widgets-none.json" (
    builtins.toJSON { enabled = lib.genAttrs widgets (_: false); }
  );
  widgetState = pkgs.writeText "desktop-widgets.json" (
    builtins.toJSON { enabled = lib.genAttrs widgets (_: true); }
  );

  toml = pkgs.formats.toml { };
  # The session's config as the Home Manager module would write it with the shell (its binds
  # and layer rules), minus motion and the blob background: nothing animates, so the
  # screenshots don't depend on timing and the software renderer stays idle.
  hecateConfig = toml.generate "hecate-e2e.toml" {
    general.background_color = "#191724";
    splash.enable = false;
    animations.enable = false;
    background.blobs.enable = false;
    blur.enable = false;
    outputs = {
      headless-1.position = [
        0
        0
      ];
      headless-2.position = [
        1920
        0
      ];
    };
    shell_binds = import ../shell-binds.nix { inherit shell; };
    layer_rules = lib.filter (rule: removeAttrs rule [ "match" ] != { }) (
      # The test photographs the pickers, so they stay in captures here.
      map (
        rule:
        removeAttrs rule [
          "animation"
          "no_capture"
        ]
      ) (import ../shell-layer-rules.nix)
    );
  };

  fakes = pkgs.runCommand "hecate-e2e-fakes" { } ''
    mkdir -p $out/bin
    cp ${./native-shell/update-cakeos} $out/bin/update-cakeos
    cp ${./native-shell/claude} $out/bin/claude
    cp ${./native-shell/hecate-greetd} $out/bin/hecate-greetd
    chmod +x $out/bin/*
    patchShebangs $out/bin
  '';
  python = pkgs.python3.withPackages (p: [ p.dbus-next ]);
  password = "e2e-pass-1";
in
pkgs.testers.runNixOSTest {
  name = "hecate-vm-native-shell";
  # Without KVM every step is many times slower: the timeouts below are generous.
  globalTimeout = 4 * 3600;
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      virtualisation = {
        memorySize = 6144;
        cores = 2;
      };
      programs.hecate = {
        enable = true;
        package = hecate;
        shell.enable = true;
        xwayland.enable = false;
      };
      # The shell's services it can't do without in a VM.
      hardware.bluetooth.enable = false;
      services.pipewire = {
        enable = true;
        pulse.enable = true;
        wireplumber.enable = true;
      };
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        # wheel: polkit's admin, so pkexec asks alice for her own password.
        extraGroups = [ "wheel" ];
        initialPassword = password;
      };
      # A login session on tty1: the polkit agent registers for a logind session, and pkexec
      # typed there is the polkit request the dialog answers.
      services.getty.autologinUser = "alice";
      # The updater shows itself only on CakeOS.
      environment.etc."cakeos/flake.nix".text = "{ }";
      environment.systemPackages = [
        shell
        fakes
        python
        pkgs.grim
        pkgs.imagemagick
        pkgs.libnotify
        pkgs.foot
        pkgs.jq
        pkgs.pulseaudio
      ];
      systemd.user.services.hecate-e2e = {
        description = "hecate (headless, rendering, for the e2e test)";
        environment = {
          HECATE_NO_SESSION = "1";
          HECATE_CONFIG = "${hecateConfig}";
          HECATE_E2E_RENDER = "1";
          HECATE_E2E_OUTPUTS = "2";
          HECATE_E2E_SIZE = "1920x1080";
          HECATE_E2E_KEYS = "/run/user/1000/e2e-keys";
          LIBGL_ALWAYS_SOFTWARE = "1";
        };
        serviceConfig = {
          ExecStartPre = "${pkgs.bash}/bin/sh -c 'rm -f /run/user/1000/e2e-keys; ${pkgs.coreutils}/bin/mkfifo -m 600 /run/user/1000/e2e-keys'";
          ExecStart = "${hecate}/bin/hecate --backend headless";
        };
      };
      systemd.user.services.hecate-shell-e2e = {
        description = "hecate-shell (native, for the e2e test)";
        environment = {
          PATH = lib.mkForce "${fakes}/bin:${python}/bin:/run/wrappers/bin:/run/current-system/sw/bin";
          HECATE_SHELL_SCRIPTS = "${./native-shell/scripts}";
          HECATE_CLAUDE_BIN = "${fakes}/bin/claude";
          HECATE_SHELL_LOG = "info";
          E2E_BRIDGE_LOG = "/tmp/e2e-bridge.log";
          LIBGL_ALWAYS_SOFTWARE = "1";
          RUST_BACKTRACE = "1";
        };
        serviceConfig.ExecStart = "${shell}/bin/hecate-shell";
      };
      systemd.user.services.e2e-fakes = {
        description = "a fake MPRIS player and tray items";
        serviceConfig.ExecStart = "${python}/bin/python3 ${./native-shell/fakes.py}";
      };
    };

  testScript = ''
    import json
    import os
    import re
    import shlex
    import time

    KEYS = "${./native-shell/keys.py}"
    PASSWORD = "${password}"
    failures = []
    timings = {}
    t0 = time.monotonic()

    machine.wait_for_unit("multi-user.target")
    # alice's tty1 login: its logind session is the one the polkit agent registers for. Her user
    # manager comes with it; `wait_for_unit` on it fails if it looks before the login starts it.
    machine.wait_until_succeeds("loginctl list-sessions --no-legend | grep -w alice | grep -q tty1", timeout=300)
    machine.succeed("loginctl enable-linger alice")
    machine.wait_until_succeeds("systemctl is-active user@1000.service", timeout=300)
    rows = [l.split() for l in machine.succeed("loginctl list-sessions --no-legend").splitlines()]
    session = next(r[0] for r in rows if "alice" in r and "tty1" in r)
    print(f"alice's tty1 session: {session}")

    machine.succeed("install -d -o alice -m 700 /tmp/shots")
    ENV = "/tmp/e2e.env"

    def sh(cmd, check=True, timeout=900):
        """Run as alice, with the session's environment once it exists."""
        full = "su - alice -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/1000; [ -f {ENV} ] && . {ENV}; {cmd}")
        if check:
            return machine.succeed(full, timeout=timeout)
        return machine.execute(full, timeout=timeout)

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

    def keys(*args):
        sh(f"python3 {KEYS} /run/user/1000/e2e-keys " + " ".join(shlex.quote(str(a)) for a in args))

    def layers():
        return json.loads(sh("hecate msg --json layers"))

    def has_layer(ns, output=None):
        return any(l.get("namespace") == ns and (output is None or l.get("output") == output) for l in layers())

    def wait_layer(ns, output=None, timeout=300, gone=False):
        """Checks until `timeout`, one last time after it, and reports the list that last check
        saw: under TCG one `layers` call can take 15 s, and a fresh list in the message said
        the layer was gone when the check before it had seen it mapped."""
        deadline = time.monotonic() + timeout
        while True:
            ls = layers()
            mapped = any(l.get("namespace") == ns and (output is None or l.get("output") == output) for l in ls)
            if mapped != gone:
                return
            if time.monotonic() >= deadline:
                break
            time.sleep(1)
        state = "still mapped" if gone else "never mapped"
        raise AssertionError(f"layer {ns} on {output or 'any output'} {state} after {timeout}s: {[l.get('namespace') for l in ls]}")

    def wait_windows(n, timeout=300):
        deadline = time.monotonic() + timeout
        while len(json.loads(sh("hecate msg --json windows"))) < n:
            assert time.monotonic() < deadline, f"fewer than {n} windows after {timeout}s"
            time.sleep(2)

    def locked():
        """hecate's lock state: the event stream starts with it. Under TCG `su` alone can eat
        most of a short timeout, so a stream that hasn't said it yet is asked again for longer."""
        for t in (10, 30, 60):
            out = sh(f"timeout {t} hecate msg event-stream || true").replace(" ", "")
            if '"locked":true' in out:
                return True
            if '"locked":false' in out:
                return False
        raise AssertionError("hecate's event stream never said whether the session is locked")

    nframes = [0]
    OUTPUT_X = {"headless-1": 0, "headless-2": 1920}

    def frame(output="headless-1"):
        """What the output shows now, kept as a file for `shot` to compare with."""
        nframes[0] += 1
        path = f"/tmp/e2e-base-{nframes[0]}.png"
        sh(f"grim -l 1 -o {output} {path}")
        return path

    def area(ns, output):
        """The layer `ns` on `output` as a crop of that output's screenshot, or None."""
        for l in layers():
            if l.get("namespace") == ns and l.get("output") == output:
                g = l["geometry"]
                if g["width"] > 0 and g["height"] > 0:
                    return f"{g['width']}x{g['height']}+{g['x'] - OUTPUT_X[output]}+{g['y']}"
        return None

    def changed(a, b, crop=None):
        """Pixels that differ between two screenshot files (5% fuzz), inside `crop` if given."""
        c = f"[{crop}]" if crop else ""
        out = sh(f"magick compare -metric AE -fuzz 5% '{a}{c}' '{b}{c}' null: 2>&1 || true")
        return float(out.strip().split()[0])

    def shot(name, output="headless-1", before=None, ns=None, settle=3, timeout=420, min_px=3000, tries=4):
        """Screenshot once the output has held still for `settle` seconds (or, for something
        that never holds still, like a playing track's position, after `tries` frames) and,
        with `before`, differs from it by at least `min_px` pixels inside the layer `ns` (the
        whole output without one). Under TCG a panel is mapped long before it is drawn, and a
        toast or the clock changing elsewhere is not the panel."""
        path = f"/tmp/shots/{name}.png"
        deadline = time.monotonic() + timeout
        prev = None
        n = 0.0
        frames = 0
        spread = None
        while True:
            h = sh(f"grim -l 1 -o {output} {path} && md5sum < {path}").split()[0]
            frames += 1
            still = h == prev
            if still or frames >= tries:
                if before is not None:
                    n = changed(before, path, area(ns, output) if ns else None)
                if before is None or n >= min_px:
                    # Not blank: a single flat colour has no spread. A surface's first frame
                    # can be one (the lock covers the outputs before it draws), so wait on.
                    spread = float(sh(f"magick {path} -format '%[fx:standard_deviation]' info:").strip())
                    if spread > 0.005:
                        if not still:
                            notes.append(f"{name}: {output} still changing after {frames} frames")
                        break
            if time.monotonic() > deadline:
                blank = f", blank (spread {spread})" if spread is not None and spread <= 0.005 else ""
                raise AssertionError(f"{name}: {ns or output} not drawn after {timeout}s ({n} pixels changed{blank})")
            prev = h
            time.sleep(settle)
        return path

    notes = []

    def close_with_escape(ns, tries=3):
        """Escape closes the panel; a second one is noted (focus lost while it pixelated in)."""
        for i in range(tries):
            keys("key", "escape")
            try:
                wait_layer(ns, timeout=60, gone=True)
                if i:
                    notes.append(f"{ns}: closed after {i + 1} presses of Escape")
                return
            except AssertionError:
                continue
        raise AssertionError(f"{ns} still mapped after {tries} presses of Escape")

    # HECATE_E2E_STEPS=bar,lock,... (in the driver's environment) runs only those steps.
    only = {s for s in os.environ.get("HECATE_E2E_STEPS", "").split(",") if s}

    def step(name, fn):
        if only and name not in only:
            print(f"SKIP {name}")
            return
        start = time.monotonic()
        try:
            fn()
            print(f"PASS {name} ({time.monotonic() - start:.0f}s)")
        except Exception as e:
            print(f"FAIL {name}: {e}")
            failures.append(f"{name}: {e}")
            try:
                shot(f"failed-{name}", settle=1, timeout=10)
            except Exception:
                pass
            recover(name)
        timings[name] = round(time.monotonic() - start)

    # What is always up; anything else left mapped after a failed step is in the next one's way.
    RESIDENT = {"hecate-shell:background", "hecate-shell:bar", "hecate-shell:claudeToasts", "hecate-shell:notificationPopup"}

    def recover(name):
        left = sorted({l.get("namespace") for l in layers()} - RESIDENT)
        if not left:
            return
        notes.append(f"{name}: left {left} mapped; restarting the shell for the next steps")
        sh("systemctl --user restart hecate-shell-e2e")
        wait_layer("hecate-shell:bar", "headless-1", timeout=600)

    # --- hecate and the shell --------------------------------------------------------------
    sh("systemctl --user start hecate-e2e")
    machine.wait_until_succeeds("ls /run/user/1000/wayland-?", timeout=300)
    machine.wait_until_succeeds("ls /run/user/1000/hecate.*.sock", timeout=60)
    disp = machine.succeed("basename $(ls /run/user/1000/wayland-? | head -1)").strip()
    sock = machine.succeed("ls /run/user/1000/hecate.*.sock | head -1").strip()
    machine.succeed(
        f"echo 'export WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock} "
        "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus' > " + ENV
    )
    machine.succeed(f"chmod 644 {ENV}")
    print(sh("hecate msg outputs"))
    # The generated config is valid, shell binds included.
    binds = json.loads(sh("hecate msg --json binds"))
    assert any(b.get("source") == "shell" for b in binds), "no shell binds in the config"

    sh("mkdir -p ~/.config/illogical-impulse ~/.local/state/quickshell/user")
    machine.succeed("install -o alice -m 644 ${shellConfig "free" "blobs"} /home/alice/.config/illogical-impulse/config.json")
    # No desktop widgets until their own steps: each change on the desk redraws it whole, which
    # under TCG keeps the shell busy enough that a panel waits minutes for its first frame.
    machine.succeed("install -o alice -m 644 ${noWidgets} /home/alice/.local/state/quickshell/user/desktop-widgets.json")
    sh(f"systemctl --user set-environment WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock} XDG_SESSION_ID={session} XDG_CURRENT_DESKTOP=hecate")
    sh("systemctl --user start e2e-fakes")

    shell_start = time.monotonic()
    sh("systemctl --user start hecate-shell-e2e")

    def bar_everywhere():
        wait_layer("hecate-shell:bar", "headless-1", timeout=600)
        wait_layer("hecate-shell:bar", "headless-2", timeout=120)
        timings["shell start to bar on both outputs (TCG)"] = round(time.monotonic() - shell_start)
        msg("--native")
        # One bar per output, not a stray second one (R3 #1).
        bars = [l for l in layers() if l.get("namespace") == "hecate-shell:bar"]
        assert len(bars) == 2, f"expected one bar per output, got {bars}"
        wait_layer("hecate-shell:background", "headless-1", timeout=300)
        shot("bar-headless-1", "headless-1", settle=10)
        shot("bar-headless-2", "headless-2", settle=10)

    step("bar", bar_everywhere)

    # Each step: `base = frame()` before it acts, so its screenshot waits until the panel shows.

    # --- notifications ---------------------------------------------------------------------
    def notification():
        base = frame()
        # critical: it stays until dismissed, however slow the run
        sh("notify-send -u critical -a Battery 'Battery low' '10% left'")
        wait_layer("hecate-shell:notificationPopup", timeout=120)
        shot("notification-popup", before=base, ns="hecate-shell:notificationPopup")
        sh("notify-send -a Discord Lena 'are you coming to the thing tonight?'")
        sh("notify-send -u low -a Syncthing 'Sync finished' '12 files updated'")

    step("notification", notification)

    # --- OSD (it hides by itself after a moment: its screenshot is best effort) -------------
    def osd():
        base = frame()
        msg("osdVolume", "trigger")
        wait_layer("hecate-shell:onScreenDisplay", timeout=120)
        try:
            shot("osd", before=base, ns="hecate-shell:onScreenDisplay", settle=1, timeout=30)
        except AssertionError as e:
            notes.append(f"osd: no screenshot while it showed ({e})")

    step("osd", osd)

    # --- launcher (bind Mod+A), typed into, launches foot ------------------------------------
    def launcher():
        before = len(json.loads(sh("hecate msg --json windows")))
        base = frame()
        keys("down", "super"); keys("key", "a"); keys("up", "super")
        wait_layer("hecate-shell:launcher", timeout=120)
        opened = shot("launcher-open", before=base, ns="hecate-shell:launcher")
        keys("type", "foot")
        shot("launcher-typed", before=opened, ns="hecate-shell:launcher", min_px=200)
        keys("key", "enter")
        wait_layer("hecate-shell:launcher", timeout=120, gone=True)
        wait_windows(before + 1)

    step("launcher", launcher)

    # --- what the launcher started outlives the shell (a crash, then a restart) ------------------
    def launcher_survives():
        pid = sh("pgrep -n -x foot").strip()
        cgroup = sh(f"cat /proc/{pid}/cgroup")
        assert "hecate-shell-e2e" not in cgroup and "app-hecate_shell-foot-" in cgroup, cgroup
        windows = len(json.loads(sh("hecate msg --json windows")))
        sh("systemctl --user kill -s SIGKILL hecate-shell-e2e")
        sh("while systemctl --user is-active -q hecate-shell-e2e; do sleep 1; done", timeout=120)
        time.sleep(3)
        sh(f"kill -0 {pid}")
        assert len(json.loads(sh("hecate msg --json windows"))) == windows, "a window went with the shell"
        sh("systemctl --user reset-failed hecate-shell-e2e || true")
        sh("systemctl --user restart hecate-shell-e2e")
        wait_layer("hecate-shell:bar", "headless-1", timeout=600)
        sh(f"kill -0 {pid}")

    step("launcher-survives", launcher_survives)

    # Two windows for Alt+Tab, whether or not the launcher step opened one.
    for i in range(2 - len(json.loads(sh("hecate msg --json windows")))):
        sh(f"systemd-run --user --collect --unit e2e-foot-{i + 2} foot --title second-{i}")
    wait_windows(2)

    # --- Alt+Tab (compositor-side, through the shell's binds) ----------------------------------
    def alt_tab():
        focused = sh("hecate msg --json focused-window | jq -r .id").strip()
        base = frame()
        keys("down", "alt"); keys("key", "tab")
        shot("alt-tab", before=base)
        keys("up", "alt")
        time.sleep(3)
        now = sh("hecate msg --json focused-window | jq -r .id").strip()
        assert now != focused, f"Alt+Tab left the focus on window {focused}"

    step("alt-tab", alt_tab)

    def simple(name, ns, open_args, close_args=None, settle=3):
        """Open a panel over IPC, screenshot it, close it (IPC or Escape)."""
        base = frame()
        msg(*open_args)
        wait_layer(ns, timeout=120)
        shot(name, before=base, ns=ns, settle=settle)
        if close_args:
            msg(*close_args)
            wait_layer(ns, timeout=120, gone=True)
        else:
            close_with_escape(ns)

    step("session", lambda: simple("session", "hecate-shell:session", ["session", "open"]))

    # --- quick panel, its tabs, the notifications list and a list -----------------------------
    def quick():
        base = frame()
        msg("sidebarRight", "open")
        wait_layer("hecate-shell:sidebarRight", timeout=120)
        h = shot("quick-notifications", before=base, ns="hecate-shell:sidebarRight")
        for name, args in [
            ("quick-todo", ["quickPanel", "tab", "todo"]),
            ("quick-timer", ["quickPanel", "tab", "timer"]),
            ("quick-list-sink", ["quickPanel", "list", "sink"]),
        ]:
            msg(*args)
            h = shot(name, before=h, ns="hecate-shell:sidebarRight", min_px=500)
        msg("sidebarRight", "close")
        wait_layer("hecate-shell:sidebarRight", timeout=120, gone=True)

    step("quick", quick)

    # --- media (fake MPRIS), equalizer, updater (stand-in update-cakeos) -----------------------
    step("media", lambda: simple("media", "hecate-shell:mediaControls", ["mediaControls", "open"], ["mediaControls", "close"]))
    step("equalizer", lambda: simple("equalizer", "hecate-shell:equalizer", ["equalizer", "open"], ["equalizer", "close"]))
    step("updater", lambda: simple("updater", "hecate-shell:cakeosUpdater", ["cakeosUpdater", "open"], settle=6))

    # --- Claude panels (stand-in bridge with four sessions and a pending request) ---------------
    def claude():
        wait_layer("hecate-shell:claudeToasts", timeout=180)
        shot("claude-permission-toast", settle=5)
        simple("claude-sessions", "hecate-shell:claudeSessions", ["claudeSessions", "open"])
        base = frame()
        msg("claudeAsk", "open")
        wait_layer("hecate-shell:claudeAsk", timeout=120)
        h = shot("claude-ask", before=base, ns="hecate-shell:claudeAsk")
        keys("type", "what does ls do here")
        keys("key", "enter")
        shot("claude-ask-answer", before=h, ns="hecate-shell:claudeAsk", settle=8, min_px=500)
        close_with_escape("hecate-shell:claudeAsk")
        # Nothing answered the permission request on its own.
        answered = machine.execute("grep -h decide /tmp/e2e-bridge.log")[1]
        assert not answered.strip(), f"the shell answered a Claude request by itself: {answered}"

    step("claude", claude)

    # --- settings (a few pages) ------------------------------------------------------------
    def settings():
        base = frame()
        msg("settings", "open")
        wait_layer("hecate-shell:settings", timeout=120)
        h = shot("settings-home", before=base, ns="hecate-shell:settings")
        for page in ("general", "bar", "desktop", "displays", "about"):
            msg("settings", "page", page)
            h = shot(f"settings-{page}", before=h, ns="hecate-shell:settings", min_px=500)
        msg("settings", "close")
        wait_layer("hecate-shell:settings", timeout=120, gone=True)

    step("settings", settings)

    # --- share picker (no portal: the question Crossroads asks, from `hecate-shell msg`) --------
    def share():
        base = frame()
        q = '{"id": "/e2e/share", "kind": "screencast", "app_name": "e2e", "monitors": true, "windows": true, "multiple": true, "cursor": "embedded", "persist": 2, "again": ""}'
        # `portal ask` holds its connection until the person answers: leave it in the background.
        sh("(hecate-shell msg portal ask " + shlex.quote(q) + " > /tmp/e2e-share-answer 2>&1 &)")
        wait_layer("hecate-shell:share", timeout=120)
        shot("share-picker", before=base, ns="hecate-shell:share", settle=5)
        close_with_escape("hecate-shell:share")
        # Escape is "cancelled by the person": response 1.
        sh("for i in $(seq 50); do grep -q 'response.:1' /tmp/e2e-share-answer && break; sleep 0.2; done; grep -q 'response.:1' /tmp/e2e-share-answer")

    step("share", share)

    # --- region selector ---------------------------------------------------------------------
    step("region", lambda: simple("region-selector", "hecate-shell:region", ["region", "screenshot"], settle=5))

    # --- polkit: a check for alice's tty1 shell, answered in the shell's dialog ----------------
    # pkcheck asks for org.freedesktop.policykit.exec (auth_admin: alice is in wheel) on behalf
    # of the tty1 login shell, so polkitd hands the request to the agent of that session: ours.
    def polkit():
        machine.succeed("rm -f /tmp/e2e-pkcheck.rc")
        pid = machine.succeed("pgrep -u alice -t tty1 | head -1").strip()
        base = frame()
        machine.succeed(
            "systemd-run --collect --unit e2e-pkcheck sh -c "
            + shlex.quote(
                f"${pkgs.polkit.bin}/bin/pkcheck --action-id org.freedesktop.policykit.exec --process {pid} "
                "--allow-user-interaction; echo $? > /tmp/e2e-pkcheck.rc"
            )
        )
        wait_layer("hecate-shell:polkit", timeout=180)
        h = shot("polkit-dialog", before=base, ns="hecate-shell:polkit")
        keys("type", "wrong")
        keys("key", "enter")
        shot("polkit-wrong", before=h, ns="hecate-shell:polkit", settle=5, min_px=200)
        machine.fail("test -e /tmp/e2e-pkcheck.rc")
        keys("type", PASSWORD)
        # the field's dots before Enter: as many as the password has letters
        shot("polkit-typed", settle=5)
        keys("key", "enter")
        machine.wait_until_succeeds("test -e /tmp/e2e-pkcheck.rc", timeout=180)
        rc = machine.succeed("cat /tmp/e2e-pkcheck.rc").strip()
        assert rc == "0", f"pkcheck answered {rc} after the right password"
        wait_layer("hecate-shell:polkit", timeout=120, gone=True)

    step("polkit", polkit)

    # --- desktop widgets: on the default blob desktop, then on a wallpaper, in both forms ------
    config_file = "/home/alice/.config/illogical-impulse/config.json"
    state_file = "/home/alice/.local/state/quickshell/user/desktop-widgets.json"

    def use(src, dst):
        machine.succeed(f"install -o alice -m 644 {src} {dst}")

    def clear_windows():
        for _ in json.loads(sh("hecate msg --json windows")):
            sh("hecate msg close || true")
            time.sleep(2)

    # Each widget shot waits for the desk to change by 20000 pixels from the one before: under
    # TCG the desk is redrawn minutes after the file or config changes, and a fixed sleep took
    # the old desk for the new one.
    def widgets_on_blobs():
        clear_windows()
        use("${noWidgets}", state_file)
        bare = shot("desktop-blobs-no-widgets", settle=8)
        use("${widgetState}", state_file)
        try:
            shot("widgets-free-blobs", before=bare, settle=8, min_px=20000, timeout=600)
        except AssertionError as e:
            raise AssertionError(f"the widgets don't show on the blob desktop (all of them turned on): {e}")

    step("widgets-blobs", widgets_on_blobs)

    def wallpaper_shown(timeout=600):
        """Until the picture's teal bottom-left corner shows: the blobs go well before it does."""
        deadline = time.monotonic() + timeout
        while True:
            path = frame()
            px = sh(f"magick {path} -format '%[fx:int(255*p{{4,1075}}.g)] %[fx:int(255*p{{4,1075}}.b)]' info:").split()
            if int(px[0]) > 90 and int(px[1]) > 110:
                return
            assert time.monotonic() < deadline, f"the wallpaper isn't shown after {timeout}s (corner g,b = {px})"
            time.sleep(8)

    def widgets_on_wallpaper():
        clear_windows()
        sh("magick -size 1920x1080 gradient:'#26233a-#31748f' ~/wall.png")
        base = frame()
        use("${shellConfig "free" "wallpaper"}", config_file)
        wallpaper_shown()
        free = shot("widgets-free", before=base, settle=8, min_px=20000, timeout=600)
        use("${shellConfig "window" "wallpaper"}", config_file)
        window = shot("widgets-window", before=free, settle=8, min_px=20000, timeout=600)
        use("${shellConfig "free" "wallpaper"}", config_file)
        again = shot("widgets-free-again", before=window, settle=8, min_px=20000, timeout=600)
        # The widgets off again, as before these steps: their redraws keep the shell busy
        # enough under TCG that the wallpaper selector took over 120 s to pixelate out (45 s
        # without them), and the lock screen waits on them too.
        use("${noWidgets}", state_file)
        shot("widgets-off", before=again, settle=8, min_px=20000, timeout=600)
        # the wallpaper selector's step goes on in wallpaper mode, then puts the blobs back

    step("widgets-wallpaper", widgets_on_wallpaper)

    # --- wallpaper selector: ~/Pictures/Wallpapers, Right and Enter apply the second picture ---
    def wallpaper_selector():
        sh("mkdir -p ~/Pictures/Wallpapers")
        for i, c in enumerate(["#26233a-#31748f", "#191724-#eb6f92", "#1f1d2e-#f6c177"]):
            sh(f"magick -size 640x360 gradient:'{c}' ~/Pictures/Wallpapers/wall-{i + 1}.png; touch -d '-{i + 1} hours' ~/Pictures/Wallpapers/wall-{i + 1}.png")
        # The selector opens only in wallpaper mode (`wallpaperSelector toggle`'s QML gate).
        # (the widgets step left it on; run alone, it needs the picture that step makes)
        if sh(f"jq -r .background.mode {config_file}").strip() != "wallpaper":
            sh("[ -f ~/wall.png ] || magick -size 1920x1080 gradient:'#26233a-#31748f' ~/wall.png")
            use("${shellConfig "free" "wallpaper"}", config_file)
            wallpaper_shown()
        base = frame()
        msg("wallpaperSelector", "toggle")
        wait_layer("hecate-shell:wallpaperSelector", timeout=120)
        shot("wallpaper-selector", before=base, ns="hecate-shell:wallpaperSelector", settle=5)
        # newest first (sortMode `time`): wall-1, then wall-2
        keys("key", "right")
        keys("key", "enter")
        deadline = time.monotonic() + 120
        while not sh(f"jq -r .background.wallpaperPath {config_file}").strip().endswith("/wall-2.png"):
            assert time.monotonic() < deadline, "Enter in the selector did not apply the second picture"
            time.sleep(2)
        # closeAfterSelection
        wait_layer("hecate-shell:wallpaperSelector", timeout=120, gone=True)
        use("${shellConfig "free" "blobs"}", config_file)

    step("wallpaper-selector", wallpaper_selector)

    # --- iCloud Photos and the greeter sync: no UI, their IPC and the command they run ---------
    def photos_and_greeter():
        # No album configured: inactive, with QML's keys.
        status = json.loads(msg("icloudPhotos", "status"))
        assert sorted(status) == ["active", "album", "appleId", "count", "message", "status"], status
        assert status["active"] is False, status
        # The shell shared the login screen's look at start (the stand-in logs each run), and
        # nothing but `sync --json` with no user data in the arguments.
        machine.wait_until_succeeds("test -s /tmp/e2e-greetd.log", timeout=120)
        runs = machine.succeed("cat /tmp/e2e-greetd.log").splitlines()
        assert runs and all(r == "sync --json" for r in runs), runs

    step("photos-greeter", photos_and_greeter)

    # --- lock screen: lock, a wrong password, the right one --------------------------------
    def lock():
        base = frame()
        msg("lock", "activate")
        deadline = time.monotonic() + 180
        while not locked():
            assert time.monotonic() < deadline, "lock activate did not lock the session"
            time.sleep(2)
        h = shot("lock", before=base, settle=5)
        shot("lock-headless-2", "headless-2", settle=5)
        keys("type", "wrongpass")
        keys("key", "enter")
        shot("lock-wrong", before=h, settle=5, min_px=200)
        assert locked(), "a wrong password unlocked the screen"
        keys("type", PASSWORD)
        keys("key", "enter")
        deadline = time.monotonic() + 180
        while locked():
            assert time.monotonic() < deadline, "the right password did not unlock"
            time.sleep(2)
        shot("unlocked", settle=4)

    step("lock", lock)

    # --- the journal -----------------------------------------------------------------------
    def journal():
        sh("systemctl --user is-active hecate-shell-e2e")
        log = re.sub(r"\x1b\[[0-9;]*m", "", sh("journalctl --user -u hecate-shell-e2e --no-pager -o cat"))
        panics = [l for l in log.splitlines() if "panicked" in l]
        errors = [l for l in log.splitlines() if re.search(r"\bERROR\b", l)]
        print("\n".join(log.splitlines()[-200:]))
        assert not panics, "the shell panicked:\n" + "\n".join(panics)
        assert not errors, "the shell logged errors:\n" + "\n".join(errors)

    step("journal", journal)

    rss = sh("grep -E '^(VmRSS|VmHWM)' /proc/$(systemctl --user show -p MainPID --value hecate-shell-e2e)/status || true")
    print(rss)
    machine.succeed(f"echo {shlex.quote(json.dumps(timings))} > /tmp/shots/timings.json; chmod -R a+r /tmp/shots")
    machine.copy_from_machine("/tmp/shots", "")
    print(f"timings: {json.dumps(timings, indent=1)}")
    print(f"total {time.monotonic() - t0:.0f}s")
    print("notes:\n" + "\n".join(notes))
    assert not failures, "failed steps:\n" + "\n".join(failures)
  '';
}
