# ruff: noqa: F821
# The test script of ../vm-desktop-gaps.nix, which puts PASSWORD, FIFO, KEYS, NOTIFY, PAPERS and
# SHELL_CONFIG in front of it. `machine` is the NixOS test driver's.
#
# A check that nothing happens (under the lock, over a rule) comes with the same input doing
# something where it may, or it would pass with the input lost.

import json
import os
import re
import shlex
import time

HOME = "/home/alice"
CONFIG = f"{HOME}/.config/illogical-impulse/config.json"
STATE = f"{HOME}/.local/state/quickshell/user"
HISTORY = f"{HOME}/.cache/quickshell/notifications/notifications.json"
# Without KVM everything in the machine takes many times longer.
SLOW = 1 if os.access("/dev/kvm", os.W_OK) else 6

failures: list = []
notes: list = []
timings: dict = {}
session: dict = {}
t0 = time.monotonic()


# --- talking to the session --------------------------------------------------------------------
def sh(cmd, check=True):
    """Run as alice, with the running session's environment."""
    env = "".join(f"export {k}={shlex.quote(v)}; " for k, v in session.items() if k.isupper())
    full = "su - alice -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/1000; {env}{cmd}")
    if check:
        return machine.succeed(full)
    return machine.execute(full)


def pause(seconds):
    time.sleep(seconds * SLOW)


def wait(what, look, timeout=60):
    """`look()` until it returns something true, and that. `timeout` is for a machine with KVM."""
    deadline = time.monotonic() + timeout * SLOW
    while True:
        seen = look()
        if seen:
            return seen
        if time.monotonic() > deadline:
            raise AssertionError(f"{what}: not after {timeout * SLOW} s")
        time.sleep(0.5)


def stays(what, look, seconds=4):
    """`look()` stays false for that long."""
    deadline = time.monotonic() + seconds * SLOW
    while time.monotonic() < deadline:
        seen = look()
        assert not seen, f"{what}: {seen}"
        time.sleep(0.5)


def msg(*args):
    """`hecate-shell msg`, again while the shell is too busy to answer in its 10 s."""
    cmd = "hecate-shell msg " + " ".join(shlex.quote(a) for a in args)
    for _ in range(6):
        rc, out = sh(f"{cmd} 2>&1", check=False)
        if rc == 0:
            return out
        if "no answer" not in out:
            break
        time.sleep(5)
    raise AssertionError(f"{cmd}: {out.strip()}")


def hecate(*args):
    return sh("hecate msg " + " ".join(shlex.quote(str(a)) for a in args))


def keys(*args):
    sh(f"python3 -I {KEYS} {FIFO} " + " ".join(shlex.quote(str(a)) for a in args))


def layers():
    return [l["namespace"].removeprefix("hecate-shell:") for l in json.loads(hecate("--json", "layers"))]


def layer(name):
    """The geometry of the shell's surface `name`, or None."""
    for l in json.loads(hecate("--json", "layers")):
        if l["namespace"] == f"hecate-shell:{name}":
            return l["geometry"]
    return None


def windows():
    return json.loads(hecate("--json", "windows"))


def window(app, title=""):
    for w in windows():
        if w["app_id"] == app and title in (w["title"] or ""):
            return w
    return None


def wait_window(app, title="", timeout=60):
    return wait(f"a window of {app} {title!r}", lambda: window(app, title), timeout)


def focused():
    return next((w for w in windows() if w["is_focused"]), None)


def place(w):
    g = w["geometry"]
    return [g["x"], g["y"], g["width"], g["height"]]


def start(unit, cmd):
    """A program left running as alice, with its output in /tmp/<unit>.out. What it leaves behind
    runs on after it, as from the launcher: Seance's windows are in a process of their own."""
    env = " ".join(f"--setenv={k}={shlex.quote(v)}" for k, v in session.items() if k.isupper())
    sh(
        f"systemctl --user reset-failed {unit} 2>/dev/null; rm -f /tmp/{unit}.out; "
        f"systemd-run --user --collect -p ExitType=cgroup --unit {unit} {env} sh -c {shlex.quote(f'exec {cmd} > /tmp/{unit}.out 2>&1')}"
    )


def stop(unit):
    sh(f"systemctl --user stop {unit}", check=False)


def output(unit):
    return sh(f"cat /tmp/{unit}.out 2>/dev/null", check=False)[1]


def focus(w):
    hecate("focus", "--id", w["id"])
    wait(f"focus on {w['app_id']}", lambda: (focused() or {}).get("id") == w["id"], 20)


def close(w):
    hecate("close", "--id", w["id"])
    wait(f"{w['app_id']} to close", lambda: all(x["id"] != w["id"] for x in windows()), 30)


def terminal():
    """A foot window with the focus, for the steps that need one."""
    if not window("foot"):
        start("gaps-foot", "foot")
    w = wait_window("foot")
    focus(w)
    return window("foot")


def shot(name):
    sh(f"grim -l 1 /tmp/shots/{name}.png", check=False)


def locked():
    out = sh(
        "timeout 60 bash -c 'grep -m1 -oE \"\\\"locked\\\": *(true|false)\" "
        "< <(timeout 60 hecate msg event-stream)'"
    )
    return "true" in out


def lock():
    msg("lock", "activate")
    wait("the lock", locked, 30)
    # until the password field takes keys
    pause(2)


def unlock(typed=""):
    """The password, or what is left of it when `typed` is there already."""
    keys("type", PASSWORD.removeprefix(typed))
    keys("key", "enter")
    wait("the right password to unlock", lambda: not locked(), 30)


def configure(patch):
    """Lay `patch` over the shell's config file; the running shell follows it."""

    def over(old, new):
        for k, v in new.items():
            old[k] = over(old.get(k) or {}, v) if isinstance(v, dict) else v
        return old

    config = json.dumps(over(json.loads(sh(f"cat {CONFIG}")), patch))
    sh(f"echo {shlex.quote(config)} > {CONFIG}.new && mv {CONFIG}.new {CONFIG}")
    pause(1.5)


def restart_shell(between=None):
    sh("systemctl --user stop hecate-shell")
    if between:
        between()
    began = time.monotonic()
    sh("systemctl --user start hecate-shell")
    wait("the bar", lambda: layer("bar"), 60)
    wait(
        "the notification service",
        lambda: "true" in sh(
            "busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus "
            "NameHasOwner s org.freedesktop.Notifications"
        ),
        60,
    )
    return time.monotonic() - began


def notices(app=None):
    """The notifications in the history."""
    text = sh(f"cat {HISTORY} 2>/dev/null", check=False)[1]
    return [n for n in json.loads(text or "[]") if app in (None, n["appName"])]


def clear_notices():
    for n in notices():
        sh(
            "busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications "
            f"org.freedesktop.Notifications CloseNotification u {n['notificationId']}",
            check=False,
        )
    wait("the popups to go", lambda: layer("notificationPopup") is None, 30)


def did(name):
    return machine.execute(f"test -e /tmp/did-{name}")[0] == 0


def forget(*names):
    machine.succeed("rm -f " + " ".join(f"/tmp/did-{n}" for n in names))


# --- running the steps -------------------------------------------------------------------------
# HECATE_GAPS_STEPS=menu,snap,... (in the driver's environment) runs only those.
only = {s for s in os.environ.get("HECATE_GAPS_STEPS", "").split(",") if s}


def step(fn):
    name = fn.__name__.replace("_", "-")
    if only and name not in only:
        print(f"SKIP {name}")
        return
    began = time.monotonic()
    try:
        fn()
        print(f"PASS {name} ({time.monotonic() - began:.0f}s)")
    except Exception as e:
        print(f"FAIL {name}: {e}")
        failures.append(f"{name}: {e}")
        shot(f"failed-{name}")
        try:
            recover(name)
        except Exception as again:
            notes.append(f"{name}: could not tidy up after it: {again}")
    timings[name] = round(time.monotonic() - began)


def recover(name):
    """Leave the next step an unlocked session with nothing open over it."""
    if locked():
        keys("key", "escape")
        unlock()
    keys("key", "escape", "escape")
    sh(f"install -m 644 {SHELL_CONFIG} {CONFIG}")
    restart_shell()
    left = set(layers()) - {"bar", "background", "notificationPopup"}
    if left:
        notes.append(f"{name}: left {sorted(left)} on screen")


def compositor():
    """The pid of the running hecate."""
    return machine.execute("pgrep -u alice -f '^[^ ]*/bin/hecate --backend'")[1].strip()


def attach():
    """Wait for the login's session and take its environment from the shell's process."""
    session.clear()

    def environment():
        if sh("systemctl --user is-active hecate-shell", check=False)[0] != 0:
            return None
        pid = sh("systemctl --user show -p MainPID --value hecate-shell").strip()
        env = machine.execute(f"tr '\\0' '\\n' < /proc/{pid}/environ")[1]
        return dict(l.split("=", 1) for l in env.splitlines() if "=" in l)

    wait("hecate-shell.service", environment, 120)
    env = environment()
    for k in ["WAYLAND_DISPLAY", "HECATE_SOCKET", "XDG_CURRENT_DESKTOP", "DBUS_SESSION_BUS_ADDRESS"]:
        if k in env:
            session[k] = env[k]
    session["LIBGL_ALWAYS_SOFTWARE"] = "1"
    assert "HECATE_SOCKET" in session, f"the shell was started without hecate's socket: {env}"
    wait("the bar", lambda: layer("bar"), 120)


def probes():
    return machine.execute("cat /tmp/autostart-probe 2>/dev/null")[1].split("\n")[:-1]


machine.wait_for_unit("multi-user.target")
machine.succeed("install -d -o alice -m 700 /tmp/shots")
machine.succeed(f"install -d -o alice {HOME}/.config/illogical-impulse {HOME}/papers")
# The first login starts with the machine and may have started the shell without its config.
machine.succeed(f"install -o alice -m 644 {SHELL_CONFIG} {CONFIG}")
machine.succeed(f"install -o alice -m 644 {PAPERS}/*.pdf {HOME}/papers")
attach()
restart_shell()


# --- logging in and out ------------------------------------------------------------------------
@step
def login():
    """hecate starts the session's units, and an autostart entry finds the tray."""
    sh("systemctl --user is-active graphical-session.target hecate-session.target")
    wait("the autostart entry", probes, 60)
    assert probes() == ["tray"], f"the autostart entry ran as {probes()}"
    wait_window("hecate-lectern", timeout=90)
    shot("login")


@step
def reopen():
    """Two apps, log out from the session menu, log in: both are back where they were, and an app
    that starts at login anyway is there once."""
    if not window("hecate-satchel"):
        hecate("action", "spawn", "hecate-satchel")
    if not window("foot"):
        hecate("action", "spawn", "foot")
    before = {}
    for app, dx, dy in [("hecate-satchel", 90, 70), ("foot", 210, 130)]:
        focus(wait_window(app, timeout=90))
        old = place(window(app))
        keys("down", "super")
        keys("pull", old[0] + 60, old[1] + 60, dx, dy)
        keys("up", "super")
        before[app] = place(window(app))
        assert before[app][:2] != old[:2], f"Mod and a drag didn't move {app}"
    ran = len(probes())
    shot("before-logout")
    # a mistake in the file that settings writes costs the next login that file only
    broken = f"{HOME}/.config/hecate/keybinds.toml"
    sh(f"echo '[binds' > {broken}")
    forget("swipe")
    first = compositor()
    keys("chord", "ctrl+alt+delete")
    wait("the session menu", lambda: layer("session"), 30)
    pause(3)
    shot("session-menu")
    keys("key", "o")
    wait("the login to end", lambda: compositor() != first, 60)
    wait("the next login", compositor, 60)
    attach()
    keys("swipe", 4, 0, -300)
    wait("the rest of the config beside a broken keybinds.toml", lambda: did("swipe"), 20)
    sh(f"rm {broken} && hecate msg reload")
    for app in before:
        wait_window(app, timeout=120)
    wait_window("hecate-lectern", timeout=120)
    wait("the autostart entry", lambda: len(probes()) > ran, 60)
    # whatever would be opened a second time comes now
    pause(6)
    shot("after-login")
    count = {}
    for w in windows():
        count[w["app_id"]] = count.get(w["app_id"], 0) + 1
    assert count == {"foot": 1, "hecate-satchel": 1, "hecate-lectern": 1}, f"windows after the login: {count}"
    after = {app: place(window(app)) for app in before}
    assert after == before, f"the windows were at {before} and came back at {after}"
    assert probes()[ran:] == ["tray"], f"the autostart entry ran as {probes()[ran:]}"


# --- windows -----------------------------------------------------------------------------------
def frame_of(w):
    """The middle of the left side of its frame."""
    x, y, _, height = place(w)
    return x - 3, y + height / 2


@step
def menu():
    """The window menu by its key and by a right click on the frame."""
    w = terminal()
    keys("chord", "alt+space")
    pause(1)
    shot("window-menu")
    # `f` goes to "fullscreen"
    keys("key", "f", "enter")
    wait("fullscreen from the menu", lambda: window("foot")["is_fullscreen"], 20)
    keys("chord", "super+f")
    wait("the window back", lambda: not window("foot")["is_fullscreen"], 20)
    keys("press", *frame_of(window("foot")), "right")
    pause(1)
    keys("key", "f", "enter")
    wait("fullscreen from the frame's menu", lambda: window("foot")["is_fullscreen"], 20)
    keys("chord", "super+f")
    wait("the window back", lambda: not window("foot")["is_fullscreen"], 20)
    assert place(window("foot")) == place(w), "the window came back somewhere else"


@step
def snap():
    """The snap picker, a swipe with four fingers and a hot corner each do their thing."""
    w = terminal()
    keys("chord", "super+s")
    pause(1)
    shot("snap-picker")
    keys("key", "2")
    wait("the window in the second zone", lambda: place(window("foot")) != place(w), 20)
    assert place(window("foot"))[0] > place(w)[0] or place(window("foot"))[2] != place(w)[2], "not snapped"
    forget("swipe", "corner")
    keys("swipe", 4, 0, -300)
    wait("the swipe's action", lambda: did("swipe"), 20)
    keys("move", 500, 400)
    keys("push", 5, 5)
    keys("push", -800, -800)
    wait("the corner's action", lambda: did("corner"), 20)
    # and by a program that moves the pointer, away from the corner first
    forget("corner")
    keys("move", 500, 400)
    sh("wlrctl pointer move 5 5; wlrctl pointer move -3000 -3000")
    wait("the corner's action for a virtual pointer", lambda: did("corner"), 20)
    keys("move", 500, 400)


@step
def locked_input():
    """Under the lock none of that does anything."""
    w = terminal()
    keys("move", 500, 400)
    forget("swipe", "corner")
    frame = frame_of(w)
    lock()
    before = windows()
    shot("lock")
    keys("chord", "alt+space")
    keys("key", "f", "enter")
    keys("press", *frame, "right")
    keys("key", "f", "enter")
    keys("chord", "super+s")
    keys("key", "2")
    keys("swipe", 4, 0, -300)
    keys("move", 500, 400)
    keys("push", 5, 5)
    keys("push", -800, -800)
    keys("move", 500, 400)
    sh(
        "wlrctl pointer move 5 5; wlrctl pointer move -3000 -3000; "
        "wlrctl pointer click left; wlrctl pointer click right",
        check=False,
    )
    pause(3)
    assert locked(), "it isn't locked any more"
    assert not did("swipe"), "a swipe ran its action under the lock"
    assert not did("corner"), "a hot corner ran its action under the lock"
    keys("key", "escape")
    pause(1)
    unlock()
    # nothing waited for the unlock either
    pause(1)
    keys("move", 500, 400)
    after = windows()
    same = ["id", "geometry", "is_fullscreen", "is_maximized", "is_minimized", "workspace_id"]
    assert [[x[k] for k in same] for x in after] == [[x[k] for k in same] for x in before], (
        f"the windows changed under the lock: {before} and then {after}"
    )
    assert not did("swipe") and not did("corner"), "an action ran after the unlock"
    shot("unlocked")


@step
def keybinds():
    """~/.config/hecate/keybinds.toml: a bind of one's own, a broken file, and the cheat sheet."""
    file = f"{HOME}/.config/hecate/keybinds.toml"
    sh(f"echo {shlex.quote('[binds]' + chr(10) + chr(34) + 'Mod+F5' + chr(34) + '.spawn = [' + chr(34) + 'touch' + chr(34) + ', ' + chr(34) + '/tmp/did-bind' + chr(34) + ']')} > {file}")
    hecate("reload")
    forget("bind")
    keys("chord", "super+f5")
    wait("the new bind", lambda: did("bind"), 20)
    keys("chord", "super+f1")
    wait("the cheat sheet", lambda: layer("keys"), 30)
    pause(1.5)
    shot("cheat-sheet")
    keys("key", "escape")
    wait("the cheat sheet to close", lambda: layer("keys") is None, 30)
    # a file with a mistake in it is refused, and everything goes on as it was
    sh(f"echo '[binds' > {file}")
    status, said = sh("hecate msg reload 2>&1", check=False)
    assert status != 0 and "keybinds.toml" in said, f"reloading a broken file said {said!r}"
    forget("bind")
    keys("chord", "super+f5")
    wait("the bind from before the mistake", lambda: did("bind"), 20)
    sh(f"rm {file}")
    hecate("reload")


@step
def accessibility():
    """Sticky keys, and larger text in the shell."""
    start("gaps-typed", "foot -T gaps-typed sh -c 'exec cat > /tmp/gaps-typed.txt'")
    w = wait_window("foot", "gaps-typed")
    focus(w)
    pause(1)
    hecate("set", "accessibility.sticky_keys.enable", "true")
    # shift let go before the letter: it holds for one key
    keys("key", "shift", "a", "a", "enter")
    typed = wait("the letters", lambda: machine.execute("cat /tmp/gaps-typed.txt")[1].strip(), 20)
    hecate("unset", "accessibility.sticky_keys.enable")
    stop("gaps-typed")
    assert typed == "Aa", f"shift, a, a with sticky keys typed {typed!r}"
    small = layer("bar")["height"]
    configure({"accessibility": {"textSize": "larger"}})
    wait("a taller bar", lambda: (layer("bar") or {"height": 0})["height"] > small, 30)
    pause(2)
    shot("larger-text")
    configure({"accessibility": {"textSize": "normal"}})
    wait("the bar as it was", lambda: (layer("bar") or {"height": 0})["height"] == small, 30)


# --- notices -----------------------------------------------------------------------------------
@step
def notifications():
    """An app's own rule, and a reply typed into the popup."""
    clear_notices()
    configure({"notifications": {"apps": {"whisper": {"popups": False}}}})
    sh("notify-send -a whisper 'not on screen'")
    wait("the quiet app in the history", lambda: notices("whisper"), 20)
    stays("a popup of an app that has none", lambda: layer("notificationPopup"))
    start("gaps-reply", f"python3 -I {NOTIFY} Crow 'Lena' inline-reply reply")
    wait("the popup", lambda: layer("notificationPopup"), 30)
    pause(1)
    keys("chord", "super+y")
    pause(1.5)
    keys("type", "on my way")
    pause(1)
    shot("reply")
    keys("key", "enter")
    said = wait("the reply", lambda: re.search(r"^REPLY \d+ (.*)$", output("gaps-reply"), re.M), 20)
    stop("gaps-reply")
    assert said[1] == "on my way", f"the app was told {said[1]!r}"
    clear_notices()


@step
def health():
    """A program that crashes and a disk that is nearly full each say so."""
    clear_notices()
    sh("sleep 1000 & kill -SEGV $!", check=False)
    wait("a notice for the crash", lambda: notices("crashes"), 60)
    summary = notices("crashes")[0]["summary"]
    assert summary.endswith(" crashed"), summary
    disk = "/dev/disk/by-id/virtio-fills"
    machine.succeed(f"mkfs.ext4 -q {disk} && mkdir -p /srv/full && mount {disk} /srv/full")
    free = int(machine.succeed("stat -f -c '%a * %S' /srv/full | tr -d ' ' | tr '*' ' ' | awk '{print $1 * $2}'"))
    machine.succeed(f"fallocate -l {int(free * 0.95)} /srv/full/rubbish")
    configure({"health": {"disk": True}})
    wait("a notice for the disk", lambda: notices("storage"), 60)
    pause(1)
    shot("health")
    bodies = [n["body"] for n in notices("storage")]
    assert len(bodies) == 1 and "/srv/full" in bodies[0], f"notices for the disk: {bodies}"
    configure({"health": {"disk": False}})
    clear_notices()


# --- sound -------------------------------------------------------------------------------------
def sink():
    return sh("pactl get-default-sink").strip()


def volume():
    return int(re.findall(r"(\d+)%", sh("pactl get-sink-volume @DEFAULT_SINK@"))[0])


@step
def sound():
    """The volume keys go by the step from the settings and follow the output, which comes back when
    it is plugged in again."""
    card = wait("the sound card", lambda: "alsa_output" in sh("pactl list short sinks") and sink(), 60)
    module = "module-null-sink sink_name=headset sink_properties=device.description=headset"
    loaded = sh(f"pactl load-module {module}").strip()
    sh("pactl set-default-sink headset && pactl set-sink-volume headset 50%")
    pause(1)
    keys("key", "volumeup")
    wait("60%", lambda: volume() == 60, 15)
    keys("key", "mute")
    wait("mute", lambda: "yes" in sh("pactl get-sink-mute @DEFAULT_SINK@"), 15)
    keys("key", "mute")
    wait("no mute", lambda: "no" in sh("pactl get-sink-mute @DEFAULT_SINK@"), 15)
    # unplugged
    sh(f"pactl unload-module {loaded}")
    wait("the sound card as the output", lambda: sink() == card, 20)
    sh("pactl set-sink-volume @DEFAULT_SINK@ 40%")
    pause(1)
    keys("key", "volumedown")
    wait("30% on the sound card", lambda: volume() == 30, 15)
    # and back
    loaded = sh(f"pactl load-module {module}").strip()
    wait("the headset as the output again", lambda: sink() == "headset", 20)
    keys("key", "volumedown")
    pause(2)
    shot("sound")
    assert sink() == "headset", f"the volume key moved the output to {sink()}"
    sh("pactl set-sink-volume " + card + " 40%")
    sh(f"pactl unload-module {loaded}")


@step
def microphone():
    """A program that listens is marked over a fullscreen window too."""
    source = next(l.split("\t")[1] for l in sh("pactl list short sources").splitlines() if "alsa_input" in l)
    terminal()
    keys("chord", "super+f")
    wait("fullscreen", lambda: window("foot")["is_fullscreen"], 20)
    stays("a mark with nobody listening", lambda: layer("senses"), 2)
    start("gaps-listen", f"parecord -d {source} --client-name=eavesdropper /tmp/gaps-heard.wav")
    try:
        # no picture of it: the mark is kept out of screenshots
        wait("the mark over the fullscreen window", lambda: layer("senses"), 30)
        keys("chord", "super+f")
        wait("the window back", lambda: not window("foot")["is_fullscreen"], 20)
        wait("the corner's mark to go: the bar has it", lambda: layer("senses") is None, 20)
        shot("microphone-bar")
        keys("chord", "super+f")
        wait("the mark again", lambda: layer("senses"), 30)
    finally:
        stop("gaps-listen")
    wait("the mark to go with the program", lambda: layer("senses") is None, 30)
    keys("chord", "super+f")
    wait("the window back", lambda: not window("foot")["is_fullscreen"], 20)


# --- the lock and what goes on under it --------------------------------------------------------
@step
def clipboard():
    """Locking forgets the clipboard history when the settings say so."""
    index = f"{HOME}/.local/state/hecate/clipboard/index.json"

    def previews():
        text = sh(f"cat {index} 2>/dev/null", check=False)[1]
        return [e["preview"] for e in json.loads(text or "{}").get("entries", [])]

    configure({"clipboard": {"forgetOnLock": True}})
    for word in ["candles", "salt"]:
        sh(f"echo -n {word} | wl-copy > /dev/null 2>&1")
        wait(f"{word} in the history", lambda: word in previews(), 20)
    lock()
    wait("an empty history", lambda: not previews(), 20)
    unlock()
    configure({"clipboard": {"forgetOnLock": False}})


@step
def power_button():
    """The button opens the session menu instead of shutting down, but not under the lock."""

    def held():
        return "handle-power-key" in machine.succeed("systemd-inhibit --list --no-legend --no-pager")

    assert not held(), "the shell holds the button although the settings leave it to the system"
    configure({"power": {"button": "menu"}})
    wait("the shell to take the button", held, 30)
    # the machine's own button, which logind sees
    machine.send_monitor_command("system_powerdown")
    wait("logind to see the button", lambda: "ower key pressed" in machine.succeed("journalctl -b -u systemd-logind --no-pager"), 20)
    stays("a shutdown", lambda: "poweroff" in machine.succeed("systemctl list-jobs --no-pager"), 3)
    # the same press as hecate sees it on real hardware
    keys("key", "power")
    wait("the session menu", lambda: layer("session"), 30)

    def closed():
        # a key that comes before the menu's first picture is lost, and that takes a while without KVM
        pause(1)
        keys("key", "escape")
        return layer("session") is None

    wait("the session menu to close", closed, 30)
    lock()
    keys("key", "power")
    stays("a session menu over the lock", lambda: layer("session"))
    unlock()
    configure({"power": {"button": "system"}})
    wait("the button to go back to the system", lambda: not held(), 30)


def due_after(seconds):
    """The first full minute at least that far away, by the machine's clock."""
    now = int(machine.succeed("date +%s"))
    return (now + int(seconds) + 59) // 60 * 60


def set_alarm(due, label):
    hour, minute = machine.succeed(f"date -d @{due} '+%H %M'").split()
    alarm = {"id": 1, "hour": int(hour), "minute": int(minute), "label": label, "on": True}
    alarm["since"] = int(machine.succeed("date +%s")) * 1000
    sh(f"mkdir -p {STATE}; rm -f {STATE}/schedule.json; echo {shlex.quote(json.dumps([alarm]))} > {STATE}/alarms.json")


def no_alarms():
    sh(f"rm -f {STATE}/schedule.json {STATE}/alarms.json")


@step
def alarm():
    """An alarm rings through do not disturb while a message waits. Under the lock Esc snoozes it and
    leaves the password that is being typed."""
    clear_notices()
    took = restart_shell(no_alarms)
    configure({"notifications": {"quiet": {"enable": True, "from": "00:00", "to": "23:59"}}})
    due = due_after(20 + 3 * took)
    restart_shell(lambda: set_alarm(due, "bread"))
    sh("notify-send -a Crow 'not now'")
    wait("the message in the history", lambda: notices("Crow"), 20)
    assert layer("notificationPopup") is None, "a message popped up over do not disturb"
    left = due - int(machine.succeed("date +%s"))
    assert left > 0, f"the machine was too slow for its alarm by {-left} s"
    assert layer("schedule") is None, "the alarm rings before its time"
    wait("the alarm's window", lambda: layer("schedule"), left / SLOW + 20)
    pause(1)
    shot("alarm")
    assert layer("notificationPopup") is None, "the message came up with the alarm"
    lock()
    shot("alarm-lock")
    keys("type", PASSWORD[:4])
    keys("key", "escape")

    def snoozed():
        state = json.loads(sh(f"cat {STATE}/schedule.json"))
        return state["snoozed"] and not state["ringing"]

    wait("Esc to snooze the alarm", snoozed, 20)
    assert locked(), "Esc unlocked the screen"
    unlock(typed=PASSWORD[:4])
    assert layer("schedule") is None, "the snoozed alarm still rings"
    # switched off during its hours the quiet stays, so end the hours first
    later = [machine.succeed(f"su - alice -c \"date -d '{h} hours' +%H:%M\"").strip() for h in (6, 7)]
    configure({"notifications": {"quiet": {"from": later[0], "to": later[1]}}})
    configure({"notifications": {"quiet": {"enable": False}}})
    restart_shell(no_alarms)
    clear_notices()


# --- apps --------------------------------------------------------------------------------------
def helpers(pid):
    """The processes that read PDF files for the program `pid`."""
    out = machine.execute(f"pgrep -a -P {pid}")[1]
    return [l for l in out.splitlines() if "lectern-helper" in l]


@step
def lectern():
    """A PDF opens, a broken one doesn't take the app down, and Satchel shows both beside the list."""
    for w in windows():
        if w["app_id"] in ("hecate-lectern", "hecate-satchel"):
            close(w)
    start("gaps-lectern", f"hecate-lectern {HOME}/papers/paper.pdf")
    w = wait_window("hecate-lectern", "paper")
    assert wait("the process that reads the file", lambda: helpers(w["pid"]), 30)
    pause(3)
    shot("lectern")
    close(w)
    start("gaps-lectern", f"hecate-lectern {HOME}/papers/broken.pdf")
    w = wait_window("hecate-lectern")
    pause(4)
    shot("lectern-broken")
    assert window("hecate-lectern"), "a broken file closed Lectern"
    close(w)
    start("gaps-satchel", f"hecate-satchel {HOME}/papers")
    w = wait_window("hecate-satchel")
    focus(w)
    pause(4)
    # broken.pdf is first
    shot("satchel-broken")
    keys("key", "j")
    wait("the process that reads the file for Satchel", lambda: helpers(w["pid"]), 30)
    pause(3)
    shot("satchel-preview")
    assert window("hecate-satchel"), "a broken file closed Satchel"
    close(w)


@step
def seance():
    """One process for all its windows, and a notice for a long command that brings its window back."""
    clear_notices()
    start("gaps-seance", "hecate-seance")
    first = wait_window("hecate-seance")
    pause(2)
    start("gaps-seance-2", "hecate-seance --hold -e sh -c 'sleep 8'")
    wait("a second window", lambda: len([w for w in windows() if w["app_id"] == "hecate-seance"]) == 2, 60)
    both = [w for w in windows() if w["app_id"] == "hecate-seance"]
    assert both[0]["pid"] == both[1]["pid"], f"each window has its own process: {both}"
    second = next(w for w in both if w["id"] != first["id"])
    terminal()
    said = wait("the notice", lambda: notices("seance"), 60)[0]
    assert "finished" in said["summary"], said
    wait("its popup", lambda: layer("notificationPopup"), 20)
    pause(1.5)
    shot("seance-notice")
    # a click on the popup is its "show"; measured only now, since it has no width before its first picture
    popup = layer("notificationPopup")
    assert popup, "the popup went by itself"
    keys("click", popup["x"] + popup["width"] / 2, popup["y"] + 40)
    wait("its window with the focus", lambda: (focused() or {}).get("id") == second["id"], 20)
    shot("seance-shown")
    for w in both:
        close(w)
    clear_notices()


# --- sleep, last: if the machine doesn't come back, the rest is done ----------------------------
@step
def sleep():
    """Asleep over an alarm: locked, and one notice of what went by."""
    clear_notices()
    took = restart_shell(no_alarms)
    due = due_after(20 + 3 * took)
    restart_shell(lambda: set_alarm(due, "tea"))
    now = int(machine.succeed("date +%s"))
    assert now < due, f"the machine was too slow for its alarm by {now - due} s"
    # an alarm less than a minute late still rings, so sleep well past that
    nap = due - now + 90
    print(f"asleep for {nap} s")
    # The kernel's own test of a suspend: all of it is real up to the frozen programs, and it wakes
    # by itself. QEMU can sleep for real, but its shared folders refuse to and it doesn't wake again.
    # Its clock goes on, so the services' watchdogs (3 min) would find them hung and kill journald.
    machine.succeed("systemctl service-watchdogs no")
    machine.succeed(f"echo {nap} > /sys/module/suspend/parameters/pm_test_delay; echo freezer > /sys/power/pm_test")
    machine.succeed("systemctl suspend --no-block")
    wait(
        "the machine to wake up",
        lambda: "System returned from sleep" in machine.succeed("journalctl -b --no-pager -o cat -t systemd-sleep"),
        nap + 60,
    )
    assert int(machine.succeed("date +%s")) >= due + 60, "it woke up early"
    wait("the lock", locked, 20)
    if SLOW == 1:
        # The shell holds a sleep for 3 s at most (`RELEASE_AFTER`), which is too short without KVM.
        log = machine.succeed("journalctl -b --no-pager -o cat").splitlines()
        slept_at = max(i for i, l in enumerate(log) if "Performing sleep operation" in l)
        locked_at = max(i for i, l in enumerate(log) if "lock: locked" in l)
        assert locked_at < slept_at, "it was locked only after it woke up"
    shot("woke-up")
    unlock()
    # "while it slept" on a real PC. This suspend doesn't stop the kernel's clock, by which the shell
    # knows that it slept, so the same notice calls them missed.
    wait("the notice", lambda: notices("remind: missed"), 30)
    pause(3)
    shot("missed")
    missed = [n for n in notices() if n["appName"].startswith("remind")]
    assert len(missed) == 1 and "tea" in missed[0]["body"], f"notices of the night: {missed}"
    assert layer("schedule") is None, "the alarm rings after all"
    assert compositor(), "hecate is gone"


# The broken keybinds.toml of `reopen`, and the pads' reader that a suspend interrupts: it goes on.
EXPECTED = ["starting without the broken part", "epoll failed: EINTR"]


@step
def journals():
    """Nothing panicked, and neither hecate nor the shell logged an error."""
    log = machine.succeed("journalctl -b --no-pager -o cat _SYSTEMD_USER_UNIT=hecate-shell.service")
    log += machine.succeed("cat /tmp/hecate.log")
    log = re.sub(r"\x1b\[[0-9;]*m", "", log)
    print("\n".join(log.splitlines()[-150:]))
    bad = [
        l
        for l in log.splitlines()
        if "panicked" in l or re.search(r"\bERROR\b", l) and not any(e in l for e in EXPECTED)
    ]
    assert not bad, "\n".join(bad)


machine.succeed("chmod -R a+rX /tmp/shots")
machine.copy_from_machine("/tmp/shots", "")
print(f"timings: {json.dumps(timings, indent=1)}")
print(f"total {time.monotonic() - t0:.0f}s")
print("notes:\n" + "\n".join(notes))
assert not failures, "failed steps:\n" + "\n".join(failures)
