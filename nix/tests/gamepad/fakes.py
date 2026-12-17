"""Stand-ins for the gamepad VM test, one script under several names (comm is the name it was
started as, which is what an owner check sees in /proc/<pid>/comm):

  fake-game      a "game": opens the test pads' nodes (event and js) and logs every event it
                 reads to $GAMEPAD_TEST_DIR/game-<appid or pid>.log. Run it inside a window
                 (`foot --app-id <id> -e fake-game ...`) so it descends from the window's pid,
                 as a game does from its window. `--no-pad` holds nothing (a mouse-only game).
  steam          with no URL: the Steam client, which holds every pad node all the time and
                 never counts. With `steam://rungameid/<appid>`: logs the launch and starts the
                 game the fixture says (native: a fake-game window with app id
                 `steam_app_<appid>`, Steam's class for game windows; proton: a `gamescope` window whose fake-game holds
                 nothing and whose winedevice.exe holds Steam's virtual pad).
  hecate-steam   G9's launcher as the controller home calls it (`hecate-steam --run <appid>`):
                 logs the call and hands the game to `steam steam://rungameid/<appid>`.
  winedevice.exe Wine's service process: holds Steam's virtual pad with the app id in its
                 environment, as G0 found on David's PC.

Pads are matched by vendor:product from sysfs (`--pads 045e:028e,28de:11ff`).
"""

import json
import os
import select
import signal
import subprocess
import sys
import time

DIR = os.environ.get("GAMEPAD_TEST_DIR", "/tmp/gamepad")
ALL_PADS = "045e:028e,28de:11ff"
# The fixture's games (steam-fixture.py): proton ones run as a gamescope window.
GAMES_FILE = os.environ.get("GAMEPAD_TEST_GAMES", os.path.expanduser("~/.local/share/Steam/games.json"))


def games():
    try:
        with open(GAMES_FILE) as f:
            return json.load(f)
    except OSError:
        return {}


def log(name, text):
    os.makedirs(DIR, exist_ok=True)
    with open(os.path.join(DIR, name), "a") as f:
        f.write(f"{time.monotonic_ns()} {text}\n")


def pad_nodes(ids):
    """/dev/input/eventN and jsN of every input device whose vendor:product is in `ids`."""
    nodes = []
    base = "/sys/class/input"
    for name in sorted(os.listdir(base)):
        if not (name.startswith("event") or name.startswith("js")):
            continue
        dev = os.path.join(base, name, "device", "id")
        try:
            vid = open(os.path.join(dev, "vendor")).read().strip()
            pid = open(os.path.join(dev, "product")).read().strip()
        except OSError:
            continue
        if f"{vid}:{pid}" in ids:
            nodes.append(f"/dev/input/{name}")
    return nodes


def hold(ids, logname, read=True):
    """Open the pads' nodes (again when one comes back) and log what they send until killed."""
    fds = {}
    while True:
        for node in pad_nodes(ids):
            if node not in fds.values():
                try:
                    fds[os.open(node, os.O_RDONLY | os.O_NONBLOCK)] = node
                    log(logname, f"open {node}")
                except OSError as err:
                    log(logname, f"open {node} failed: {err}")
        if not fds:
            time.sleep(1)
            continue
        ready, _, _ = select.select(list(fds), [], [], 1.0)
        for fd in ready:
            try:
                data = os.read(fd, 4096)
            except OSError:
                data = b""
            if not data:
                log(logname, f"lost {fds[fd]}")
                os.close(fd)
                del fds[fd]
            elif read and fds[fd].rsplit("/", 1)[1].startswith("event"):
                # struct input_event: 16 bytes of time, u16 type, u16 code, s32 value.
                for i in range(0, len(data) - 23, 24):
                    t = int.from_bytes(data[i + 16 : i + 18], "little")
                    c = int.from_bytes(data[i + 18 : i + 20], "little")
                    v = int.from_bytes(data[i + 20 : i + 24], "little", signed=True)
                    if t in (1, 3):  # EV_KEY, EV_ABS
                        log(logname, f"event {fds[fd]} {t} {c} {v}")


def arg(flag, default=None):
    return sys.argv[sys.argv.index(flag) + 1] if flag in sys.argv else default


def main():
    me = os.path.basename(sys.argv[0])
    # The interpreter's wrapper execs python again, so comm says python: name it ourselves
    # (PR_SET_NAME, 15 bytes), as the real program's comm would be.
    import ctypes

    ctypes.CDLL(None).prctl(15, me.encode()[:15], 0, 0, 0)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    if me == "hecate-steam":
        appid = arg("--run")
        log("hecate-steam.log", " ".join(sys.argv[1:]))
        if appid:
            here = os.path.dirname(os.path.abspath(sys.argv[0]))
            os.execv(f"{here}/steam", ["steam", f"steam://rungameid/{appid}"])
        return
    if me == "winedevice.exe":
        appid = os.environ.get("SteamAppId", "0")
        hold(arg("--pads", "28de:11ff").split(","), f"winedevice-{appid}.log")
    elif me == "steam":
        url = next((a for a in sys.argv[1:] if a.startswith("steam://")), None)
        if url is None:
            with open(os.path.join(DIR, "steam.pid"), "w") as f:
                f.write(str(os.getpid()))
            hold(ALL_PADS.split(","), "steam.log", read=False)
            return
        appid = url.rsplit("/", 1)[1]
        log("steam-launches.log", url)
        env = dict(os.environ, SteamAppId=appid, STEAM_COMPAT_APP_ID=appid)
        here = os.path.dirname(os.path.abspath(sys.argv[0]))
        if games().get(appid, {}).get("proton"):
            cmd = ["foot", "--app-id", "gamescope", "-e", "sh", "-c",
                   f"{here}/winedevice.exe & exec {here}/fake-game --no-pad"]
        else:
            # Steam's own name for a game's window (the X class it gives games it runs).
            cmd = ["foot", "--app-id", f"steam_app_{appid}", "-e", f"{here}/fake-game"]
        # Nothing inherited: the caller (a test's `su`) waits for its output to close.
        quiet = subprocess.DEVNULL
        subprocess.Popen(cmd, env=env, start_new_session=True, stdin=quiet, stdout=quiet, stderr=quiet)
    else:  # fake-game
        appid = os.environ.get("SteamAppId") or str(os.getpid())
        if "--no-pad" in sys.argv:
            log(f"game-{appid}.log", "started, holds no pad")
            signal.pause()
        hold(arg("--pads", "045e:028e").split(","), f"game-{appid}.log")


if __name__ == "__main__":
    main()
