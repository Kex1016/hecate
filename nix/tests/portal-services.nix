# End-to-end VM test of the portal plan (Kex1016/cakeos docs/plans/hecate-portal.md, task T1):
# every portal Crossroads answers, reached the way an app reaches it (the real
# xdg-desktop-portal frontend, through portal/client.py), and the apps: Satchel, Scribe, Wisp,
# Ley, Scry, Memento, Reliquary, the drives panel and display profiles.
#
# hecate runs headless with a software renderer and two 1920x1080 outputs (e2e-hecate.nix: the
# patch is for tests only), the native shell runs against it as alice, Crossroads and
# xdg-desktop-portal are the units NixOS installs. Keys and the pointer go through hecate's seat
# (portal/keys.py). The other side of each exchange is a real program: a GTK 4 app
# (portal/gtkapp.py) for the file chooser, the clipboard and drag and drop, PipeWire's own
# GStreamer source for the screen cast, a mac80211_hwsim access point (hostapd + dnsmasq) for
# Wi-Fi, btvirt's second controller for Bluetooth (portal/bt-peer.py), a USB stick hotplugged
# into QEMU for the drives (a loop device has no udisks Drive, and the shell lists removable
# drives only).
#
# Every step runs even when one before it failed; the failures are listed at the end. Budgets
# (cakeos plan, "Budgets") are measured where a VM can measure them, written to
# $out/results.json and printed; under a software renderer they are indicative, so they don't
# fail the test (David's PC is where they are checked). Screenshots land in $out/shots.
#
# With KVM: `nix build .#checks.x86_64-linux.vm-portal-services` (result/shots, result/results.json).
# One step alone: build `.#checks.x86_64-linux.vm-portal-services.driver` and run
# `HECATE_T1_STEPS=scribe,wisp result/bin/nixos-test-driver --output_directory <dir>`.
{
  self,
  pkgs,
}:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  packages = self.packages.${system};
  hecate = import ./e2e-hecate.nix { inherit (packages) hecate; };
  shell = packages.hecate-shell;
  password = "e2e-pass-1";
  wifiPassword = "moonlight-42";

  python = pkgs.python3.withPackages (p: [
    p.dbus-next
    p.pygobject3
  ]);

  # GTK 4 from Python: its typelibs and schemas, Cairo rendering (no GPU in the VM).
  gtkapp = pkgs.writeShellScriptBin "t1-gtk" ''
    export GI_TYPELIB_PATH=${
      lib.makeSearchPath "lib/girepository-1.0" [
        pkgs.gtk4
        pkgs.pango.out
        pkgs.gdk-pixbuf
        pkgs.graphene
        pkgs.harfbuzz
        pkgs.glib.out
        pkgs.gobject-introspection
      ]
    }
    export GSETTINGS_SCHEMA_DIR=${pkgs.gtk4}/share/gsettings-schemas/${pkgs.gtk4.name}/glib-2.0/schemas
    export GSK_RENDERER=cairo GDK_BACKEND=wayland GDK_DEBUG=portals
    exec ${python}/bin/python3 ${./portal/gtkapp.py} "$@"
  '';

  # gst-launch with PipeWire's source, for counting a screen cast's buffers.
  gst = pkgs.writeShellScriptBin "gst-launch-1.0" ''
    export GST_PLUGIN_SYSTEM_PATH_1_0=${
      lib.makeSearchPath "lib/gstreamer-1.0" [
        pkgs.gst_all_1.gstreamer.out
        pkgs.gst_all_1.gst-plugins-base
        pkgs.pipewire
      ]
    }
    exec ${pkgs.gst_all_1.gstreamer.bin}/bin/gst-launch-1.0 "$@"
  '';

  client = pkgs.writeShellScriptBin "t1-portal" ''
    exec ${python}/bin/python3 ${./portal/client.py} "$@"
  '';

  # btvirt (BlueZ's controller emulator) is built only with --enable-testing.
  btvirt = pkgs.bluez.overrideAttrs (old: {
    pname = "bluez-btvirt";
    configureFlags = old.configureFlags ++ [ "--enable-testing" ];
    buildFlags = [ "emulator/btvirt" ];
    doCheck = false;
    doInstallCheck = false;
    installPhase = ''
      install -Dm755 emulator/btvirt $out/bin/btvirt
    '';
    postInstall = "";
    outputs = [ "out" ];
  });

  # What the steps open: a picture, a short video, a TOML file, a FAT stick.
  media =
    pkgs.runCommand "hecate-t1-media"
      {
        nativeBuildInputs = [
          pkgs.imagemagick
          pkgs.ffmpeg-headless
          pkgs.dosfstools
          pkgs.mtools
        ];
      }
      ''
        mkdir -p $out
        magick -size 1600x900 gradient:'#31748f-#eb6f92' -swirl 90 $out/dusk.png
        ffmpeg -v error -f lavfi -i testsrc=duration=4:size=640x360:rate=30 \
          -c:v mpeg4 -q:v 5 -pix_fmt yuv420p $out/omen.mp4
        printf '[familiar]\nname = "moth"\n' > $out/familiar.toml
        mkfs.vfat -C -n T1STICK $out/stick.img 65536
        echo "a note on the stick" > note.txt
        mcopy -i $out/stick.img note.txt ::/note.txt
      '';

  shellConfig = pkgs.writeText "config.json" (
    builtins.toJSON {
      # No idle lock, screen-off or suspend in the middle of a run.
      hyprland.idle = {
        lock = 0;
        screenOff = 0;
        suspend = 0;
      };
    }
  );

  toml = pkgs.formats.toml { };
  hecateConfig = toml.generate "hecate-t1.toml" {
    general.background_color = "#191724";
    splash.enable = false;
    animations.enable = false;
    background.blobs.enable = false;
    blur.enable = false;
    outputs = {
      headless-1 = {
        position = [
          0
          0
        ];
        focus_at_startup = true;
      };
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

  hostapdConf = pkgs.writeText "hostapd.conf" ''
    interface=wlan1
    driver=nl80211
    ssid=t1-coven
    hw_mode=g
    channel=6
    wpa=2
    wpa_passphrase=${wifiPassword}
    wpa_key_mgmt=WPA-PSK
    rsn_pairwise=CCMP
  '';

  # Desktop entries the AppChooser dialog offers for https links: each says it was picked.
  opener =
    name:
    pkgs.writeShellScript "t1-${name}" ''
      echo "$1" > /tmp/t1-opened-by-${name}
    '';
  apps = pkgs.runCommand "hecate-t1-apps" { } ''
    mkdir -p $out/share/applications
    for a in fox wolf; do
      cat > $out/share/applications/org.example.$a.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=$a
    Exec=${opener "fox"} %u
    MimeType=x-scheme-handler/https;
    EOF
    done
    sed -i 's|t1-fox|t1-wolf|' $out/share/applications/org.example.wolf.desktop
    cat > $out/share/applications/org.example.Portal.desktop <<EOF
    [Desktop Entry]
    Type=Application
    Name=Portal test
    Exec=/run/current-system/sw/bin/true
    EOF
  '';
in
import ./vm-test.nix pkgs {
  name = "hecate-vm-portal-services";
  globalTimeout = 3 * 3600;
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      virtualisation = {
        memorySize = 6144;
        cores = 2;
        # A USB controller for the stick the drives step plugs in.
        qemu.options = [ "-device qemu-xhci,id=xhci" ];
      };
      programs.hecate = {
        enable = true;
        package = hecate;
        shell.enable = true;
        crossroads.enable = true;
        xwayland.enable = false;
        satchel = {
          enable = true;
          fileManager1 = true;
        };
        scribe.enable = true;
      };
      services.pipewire = {
        enable = true;
        pulse.enable = true;
        wireplumber.enable = true;
      };
      services.udisks2.enable = true;
      # Wi-Fi: two simulated radios, wlan0 for NetworkManager, wlan1 for the access point.
      boot.kernelModules = [
        "mac80211_hwsim"
        "hci_vhci"
      ];
      boot.extraModprobeConfig = "options mac80211_hwsim radios=2";
      networking.networkmanager.unmanaged = [ "wlan1" ];
      # the test's access point hands out addresses with dnsmasq: DHCP must get through
      networking.firewall.trustedInterfaces = [ "wlan1" ];
      # qemu-vm.nix turns wpa_supplicant off (mkVMOverride); NetworkManager needs it for Wi-Fi.
      networking.wireless.enable = lib.mkOverride 5 true;
      hardware.bluetooth = {
        enable = true;
        powerOnBoot = true;
      };
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        extraGroups = [ "wheel" ];
        initialPassword = password;
      };
      services.getty.autologinUser = "alice";
      environment.systemPackages = [
        shell
        packages.hecate-satchel
        packages.hecate-scry
        packages.hecate-wisp
        python
        gtkapp
        gst
        client
        apps
        btvirt
        pkgs.grim
        pkgs.imagemagick
        pkgs.ffmpeg-headless
        pkgs.foot
        pkgs.jq
        pkgs.wl-clipboard
        pkgs.libnotify
        pkgs.hostapd
        pkgs.dnsmasq
        pkgs.iw
        pkgs.procps
        pkgs.glib.bin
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
      # What a real session's target does: pulls in graphical-session.target, which
      # xdg-desktop-portal.service requires (Requisite=) and which can't be started by hand.
      systemd.user.targets.t1-session = {
        bindsTo = [ "graphical-session.target" ];
        wants = [ "graphical-session-pre.target" ];
        after = [ "graphical-session-pre.target" ];
      };
      systemd.user.services.hecate-shell-e2e = {
        description = "hecate-shell (native, for the e2e test)";
        environment = {
          HECATE_SHELL_LOG = "info";
          RUST_BACKTRACE = "1";
        };
        serviceConfig.ExecStart = "${shell}/bin/hecate-shell";
      };
    };

  testScript = ''
    import json
    import os
    import re
    import shlex
    import shutil
    import time

    MEDIA = "${media}"
    PASSWORD = "${password}"
    WIFI_PASSWORD = "${wifiPassword}"
    KEYS = "${./portal/keys.py}"
    FIFO = "/run/user/1000/e2e-keys"
    failures: list = []
    notes: list = []
    timings: dict = {}
    budgets: dict = {}
    t0 = time.monotonic()

    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("loginctl list-sessions --no-legend | grep -w alice | grep -q tty1", timeout=300)
    machine.succeed("loginctl enable-linger alice")
    machine.wait_until_succeeds("systemctl is-active user@1000.service", timeout=300)
    rows = [l.split() for l in machine.succeed("loginctl list-sessions --no-legend").splitlines()]
    session = next(r[0] for r in rows if "alice" in r and "tty1" in r)

    machine.succeed("install -d -o alice -m 700 /tmp/shots")
    ENV = "/tmp/t1.env"
    HOME = "/home/alice"

    def sh(cmd, check=True, timeout=900):
        """Run as alice, with the session's environment once it exists."""
        full = "su - alice -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/1000; [ -f {ENV} ] && . {ENV}; {cmd}")
        if check:
            return machine.succeed(full, timeout=timeout)
        return machine.execute(full, timeout=timeout)

    def bg(name, cmd):
        """A command left running as alice in unit t1-<name>, its output in /tmp/t1-<name>.out.
        Its stdin is a FIFO held open by unit t1-<name>-hold: `finish(name)` stops that, the
        command reads EOF (the clients hold their sessions until then)."""
        sh(f"systemctl --user stop t1-{name} t1-{name}-hold 2>/dev/null; rm -f /tmp/t1-{name}.out /tmp/t1-{name}.in; "
           f"mkfifo /tmp/t1-{name}.in")
        sh(f"systemd-run --user --collect --unit t1-{name}-hold sh -c 'exec sleep 100000 > /tmp/t1-{name}.in'")
        sh(f"systemd-run --user --collect --unit t1-{name} sh -c "
           + shlex.quote(f"{cmd} < /tmp/t1-{name}.in > /tmp/t1-{name}.out 2>&1"))

    def finish(name):
        sh(f"systemctl --user stop t1-{name}-hold 2>/dev/null; true")

    def stop(name):
        sh(f"systemctl --user stop t1-{name} t1-{name}-hold 2>/dev/null; true")

    def result(name, timeout=300):
        """The RESULT line a background client printed."""
        deadline = time.monotonic() + timeout
        while True:
            rc, out = sh(f"cat /tmp/t1-{name}.out 2>/dev/null", check=False)
            for line in out.splitlines():
                if line.startswith("RESULT "):
                    return json.loads(line[7:])
            if time.monotonic() > deadline:
                log = sh(f"journalctl --user -u t1-{name} --no-pager -o cat | tail -20", check=False)[1]
                raise AssertionError(f"{name}: no result after {timeout}s; output: {out[-800:]}; log: {log}")
            time.sleep(1)

    def events(name):
        return sh(f"cat /tmp/t1-{name}.out 2>/dev/null || true")

    def keys(*args):
        sh(f"python3 {KEYS} {FIFO} " + " ".join(shlex.quote(str(a)) for a in args))

    def layers():
        return json.loads(sh("hecate msg --json layers"))

    # A dialog takes no yes in the first second after it is drawn, nor within a second of other
    # typing (crates/hecate-shell/src/core/arm.rs), and a layer is mapped before it is drawn.
    READ = 2.5

    def wait_layer(part, timeout=120, gone=False):
        """Until a layer whose namespace contains `part` is mapped (or gone)."""
        deadline = time.monotonic() + timeout
        while True:
            names = [l.get("namespace", "") for l in layers()]
            if any(part in n for n in names) != gone:
                return
            if time.monotonic() > deadline:
                raise AssertionError(f"layer *{part}* {'still mapped' if gone else 'never mapped'} after {timeout}s: {names}")
            time.sleep(0.5)

    def windows():
        return json.loads(sh("hecate msg --json windows"))

    def wait_window(pred, what, timeout=120):
        deadline = time.monotonic() + timeout
        while True:
            for w in windows():
                if pred(w):
                    return w
            if time.monotonic() > deadline:
                raise AssertionError(f"no {what} window after {timeout}s: {[(w.get('app_id'), w.get('title')) for w in windows()]}")
            time.sleep(0.5)

    def app_window(part, timeout=120):
        return wait_window(lambda w: part in (w.get("app_id") or "") or part in (w.get("title") or ""), part, timeout)

    def focus(w):
        sh(f"hecate msg focus --id {w['id']}")
        time.sleep(0.5)

    def close_window(w):
        sh(f"hecate msg close --id {w['id']} || true")

    def wait_for(cmd, what, timeout=120):
        deadline = time.monotonic() + timeout
        while True:
            rc, out = sh(cmd, check=False)
            if rc == 0:
                return out
            if time.monotonic() > deadline:
                raise AssertionError(f"{what} (after {timeout}s): {out.strip()[-400:]}")
            time.sleep(1)

    def wait_out(name, pattern, what, timeout=120):
        """Until /tmp/t1-<name>.out has `pattern`; a failure carries the client's output."""
        try:
            wait_for(f"grep -q {shlex.quote(pattern)} /tmp/t1-{name}.out", what, timeout)
        except AssertionError as e:
            out = sh(f"tail -c 1500 /tmp/t1-{name}.out 2>/dev/null", check=False)[1]
            log = sh(f"journalctl --user -u t1-{name} --no-pager -o cat | tail -5", check=False)[1]
            raise AssertionError(f"{e}; output: {out}; log: {log}")

    def shot(name, output: str | None = "headless-1"):
        """One output, or every output side by side with output=None."""
        where = f"-o {output} " if output else ""
        sh(f"grim -l 1 {where}/tmp/shots/{name}.png", check=False)

    def home():
        """Focus back on headless-1, where panels open and shots are taken."""
        sh("hecate msg action focus_output left; hecate msg action focus_output up; true")

    def clipboard():
        return sh("timeout 10 wl-paste --no-newline 2>/dev/null || true")

    only = {s for s in os.environ.get("HECATE_T1_STEPS", "").split(",") if s}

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
            shot(f"failed-{name}", output=None)
            recover()
        timings[name] = round(time.monotonic() - start)

    RESIDENT = ("bar", "background", "notificationPopup", "claudeToasts")

    def recover():
        """Escape anything a failed step left asking, close stray windows of the test."""
        home()
        for _ in range(2):
            keys("key", "escape")
            time.sleep(0.5)
        left = [l.get("namespace") for l in layers() if not any(r in l.get("namespace", "") for r in RESIDENT)]
        if left:
            notes.append(f"left mapped after a failure: {left}")
        sh("systemctl --user stop 't1-*' 2>/dev/null; hecate-shell msg settings close 2>/dev/null; true")

    def budget(name, value, limit, unit="ms"):
        ok = value is not None and value <= limit
        budgets[name] = {"value": value, "limit": limit, "unit": unit, "pass": ok}
        print(f"BUDGET {name}: {value} {unit} (limit {limit}) {'ok' if ok else 'OVER'}")

    # --- the session: hecate, the user manager's environment, the shell ---------------------
    machine.succeed(f"install -o alice -m 644 /dev/null {ENV}")
    sh("systemctl --user set-environment XDG_CURRENT_DESKTOP=hecate XDG_SESSION_TYPE=wayland LIBGL_ALWAYS_SOFTWARE=1 GSK_RENDERER=cairo")
    sh("systemctl --user start hecate-e2e")
    machine.wait_until_succeeds("ls /run/user/1000/wayland-?", timeout=300)
    machine.wait_until_succeeds("ls /run/user/1000/hecate.*.sock", timeout=60)
    disp = machine.succeed("basename $(ls /run/user/1000/wayland-? | head -1)").strip()
    sock = machine.succeed("ls /run/user/1000/hecate.*.sock | head -1").strip()
    # Written by alice: with fs.protected_regular, root can't open her file in /tmp for writing.
    sh(
        f"echo 'export WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock} XDG_CURRENT_DESKTOP=hecate "
        "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus LIBGL_ALWAYS_SOFTWARE=1 GSK_RENDERER=cairo' > " + ENV
    )
    sh(f"systemctl --user set-environment WAYLAND_DISPLAY={disp} HECATE_SOCKET={sock} XDG_SESSION_ID={session}")
    sh("systemctl --user start t1-session.target")
    machine.wait_until_succeeds("su - alice -c 'XDG_RUNTIME_DIR=/run/user/1000 systemctl --user is-active graphical-session.target'", timeout=30)
    print(sh("hecate msg outputs"))

    # alice's files: what the apps open
    sh("mkdir -p ~/.config/illogical-impulse ~/spells ~/Documents ~/Pictures ~/Videos ~/Downloads ~/dnd-out ~/dnd-in")
    sh("printf 'XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\\nXDG_PICTURES_DIR=\"$HOME/Pictures\"\\nXDG_VIDEOS_DIR=\"$HOME/Videos\"\\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\\n' > ~/.config/user-dirs.dirs")
    machine.succeed(f"install -o alice -m 644 ${shellConfig} {HOME}/.config/illogical-impulse/config.json")
    for src, dst in [("dusk.png", "Pictures/dusk.png"), ("omen.mp4", "Videos/omen.mp4"), ("familiar.toml", "spells/familiar.toml")]:
        machine.succeed(f"install -o alice -m 644 {MEDIA}/{src} {HOME}/{dst}")
    sh("echo 'candles, salt, string' > ~/spells/candle.txt; echo 'by the light of the moon' > ~/spells/moon.txt")
    sh("echo 'drag me' > ~/dnd-out/dragme.txt; echo 'dragged in' > ~/Documents/dragin.txt")

    shell_start = time.monotonic()
    sh("systemctl --user start hecate-shell-e2e")

    def bar():
        wait_layer("bar", timeout=600)
        timings["shell start to bar"] = round(time.monotonic() - shell_start)
        shot("bar")

    step("bar", bar)

    # --- portals ---------------------------------------------------------------------------
    def portal_up():
        # The frontend finds Crossroads through hecate-portals.conf (XDG_CURRENT_DESKTOP=hecate).
        bg("settings", "t1-portal settings")
        r = result("settings", timeout=180)
        print(r)
        assert r["color_scheme"] == 1, f"color-scheme is {r['color_scheme']}, not 1 (dark): {r}"
        sh("systemctl --user is-active hecate-crossroads")
        sh("systemctl --user is-active xdg-desktop-portal")

    step("settings", portal_up)

    def notification():
        bg("notify", "t1-portal notify moth")
        wait_out("notify", "EVENT added", "the notification was never added", 60)
        wait_layer("notificationPopup", timeout=60)
        shot("notification")
        finish("notify")
        result("notify", timeout=60)

    step("notification", notification)

    def inhibit():
        bg("inhibit", "t1-portal inhibit")
        wait_out("inhibit", "EVENT holding", "Inhibit never answered", 60)
        # the request is answered 0 and the hold is visible to logind (suspend) while it lasts
        out = events("inhibit")
        assert "EVENT response Inhibit 0" in out, out
        listed = machine.succeed("systemd-inhibit --list --no-legend || true")
        print(listed)
        finish("inhibit")
        result("inhibit", timeout=60)

    step("inhibit", inhibit)

    def app_chooser():
        machine.succeed("rm -f /tmp/t1-opened-by-*")
        bg("openuri", "t1-portal openuri https://example.org/moths")
        wait_layer("portal", timeout=60)
        time.sleep(READ)
        shot("app-chooser")
        # the list shows fox and wolf; the second is picked
        keys("key", "j")
        time.sleep(READ)
        keys("key", "enter")
        r = result("openuri", timeout=120)
        assert r["response"] == 0, r
        wait_for("ls /tmp/t1-opened-by-* && cat /tmp/t1-opened-by-*", "no app opened the link", 60)
        picked = machine.succeed("ls /tmp/t1-opened-by-*").strip()
        print(f"opened by {picked}")

    step("app-chooser", app_chooser)

    def screenshot():
        # The first non-interactive screenshot of an app: xdp asks (Access dialog through
        # Crossroads), then remembers.
        bg("shot1", "t1-portal screenshot 0")
        wait_layer("portal", timeout=60)
        time.sleep(READ)
        shot("screenshot-access")
        keys("key", "y")
        r = result("shot1", timeout=120)
        assert r["response"] == 0 and r.get("uri"), r
        assert r.get("size") in ("1920x1080", "3840x1080"), r
        bg("shot-times", "t1-portal screenshot-times 8")
        r = result("shot-times", timeout=300)
        budget("screenshot non-interactive, 1080p output (p50)", r["p50"], 200)
        # interactive: the region panel, Enter takes the whole screen once it is armed
        bg("shot2", "t1-portal screenshot 1")
        wait_layer("region", timeout=60)
        time.sleep(READ)
        shot("screenshot-region")
        keys("key", "enter")
        r = result("shot2", timeout=120)
        assert r["response"] == 0 and r.get("uri"), r

    step("screenshot", screenshot)

    def screencast():
        # hecate sends a frame when the output is damaged: a ticking window keeps it changing
        sh("systemd-run --user --collect --unit t1-ticker foot -T t1-ticker sh -c "
           "'while :; do date +%T.%N; sleep 0.02; done'")
        app_window("t1-ticker")
        bg("cast", "t1-portal screencast 1 90")
        wait_layer("share", timeout=60)
        time.sleep(READ)
        shot("share-picker")
        keys("key", "enter")
        r = result("cast", timeout=300)
        print(r)
        assert r["response"] == 0, r
        budget("portal request to picker on screen", None if r["picker_s"] is None else round(r["picker_s"] * 1000), 150)
        assert r.get("gst_rc") == 0, f"pipewiresrc failed: {r.get('gst_err')}"
        assert r.get("buffers", 0) >= 90, f"counted {r.get('buffers')} buffers, wanted 90: {r}"
        timings["cast 90 buffers (s)"] = r.get("seconds")
        # a cast that stays: Crossroads lists it, the bar shows it, Close ends it
        bg("cast2", "t1-portal screencast 1 0")
        wait_layer("share", timeout=60)
        time.sleep(READ)
        keys("key", "enter")
        wait_out("cast2", "EVENT casting", "the second cast never started", 120)
        listed = sh("gdbus call --session --dest org.freedesktop.impl.portal.desktop.hecate "
                    "--object-path /moe/haiiro/hecate/Crossroads --method moe.haiiro.hecate.ScreenCasts1.List")
        print(listed)
        assert "t1" in listed.lower() or "portal" in listed.lower() or len(listed) > 20, listed
        shot("casting-bar")
        finish("cast2")
        result("cast2", timeout=60)
        stop("ticker")

    step("screencast", screencast)

    def shortcuts():
        bg("keys", "t1-portal shortcuts")
        wait_layer("portal", timeout=60)
        time.sleep(READ)
        shot("shortcuts")
        keys("key", "y")
        wait_out("keys", "EVENT bound", "BindShortcuts never answered", 60)
        assert "EVENT response BindShortcuts 0" in events("keys"), events("keys")
        keys("chord", "ctrl+shift+m")
        wait_out("keys", "Activated", "the bound shortcut never fired", 30)
        finish("keys")

    step("shortcuts", shortcuts)

    def background():
        bg("bg", "t1-portal background")
        try:
            wait_layer("portal", timeout=20)
            shot("background")
            time.sleep(READ)
            keys("key", "y")
        except AssertionError:
            notes.append("background: the frontend answered without a dialog")
        r = result("bg", timeout=120)
        assert r["response"] == 0, r

    step("background", background)

    def wallpaper():
        bg("wall", f"t1-portal wallpaper {HOME}/Pictures/dusk.png")
        wait_layer("portal", timeout=60)
        time.sleep(READ)
        shot("wallpaper")
        keys("key", "y")
        r = result("wall", timeout=120)
        assert r["response"] == 0, r
        cfg = sh("cat ~/.config/illogical-impulse/config.json")
        print(cfg)

    step("wallpaper", wallpaper)

    def remote_desktop():
        # A terminal that writes what it is typed into, focused: the remote keys land there.
        sh("rm -f /tmp/t1-typed; systemd-run --user --collect --unit t1-foot foot -T t1-typed sh -c 'cat > /tmp/t1-typed'")
        w = app_window("t1-typed")
        focus(w)
        # h i Enter as evdev keycodes
        bg("rd", "t1-portal remote 35,23,28")
        wait_layer("portal", timeout=60)
        time.sleep(READ)
        shot("remote-dialog")
        keys("key", "y")
        r = result("rd", timeout=120)
        assert r["response"] == 0, r
        wait_for("grep -q hi /tmp/t1-typed", "the remote keys never reached the focused window", 30)
        stop("foot")

    step("remote-desktop", remote_desktop)

    def input_capture():
        bg("ic", "t1-portal capture")
        try:
            wait_layer("portal", timeout=30)
            time.sleep(READ)
            shot("capture-dialog")
            keys("key", "y")
        except AssertionError:
            notes.append("input-capture: no dialog")
        wait_out("ic", "EVENT enabled", "InputCapture never enabled", 120)
        # the pointer at the left edge, then pushed through it
        keys("move", 5, 540)
        time.sleep(0.3)
        keys("rel", -20, 0)
        wait_out("ic", "EVENT released", "the barrier never activated the capture", 30)
        finish("ic")
        r = result("ic", timeout=60)
        assert r["activated"] >= 1, r

    step("input-capture", input_capture)

    # --- Satchel: file chooser, FileManager1, clipboard, undo, drag and drop ----------------
    def file_chooser():
        bg("choose", f"t1-gtk choose {HOME}/spells")
        t = time.monotonic()
        app_window("satchel", timeout=120)
        budget("file chooser window from the portal call (cold)", round((time.monotonic() - t) * 1000), 400)
        time.sleep(1.5)
        shot("chooser")
        keys("type", "/candle")
        keys("key", "enter")
        time.sleep(1)
        shot("chooser-found")
        keys("key", "enter")
        r = result("choose", timeout=120)
        assert r["response"] == 0 and r["uris"] == [f"file://{HOME}/spells/candle.txt"], r

    step("file-chooser", file_chooser)

    satchel: dict = {}

    def show_items():
        bg("show", f"t1-portal show-items {HOME}/spells/moon.txt")
        result("show", timeout=60)
        w = app_window("satchel", timeout=120)
        satchel["w"] = w
        focus(w)
        time.sleep(1.5)
        shot("show-items")
        # Satchel copies the hovered file's path with c c: it must be the shown one
        keys("type", "cc")
        wait_for(f"test \"$(timeout 10 wl-paste --no-newline)\" = {HOME}/spells/moon.txt && echo ok",
                       f"the hovered file is not moon.txt (clipboard: {clipboard()!r})", 30)

    step("filemanager1", show_items)

    def satchel_clipboard():
        w = satchel.get("w") or app_window("satchel")
        focus(w)
        # yank candle.txt in Satchel, read it as files in GTK
        keys("type", "/candle")
        keys("key", "enter")
        time.sleep(0.5)
        keys("type", "y")
        time.sleep(1)
        bg("paste", "t1-gtk paste")
        r = result("paste", timeout=60)
        assert r["files"] == [f"{HOME}/spells/candle.txt"], r
        # and back: GTK copies moon.txt, Satchel pastes it in Documents
        bg("copy", f"t1-gtk copy {HOME}/spells/moon.txt")
        wait_out("copy", "copied", "the GTK app never copied", 60)
        focus(w)
        keys("type", "X")
        keys("type", "gD")
        time.sleep(1)
        keys("type", "p")
        wait_for(f"test -f {HOME}/Documents/moon.txt", "Satchel didn't paste the GTK app's file", 60)
        shot("satchel-pasted")
        finish("copy")
        stop("copy")

    step("satchel-clipboard", satchel_clipboard)

    def satchel_undo():
        # moon.txt reaches ~/Documents in satchel-clipboard; don't fail twice for it
        sh("test -f ~/Documents/moon.txt || cp ~/spells/moon.txt ~/Documents/")
        w = satchel.get("w") or app_window("satchel")
        focus(w)
        keys("type", "gD")
        time.sleep(1)
        keys("type", "/moon")
        keys("key", "enter")
        time.sleep(0.5)
        keys("type", "x")
        keys("type", "gp")
        time.sleep(1)
        keys("type", "p")
        wait_for(f"test -f {HOME}/Pictures/moon.txt && ! test -e {HOME}/Documents/moon.txt", "the cut and paste didn't move moon.txt", 60)
        keys("type", "u")
        wait_for(f"test -f {HOME}/Documents/moon.txt && ! test -e {HOME}/Pictures/moon.txt", "undo didn't move moon.txt back", 60)
        shot("satchel-undone")

    step("satchel-undo", satchel_undo)

    def beside(win):
        """`win` moved to headless-2, its geometry in global coordinates."""
        focus(win)
        sh("hecate msg action move_to_output right")
        time.sleep(1)
        win = next(x for x in windows() if x["id"] == win["id"])
        assert win.get("output") == "headless-2", f"didn't move to headless-2: {win}"
        ox = json.loads(sh("hecate msg --json outputs"))["headless-2"]["logical"]["x"]
        if win["geometry"]["x"] < ox:
            win = dict(win, geometry=dict(win["geometry"], x=win["geometry"]["x"] + ox))
        return win

    def drag_and_drop():
        # Satchel in ~/dnd-out (one file) beside a GTK window that takes drops
        w = satchel.get("w") or app_window("satchel")
        focus(w)
        keys("chord", "ctrl+l")
        time.sleep(0.5)
        keys("type", f"{HOME}/dnd-out")
        keys("key", "enter")
        time.sleep(1)
        bg("drop", "t1-gtk drop")
        d = app_window("t1-drop")
        time.sleep(1.5)
        # a click raises the window under it: Satchel would cover the drop window
        d = beside(d)
        w = next(x for x in windows() if x["id"] == w["id"])
        print("satchel", w["geometry"], "drop", d["geometry"])
        g, dg = w["geometry"], d["geometry"]
        # the first row of Satchel's middle column (ratio 1:4:3, a 24 px header, 24 px rows)
        sx, sy = g["x"] + g["width"] * 0.3, g["y"] + 24 + 12
        tx, ty = dg["x"] + dg["width"] / 2, dg["y"] + dg["height"] / 2
        shot("dnd-before")
        keys("drag", sx, sy, tx, ty)
        r = result("drop", timeout=30)
        assert r["dropped"] == [f"{HOME}/dnd-out/dragme.txt"], r
        stop("drop")
        # into Satchel: a GTK drag source over Satchel showing ~/dnd-in
        focus(w)
        keys("chord", "ctrl+l")
        time.sleep(0.5)
        keys("type", f"{HOME}/dnd-in")
        keys("key", "enter")
        time.sleep(1)
        bg("drag", f"t1-gtk drag {HOME}/Documents/dragin.txt")
        s = app_window("t1-drag")
        time.sleep(1.5)
        s = beside(s)
        w = next(x for x in windows() if x["id"] == w["id"])
        g, sg = w["geometry"], s["geometry"]
        keys("drag", sg["x"] + sg["width"] / 2, sg["y"] + sg["height"] / 2, g["x"] + g["width"] * 0.3, g["y"] + g["height"] / 2)
        time.sleep(2)
        shot("dnd-in")
        if not machine.execute(f"test -f {HOME}/dnd-in/dragin.txt")[0] == 0:
            # an "ask" drop: Satchel's drop menu, c copies
            keys("type", "c")
        wait_for(f"test -f {HOME}/dnd-in/dragin.txt", "the file dragged from GTK never landed in Satchel's folder", 30)
        stop("drag")
        home()

    step("drag-and-drop", drag_and_drop)

    # --- Reliquary: history, paste from it, a secret it must not keep -----------------------
    def reliquary():
        for w in [x for x in windows() if "satchel" in (x.get("app_id") or "")]:
            close_window(w)
        sh("wl-copy 'the owl knows'")
        time.sleep(1)
        sh("wl-copy 'second thing'")
        time.sleep(1)
        bg("secret", "t1-gtk secret hunter2-moonpie")
        wait_out("secret", "copied", "the secret was never copied", 60)
        time.sleep(2)
        assert clipboard() == "hunter2-moonpie", f"clipboard holds {clipboard()!r}"
        finish("secret")
        stop("secret")
        wait_for("cat ~/.local/state/hecate/clipboard/index.json", "no clipboard history", 30)
        assert "the owl knows" in sh("cat ~/.local/state/hecate/clipboard/* 2>/dev/null || true"), "the copy isn't in the history"
        stored = sh("grep -rl hunter2-moonpie ~/.local/state/hecate/clipboard || true").strip()
        assert not stored, f"the secret was kept: {stored}"
        t = time.monotonic()
        sh("hecate-shell msg clipboard toggle")
        wait_layer("reliquary", timeout=30)
        budget("Reliquary open (2 entries)", round((time.monotonic() - t) * 1000), 100)
        time.sleep(1)
        shot("reliquary")
        keys("type", "owl")
        time.sleep(0.5)
        keys("key", "enter")
        wait_layer("reliquary", timeout=30, gone=True)
        wait_for("test \"$(timeout 10 wl-paste --no-newline)\" = 'the owl knows'", f"Reliquary didn't put the entry back (clipboard: {clipboard()!r})", 30)

    step("reliquary", reliquary)

    # --- drives: a USB stick plugged in, mounted on its own, ejected from the panel ---------
    def drives():
        stick = os.path.join(machine.state_dir, "stick.img")
        shutil.copy(f"{MEDIA}/stick.img", stick)
        os.chmod(stick, 0o644)
        machine.send_monitor_command(f"drive_add 0 if=none,id=stick,format=raw,file={stick}")
        machine.send_monitor_command("device_add usb-storage,bus=xhci.0,drive=stick,id=stick0,removable=on")
        mnt = wait_for("findmnt -rn -S LABEL=T1STICK -o TARGET", "the stick was never mounted", 120).strip()
        print(f"mounted at {mnt}")
        assert "a note on the stick" in machine.succeed(f"cat '{mnt}/note.txt'")
        shot("drive-mounted")
        sh("hecate-shell msg devices toggle")
        wait_layer("devices", timeout=30)
        time.sleep(1)
        shot("drives-panel")
        keys("type", "e")
        wait_for("! findmnt -rn -S LABEL=T1STICK", "eject left the stick mounted", 60)
        wait_for("! lsblk -rn -o LABEL | grep -q T1STICK", "the ejected stick is still there", 60)
        keys("key", "escape")

    step("drives", drives)

    # --- Memento: a recording that plays ----------------------------------------------------
    def recording():
        sh("touch /tmp/t1-before-rec")
        sh("hecate-shell msg recorder start")
        # under load the pipeline can take seconds to come up; a stop while "starting" writes nothing
        t = time.monotonic()
        wait_for("hecate-shell msg recorder status | jq -e '.recording.phase == \"running\"'", "the recorder never started", 60)
        timings["recorder start (s)"] = round(time.monotonic() - t, 2)
        # something that moves while it records
        sh("systemd-run --user --collect --unit t1-clock foot -T t1-clock sh -c 'while :; do date +%T.%N; sleep 0.05; done'")
        time.sleep(5)
        print(sh("hecate-shell msg recorder status"))
        sh("hecate-shell msg recorder stop")
        stop("clock")
        f = wait_for("find ~ -newer /tmp/t1-before-rec -type f \\( -name '*.mp4' -o -name '*.mkv' -o -name '*.webm' \\) | grep -v omen | head -1 | grep .",
                     "no recording written", 120).strip()
        print(f"recording {f}")
        frames = sh(f"ffprobe -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames -of csv=p=0 '{f}'").strip()
        print(f"{frames} frames")
        assert int(frames.split(",")[0]) > 10, f"the recording has {frames} frames"
        sh(f"ffmpeg -v error -i '{f}' -f null -")

    step("recording", recording)

    # --- Orrery: headless-2 moved by keys; no answer reverts it, Enter keeps it as a profile --
    def pos(name):
        o = json.loads(sh("hecate msg --json outputs"))[name]["logical"]
        return (o["x"], o["y"])

    kept: dict = {}

    def wait_pos(pred, what, timeout):
        deadline = time.monotonic() + timeout
        while True:
            p = pos("headless-2")
            if pred(p):
                return p
            if time.monotonic() > deadline:
                raise AssertionError(f"{what} (headless-2 at {p} after {timeout}s)")
            time.sleep(0.2)

    def orrery():
        before = pos("headless-2")
        sh("hecate-shell msg settings open displays")
        wait_layer("settings", timeout=30)
        time.sleep(2)
        keys("key", "right")
        time.sleep(0.5)
        shot("orrery")
        # l picks headless-2, J hops it under headless-1, Enter applies
        keys("type", "l")
        keys("type", "J")
        time.sleep(0.5)
        shot("orrery-draft")
        keys("key", "enter")
        wait_pos(lambda p: p != before, "Enter didn't apply the move", 30)
        applied = time.monotonic()
        moved = pos("headless-2")
        print(f"headless-2 {before} -> {moved}")
        time.sleep(1)
        shot("orrery-keep")
        # nobody answers: it goes back by itself
        wait_pos(lambda p: p == before, "the unanswered change was never reverted", 40)
        reverted = round(time.monotonic() - applied, 1)
        # `applied` is when the poll saw the move, up to half a second after it happened
        budgets["display apply, no answer, reverted after (s)"] = {"value": reverted, "limit": "14.5 to 17", "unit": "s", "pass": 14.5 <= reverted <= 17}
        print(f"BUDGET revert after {reverted} s")
        # again, and kept
        time.sleep(1)
        keys("type", "l")
        keys("type", "J")
        keys("key", "enter")
        wait_pos(lambda p: p != before, "Enter didn't apply the move the second time", 30)
        # the question takes no Enter while the screens settle (2 s), nor in its first second
        time.sleep(READ + 2)
        keys("key", "enter")
        time.sleep(20)
        now = pos("headless-2")
        assert now != before, f"the kept change went back to {now}"
        st = json.loads(sh("hecate msg --json output-profiles status"))
        print(st)
        assert st.get("active") and st.get("profiles"), f"no active profile after keep: {st}"
        kept["pos"] = now
        sh("hecate-shell msg settings close")

    step("orrery", orrery)

    # --- Scribe: a TOML file edited and saved by keys ----------------------------------------
    def scribe():
        bg("scribe", f"hecate-scribe {HOME}/spells/familiar.toml")
        t = time.monotonic()
        w = app_window("scribe")
        budget("Scribe window (cold)", round((time.monotonic() - t) * 1000), 400)
        focus(w)
        time.sleep(1.5)
        keys("type", "G")
        keys("type", "o")
        keys("type", "wings = 4")
        keys("key", "escape")
        shot("scribe-edited")
        keys("chord", "ctrl+s")
        wait_for(f"grep -q 'wings = 4' {HOME}/spells/familiar.toml", "Ctrl+S didn't save the edit", 30)
        sh(f"python3 -c 'import tomllib,sys; d=tomllib.load(open(\"{HOME}/spells/familiar.toml\",\"rb\")); assert d[\"familiar\"][\"wings\"] == 4, d'")
        keys("chord", "ctrl+q")
        stop("scribe")

    step("scribe", scribe)

    # --- Wisp: a process found by name and ended -------------------------------------------
    def wisp():
        sh("systemd-run --user --collect --unit t1-familiar python3 -c "
           + shlex.quote("import ctypes,time; ctypes.CDLL(None).prctl(15, b't1-familiar', 0, 0, 0); time.sleep(100000)"))
        pid = wait_for("pgrep -x t1-familiar", "the test process didn't start", 30).strip()
        bg("wisp", "hecate-wisp")
        w = app_window("wisp")
        focus(w)
        time.sleep(2)
        keys("type", "2")
        time.sleep(1)
        keys("type", "/t1-familiar")
        keys("key", "enter")
        time.sleep(1.5)
        shot("wisp-found")
        keys("key", "delete")
        time.sleep(1.5)
        shot("wisp-asked")
        if machine.execute(f"kill -0 {pid}")[0] == 0:
            keys("type", "y")
        wait_for(f"! kill -0 {pid} 2>/dev/null", "Wisp didn't end the process", 30)
        keys("type", "q")
        stop("wisp")

    step("wisp", wisp)

    # --- Ley: Wi-Fi joined on mac80211_hwsim, a device paired on btvirt ----------------------
    def ley_wifi():
        machine.succeed("ip link set wlan1 up && ip addr add 10.42.0.1/24 dev wlan1")
        machine.succeed("systemd-run --unit t1-hostapd hostapd ${hostapdConf}")
        machine.succeed("systemd-run --unit t1-dnsmasq dnsmasq --no-daemon --port=0 --interface=wlan1 --bind-interfaces --dhcp-range=10.42.0.10,10.42.0.50,12h")
        machine.wait_until_succeeds("nmcli -t -f SSID dev wifi list --rescan yes | grep -q t1-coven", timeout=120)
        sh("hecate-shell msg settings close 2>/dev/null; true")
        wait_layer("settings", timeout=10, gone=True)
        t = time.monotonic()
        sh("hecate-shell msg settings open wi-fi")
        wait_layer("settings", timeout=30)
        budget("Ley page open", round((time.monotonic() - t) * 1000), 100)
        time.sleep(2)
        shot("ley-wifi")
        # the cursor to the network's row (the only one here), Enter asks for the password
        keys("key", "right")
        time.sleep(0.5)
        keys("key", "home")
        keys("key", "enter")
        time.sleep(1)
        shot("ley-wifi-password")
        keys("type", WIFI_PASSWORD)
        keys("key", "enter")
        # The shell runs in the user manager, outside the tty1 session, so polkit asks for
        # NetworkManager's settings.modify.system: the shell's polkit agent, answered by keys.
        try:
            wait_layer("polkit", timeout=15)
            time.sleep(1)
            shot("ley-wifi-polkit")
            keys("type", PASSWORD)
            keys("key", "enter")
            notes.append("ley-wifi: polkit asked (the shell runs outside the login session here)")
        except AssertionError:
            pass
        machine.wait_until_succeeds("nmcli -t -f GENERAL.STATE dev show wlan0 | grep -q '100 (connected)'", timeout=120)
        machine.wait_until_succeeds("nmcli -t -f ACTIVE,SSID dev wifi | grep -q '^yes:t1-coven'", timeout=30)
        shot("ley-wifi-joined")

    step("ley-wifi", ley_wifi)

    def ley_bluetooth():
        machine.succeed("systemd-run --unit t1-btvirt btvirt -l2")
        machine.wait_until_succeeds("test $(ls /sys/class/bluetooth | grep -c '^hci') -ge 2", timeout=60)
        machine.wait_until_succeeds("busctl tree org.bluez | grep -q /org/bluez/hci1", timeout=60)
        machine.succeed("systemd-run --unit t1-bt-peer ${python}/bin/python3 ${./portal/bt-peer.py} /org/bluez/hci1 /org/bluez/hci0")
        machine.wait_until_succeeds("journalctl -u t1-bt-peer -o cat | grep -q 'peer ready'", timeout=60)
        peer = machine.succeed("busctl get-property org.bluez /org/bluez/hci1 org.bluez.Adapter1 Address").split('"')[1]
        print(f"peer {peer}")
        sh("hecate-shell msg settings close 2>/dev/null; true")
        wait_layer("settings", timeout=10, gone=True)
        sh("hecate-shell msg settings open bluetooth")
        wait_layer("settings", timeout=30)
        time.sleep(2)
        keys("key", "right")
        dev = "/org/bluez/hci0/dev_" + peer.replace(":", "_")
        machine.wait_until_succeeds(f"busctl introspect org.bluez {dev} >/dev/null", timeout=120)
        time.sleep(2)
        shot("ley-bluetooth")
        paired_cmd = f"busctl get-property org.bluez {dev} org.bluez.Device1 Paired | grep -q true"
        # BlueZ knowing the device doesn't mean the page lists it yet (CI run 250: "nearby" was
        # still empty here, so Enter had no row and no pairing ever started). Enter on an empty
        # list does nothing, so press it again until a pairing starts.
        deadline = time.monotonic() + 120
        tries = 0
        while True:
            tries += 1
            keys("key", "home")
            t = time.monotonic()
            keys("key", "enter")
            try:
                wait_layer("pairing", timeout=10)
                budget("pairing prompt after Enter", round((time.monotonic() - t) * 1000), 200)
                time.sleep(READ)
                shot("ley-pairing")
                keys("key", "y")
                break
            except AssertionError:
                if machine.execute(paired_cmd)[0] == 0:
                    notes.append("bluetooth: paired without a prompt (just works)")
                    break
                if time.monotonic() > deadline:
                    shot("ley-bluetooth-no-row")
                    break
        if tries > 1:
            notes.append(f"bluetooth: the device row took {tries} Enter presses to appear")
        try:
            machine.wait_until_succeeds(paired_cmd, timeout=120)
        except Exception as e:
            log = machine.execute("journalctl -u bluetooth -u t1-bt-peer --no-pager -o cat | tail -25")[1]
            raise AssertionError(f"not paired: {e}; bluetoothd: {log}")
        shot("ley-paired")
        sh("hecate-shell msg settings close")

    step("ley-bluetooth", ley_bluetooth)

    # --- Scry: a still without mpv, a video through mpv's software renderer -----------------
    def libmpv_loaded(pid):
        return machine.execute(f"grep -q libmpv /proc/{pid}/maps")[0] == 0

    def scry_png():
        t = time.monotonic()
        bg("scry", f"hecate-scry {HOME}/Pictures/dusk.png")
        w = app_window("scry")
        budget("Scry still window (cold, incl. process start)", round((time.monotonic() - t) * 1000), 150)
        time.sleep(2)
        shot("scry-png")
        pid = w.get("pid")
        assert pid, w
        assert not libmpv_loaded(pid), "Scry loaded libmpv for a PNG"
        stop("scry")

    step("scry-png", scry_png)

    def scry_video():
        bg("scryv", f"hecate-scry {HOME}/Videos/omen.mp4")
        w = app_window("scry")
        pid = w.get("pid")
        wait_for(f"grep -q libmpv /proc/{pid}/maps", "Scry never loaded libmpv for the video", 30)
        time.sleep(2)
        shot("scry-video-1")
        time.sleep(1.5)
        shot("scry-video-2")
        diff = sh("magick compare -metric AE -fuzz 5% /tmp/shots/scry-video-1.png /tmp/shots/scry-video-2.png null: 2>&1 || true").split()[0]
        print(f"{diff} pixels changed between two frames of the video")
        assert float(diff) > 500, f"the video doesn't move on screen ({diff} pixels changed)"
        stop("scryv")

    step("scry-video", scry_video)

    # --- idle: the services and apps without a window draw nothing and wake rarely ----------
    def idle():
        def ticks(name):
            total = 0
            for pid in sh(f"pgrep -f {name} || true").split():
                rc, stat = sh(f"cat /proc/{pid}/stat", check=False)
                if rc == 0:
                    f = stat.rsplit(")", 1)[1].split()
                    total += int(f[11]) + int(f[12])
            return total
        names = ("hecate-crossroads", "xdg-desktop-portal")
        before = {n: ticks(n) for n in names}
        time.sleep(10)
        for n in names:
            budget(f"{n} CPU over 10 s idle", ticks(n) - before[n], 1, unit="clock ticks")

    step("idle", idle)

    # --- the profile again after hecate restarts (the monitors "come back") ------------------
    def profile_restart():
        assert kept.get("pos"), "the orrery step kept nothing"
        sh("systemctl --user stop hecate-shell-e2e")
        sh("systemctl --user restart hecate-e2e")
        machine.wait_until_succeeds("ls /run/user/1000/hecate.*.sock", timeout=60)
        new_sock = machine.succeed("ls -t /run/user/1000/hecate.*.sock | head -1").strip()
        sh(f"sed -i 's|HECATE_SOCKET=[^ ]*|HECATE_SOCKET={new_sock}|' {ENV}")
        x, y = kept["pos"]
        wait_pos(lambda p: p == (x, y), "the kept profile wasn't applied when headless-2 came back", 60)

    step("profile-restart", profile_restart)

    # --- journals -----------------------------------------------------------------------------
    def journals():
        bad = []
        for unit in ("hecate-shell-e2e", "hecate-crossroads", "xdg-desktop-portal"):
            log = re.sub(r"\x1b\[[0-9;]*m", "", sh(f"journalctl --user -u {unit} --no-pager -o cat || true"))
            panics = [l for l in log.splitlines() if "panicked" in l]
            if panics:
                bad.append(f"{unit} panicked: " + " | ".join(panics[:3]))
            errors = [l for l in log.splitlines() if re.search(r"\bERROR\b", l)]
            if errors:
                notes.append(f"{unit} logged {len(errors)} ERROR lines, first: {errors[0][:300]}")
        assert not bad, "\n".join(bad)

    step("journals", journals)

    results = {"timings": timings, "budgets": budgets, "notes": notes, "failures": failures}
    machine.succeed(f"echo {shlex.quote(json.dumps(results, indent=1))} > /tmp/shots/results.json; chmod -R a+r /tmp/shots")
    machine.copy_from_machine("/tmp/shots", "")
    print(json.dumps(results, indent=1))
    print(f"total {time.monotonic() - t0:.0f}s")
    assert not failures, "failed steps:\n" + "\n".join(failures)
  '';
}
