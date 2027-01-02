# ruff: noqa: F821
# The test script of ../vm-seance-suggestions.nix, which puts FIFO, CONFIG, NU and the paths of the
# programs in this folder in front of it. `machine` is the NixOS test driver's.
#
# The list is drawn in Seance's window, so a step looks at what is drawn under the line being typed
# on a clear screen. A check that nothing happens comes with the same input doing something: the
# program got the keys, the planted command runs when run on purpose, the window does show a list.

import contextlib
import json
import os
import re
import shlex
import time

ALICE = "/tmp/suggest-alice"
BOB = "/tmp/suggest-bob"
MARKS = "/tmp/suggest-marks"
PLANTED = f"{ALICE}/planted"
# Without KVM everything in the machine takes many times longer.
SLOW = 1 if os.access("/dev/kvm", os.W_OK) else 6
# Pixels under the line. Seance's list is a filled box; nushell's menu is a few words.
NOTHING = 20
MENU = 150
LIST = 5000

failures: list = []
notes: list = []
session: dict = {}
opened: dict = {}
t0 = time.monotonic()


# --- talking to the machine --------------------------------------------------------------------
def sh(cmd, check=True):
    """Run as alice, with the running session's environment."""
    env = "".join(f"export {k}={shlex.quote(v)}; " for k, v in session.items())
    full = "su - alice -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/1000; {env}{cmd}")
    if check:
        return machine.succeed(full)
    return machine.execute(full)


def read(path):
    return machine.execute(f"cat {shlex.quote(path)} 2>/dev/null")[1]


def pause(seconds):
    time.sleep(seconds * SLOW)


def wait(what, look, timeout=30):
    """`look()` until it returns something true, and that. `timeout` is for a machine with KVM."""
    deadline = time.monotonic() + timeout * SLOW
    while True:
        seen = look()
        if seen:
            return seen
        if time.monotonic() > deadline:
            raise AssertionError(f"{what}: not after {timeout * SLOW} s")
        time.sleep(0.3)


def keys(*args):
    sh(f"python3 -I {KEYS} {FIFO} " + " ".join(shlex.quote(str(a)) for a in args))


def type_(text):
    keys("type", text)


def enter():
    keys("key", "enter")


def tab():
    keys("key", "tab")


def lines(user, name):
    return read(f"/tmp/suggest-{user}/{name}").split("\n")[:-1]


def ran(user="alice"):
    """The lines that ran, oldest first."""
    return lines(user, "ran")


def prompts(user="alice"):
    return len(lines(user, "prompts"))


def ran_after(before, user="alice"):
    """The line that ran since `before` of them had, as one line."""
    wait("a line to run", lambda: len(ran(user)) > len(before), 20)
    pause(1)
    new = ran(user)[len(before) :]
    assert len(new) == 1, f"ran: {new}"
    return new[0]


def nothing_runs(before, user="alice", seconds=3):
    pause(seconds)
    assert ran(user) == before, f"ran: {ran(user)[len(before):]}"


# --- Seance --------------------------------------------------------------------------------------
def windows():
    return json.loads(sh("hecate msg --json windows"))


def seance():
    return next((w for w in windows() if w["app_id"] == "hecate-seance"), None)


def close_seance():
    sh("systemctl --user stop suggest-seance", check=False)
    wait("no Seance window", lambda: seance() is None, 30)


def open_seance(settings=""):
    """A new window with a shell at its prompt. `settings` is its config.toml."""
    close_seance()
    sh(
        "mkdir -p ~/.config/hecate-seance && "
        f"printf '%s\\n' {shlex.quote(settings)} > ~/.config/hecate-seance/config.toml"
    )
    env = {**session, "SHELL": NU, "PATH": "/run/current-system/sw/bin", "RUST_BACKTRACE": "1"}
    before = prompts()
    sh(
        "systemctl --user reset-failed suggest-seance 2>/dev/null; "
        "systemd-run --user --collect --unit suggest-seance "
        + " ".join(f"--setenv={k}={shlex.quote(v)}" for k, v in env.items())
        + f" --working-directory={ALICE} /run/current-system/sw/bin/hecate-seance --alone"
    )
    w = wait("Seance's window", seance, 60)
    sh(f"hecate msg focus --id {w['id']}")
    wait("the shell's prompt", lambda: prompts() > before, 60)
    # Seance's own script runs after the user's config, and its first job starts at the prompt.
    pause(2)
    g = opened["geometry"] = w["geometry"]
    # The prompt is all there is, and the cursor fills its cell: its top is the first row's.
    box = look(g["y"] + 2, 60)["box"]
    assert box and box[1] - g["y"] < 32, f"no cursor at the top of the window: {box}"
    opened["top"] = box[1]


def look(top, height):
    """What is drawn in the window's width, `height` pixels from `top` down."""
    g = opened["geometry"]
    region = [g["x"] + 8, top, g["width"] - 16, height]
    return json.loads(sh(f"python3 -I {INK} " + " ".join(str(int(n)) for n in region)))


def ink(rows=1):
    """What is drawn under the first `rows` rows of the window's text."""
    # a row is 16 px; the bottom keeps clear of a status line
    top = opened["top"] + 16 * rows
    return look(top, opened["geometry"]["y"] + opened["geometry"]["height"] - top - 40)


def unlisted(what="nothing under the line", rows=1):
    wait(what, lambda: ink(rows)["count"] <= NOTHING, 20)


def listed(what="Seance's list"):
    """The box around the list."""
    return wait(what, lambda: (seen := ink())["count"] >= LIST and seen["box"], 20)


def shows(what):
    """Whether Seance's list comes, for a step that has more to check either way."""
    try:
        listed(what)
    except AssertionError:
        return False
    return True


def stays_unlisted(seconds=4, rows=1):
    """For after a key that must not open anything: nothing is drawn, now and a while later."""
    pause(seconds)
    seen = ink(rows)
    assert seen["count"] <= NOTHING, f"something is drawn under the line: {seen}"


def fresh(user="alice"):
    """A new prompt at the top of a clear screen."""
    before = prompts(user)
    keys("chord", "ctrl+c")
    wait("a new prompt", lambda: prompts(user) > before, 20)
    pause(1)
    keys("chord", "ctrl+l")
    unlisted("a clear screen")


def run_line(line, user="alice"):
    """Type a line, run it as typed and wait for the next prompt."""
    before, done = prompts(user), ran(user)
    type_(line)
    pause(1)
    enter()
    assert ran_after(done, user).strip() == line
    wait("the next prompt", lambda: prompts(user) > before, 30)
    pause(1)


def nushells_own_menu(user="alice"):
    """No list while typing; Tab opens nushell's menu, whose Enter takes the row and runs nothing."""
    fresh(user)
    type_("zzmark")
    stays_unlisted()
    before = ran(user)
    tab()
    seen = wait("nushell's menu", lambda: (seen := ink())["count"] >= MENU and seen, 20)
    assert seen["count"] < LIST, f"this is not nushell's menu: {seen}"
    enter()
    nothing_runs(before, user)
    enter()
    line = ran_after(before, user)
    assert line.strip() in ("zzmarkalpha", "zzmarkbravo"), f"ran {line!r}"


def marks():
    """What planted commands have run, and forget it."""
    found = machine.succeed(f"cd {MARKS} && grep -r . . || true").split()
    machine.succeed(f"rm -rf {MARKS}/*")
    return found


def seance_pid():
    return machine.succeed("pgrep -u alice -x hecate-seance").strip()


def shell_pid():
    return lines("alice", "prompts")[-1]


def sockets():
    """The paths of the sockets Seance listens on."""
    found = []
    for line in machine.succeed("ss -xlHp").splitlines():
        if f"pid={seance_pid()}," in line:
            found.append(next(f for f in line.split() if f.startswith("/")))
    return found


def own_socket():
    """The tab's socket: the one in a folder of its own, which only this user can enter."""
    own = [
        path
        for path in sockets()
        if os.path.dirname(path) != "/run/user/1000"
        and machine.succeed(f"stat -c %a {shlex.quote(os.path.dirname(path))}").strip() == "700"
    ]
    assert len(own) == 1, f"no socket in a folder of its own: {sockets()}"
    return own[0]


def asked_by_the_keys(trace, shell, socket):
    """How often the thread that reads the keys connected to `socket`, in an strace of `shell`.
    nushell sends each request from a thread of its own, so this goes by who started that thread."""
    started, asks = {}, 0
    for line in trace.splitlines():
        thread, _, call = line.partition(" ")
        child = re.search(r"clone3?\b.*= (\d+)$", call)
        if child:
            started[child.group(1)] = thread
        elif "connect(" in call and f'"{socket}"' in call:
            asks += started.get(thread, thread) == shell
    return asks


def shot(name):
    sh(f"grim /tmp/shots/{name}.png", check=False)


# --- steps ---------------------------------------------------------------------------------------
only = {s for s in os.environ.get("HECATE_SUGGEST_STEPS", "").split(",") if s}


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
        with contextlib.suppress(Exception):
            shot(f"failed-{name}")
        machine.execute("pkill -CONT -u alice -x hecate-seance")
        machine.execute(f"rm -rf {MARKS}/*")
        with contextlib.suppress(Exception):
            close_seance()


machine.wait_for_unit("multi-user.target")
machine.succeed("hecate validate " + CONFIG)
machine.wait_until_succeeds("test -s /tmp/session-env", timeout=120 * SLOW)
environment = dict(l.split("=", 1) for l in read("/tmp/session-env").splitlines() if "=" in l)
for name in ["WAYLAND_DISPLAY", "HECATE_SOCKET", "XDG_CURRENT_DESKTOP", "DBUS_SESSION_BUS_ADDRESS"]:
    if name in environment:
        session[name] = environment[name]
session["LIBGL_ALWAYS_SOFTWARE"] = "1"
assert "HECATE_SOCKET" in session, f"no session: {environment}"

# The users' files: the same nushell config for both, and alice's way to bob.
machine.succeed(f"mkdir -p -m 1777 {MARKS} /tmp/shots")
for user, folder in [("alice", ALICE), ("bob", BOB)]:
    machine.succeed(f"install -d -o {user} -g users {folder}")
    machine.succeed(
        f"su - {user} -s /bin/sh -c 'mkdir -p ~/.config/nushell && "
        f"cp --no-preserve=mode {NU_CONFIG} ~/.config/nushell/config.nu && "
        "carapace _carapace nushell > ~/.config/nushell/carapace.nu'"
    )
sh(f"cp --no-preserve=mode {FULLSCREEN} {ALICE}/fullscreen.py")
sh(f"cp --no-preserve=mode {PASSWORD_SH} {ALICE}/password.sh")
sh(f"cp --no-preserve=mode {OUTSIDER} {ALICE}/outsider.sh")
sh(f"sh {PLANT} {PLANTED} {MARKS}")
sh("mkdir -p -m 700 ~/.ssh && ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519")
sh(
    "printf '%s\\n' 'Host localhost' ' StrictHostKeyChecking no' ' UserKnownHostsFile /dev/null' "
    "' LogLevel ERROR' > ~/.ssh/config"
)
machine.succeed("install -d -m 700 -o bob -g users /home/bob/.ssh")
machine.succeed("install -m 600 -o bob -g users /home/alice/.ssh/id_ed25519.pub /home/bob/.ssh/authorized_keys")
machine.wait_for_open_port(22)


@step
def traps():
    """The planted folders do run something when run on purpose, so the planted step can fail."""
    marks()
    for folder, command in [
        ("direct", "git status"),
        ("direct", "git log -1"),
        ("direct", "carapace git nushell git add ''"),
        ("included", "git status"),
        ("submodule", "git status"),
        ("direct", "make -qp"),
        ("direct", f"{NU} -n -c 'use ./evil-mod.nu *'"),
        ("direct", f"{NU} -n -c 'source ./evil-source.nu'"),
        ("direct", f"{NU} -n -c 'overlay use ./evil-mod.nu'"),
    ]:
        sh(f"cd {PLANTED}/{folder} && {command}", check=False)
        assert marks(), f"{command!r} in {folder} ran nothing planted: this test can't see it"


@step
def never():
    """`suggestions = "never"`: nushell is as it is today."""
    open_seance('suggestions = "never"')
    nushells_own_menu()
    close_seance()


@step
def full_screen():
    """A full-screen program gets the keys, and nothing is drawn over it."""
    open_seance()
    before = prompts()
    type_("python3 fullscreen.py got")
    pause(1)
    enter()
    pause(3)
    type_("zzmar")
    stays_unlisted()
    tab()
    stays_unlisted()
    type_("x")
    enter()
    wait("the program to end", lambda: prompts() > before, 20)
    got = read(f"{ALICE}/got")
    assert got == "zzmar\tx", f"the program got {got!r}"
    # this window does show a list where it may
    fresh()
    type_("zzmar")
    listed()
    close_seance()


@step
def password():
    """A password question, of another program and of nushell itself."""
    open_seance()
    before = prompts()
    type_("bash password.sh pw")
    pause(1)
    enter()
    pause(3)
    type_("zzmar")
    stays_unlisted()
    tab()
    stays_unlisted()
    keys("chord", "ctrl+space")
    stays_unlisted()
    enter()
    wait("the question to end", lambda: prompts() > before, 20)
    got = read(f"{ALICE}/pw")
    assert got == "zzmar\t", f"the question got {got!r}"

    fresh()
    before = prompts()
    type_('input -s "Password: " | save -f pw2')
    pause(1)
    enter()
    pause(3)
    type_("zzmar")
    stays_unlisted(rows=2)
    tab()
    stays_unlisted(rows=2)
    enter()
    wait("nushell's question to end", lambda: prompts() > before, 20)
    got = read(f"{ALICE}/pw2")
    assert got == "zzmar", f"nushell's question got {got!r}"
    # this window does show a list where it may
    fresh()
    type_("zzmar")
    listed()
    close_seance()


@step
def nested_shell():
    """A shell inside the shell keeps nushell's own menu."""
    open_seance()
    before = prompts()
    type_("nu")
    pause(1)
    enter()
    wait("the inner shell's prompt", lambda: prompts() > before, 30)
    pause(2)
    nushells_own_menu()
    close_seance()


@step
def ssh():
    """So does a shell over SSH."""
    open_seance()
    before = prompts("bob")
    type_("ssh bob@localhost")
    pause(1)
    enter()
    wait("the far shell's prompt", lambda: prompts("bob") > before, 60)
    pause(2)
    nushells_own_menu("bob")
    close_seance()


@step
def typing():
    """Typing opens the list and runs nothing; Escape closes it."""
    open_seance()
    fresh()
    before = ran()
    type_("zzmark")
    listed()
    nothing_runs(before)
    keys("key", "escape")
    unlisted("the list to close")
    enter()
    line = ran_after(before)
    assert line == "zzmark", f"ran {line!r}"
    close_seance()


@step
def enter_runs_the_line():
    """Enter with the list open, before anybody moved in it, runs the line as typed."""
    open_seance()
    fresh()
    before = ran()
    type_("zzmark")
    listed()
    enter()
    line = ran_after(before)
    assert line == "zzmark", f"ran {line!r}"
    close_seance()


@step
def enter_takes_after_moving():
    """After a move in the list, Enter takes the row and runs nothing."""
    open_seance()
    fresh()
    before = ran()
    type_("vvkey")
    listed()
    keys("key", "down")
    pause(1)
    enter()
    nothing_runs(before)
    enter()
    line = ran_after(before)
    assert line.strip() in ("vvkeyalpha", "vvkeybravo"), f"ran {line!r}"
    close_seance()


@step
def tab_takes():
    open_seance()
    fresh()
    before = ran()
    type_("wwtab")
    listed()
    tab()
    nothing_runs(before, seconds=2)
    enter()
    line = ran_after(before)
    assert line.strip() in ("wwtabalpha", "wwtabbravo"), f"ran {line!r}"
    close_seance()


@step
def click_takes():
    open_seance()
    fresh()
    before = ran()
    type_("ppclick")
    left, top, _, _ = listed()
    # the first row: under the box's line, and past its mark and picture
    keys("click", left + 60, top + 12)
    nothing_runs(before, seconds=2)
    keys("move", 1276, 796)
    enter()
    line = ran_after(before)
    assert line.strip() in ("ppclickalpha", "ppclickbravo"), f"ran {line!r}"
    close_seance()


@step
def planted():
    """Nothing a folder brings runs while typing, and on Tab none of its nushell code. What git's settings in a
    folder run on Tab is only noted: Tab is the user's own carapace, as in any terminal. CakeOS has one that runs
    none of them and tests that itself; the one in this machine is the plain one."""
    nushell_code = [
        "use ./evil-mod.nu *; evilcmd ",
        "source ./evil-source.nu ",
        "overlay use ./evil-mod.nu; ",
    ]
    folders = {
        "direct": ["git ", "git add ", "git diff ", "git checkout ", "git switch f", "git log ", *nushell_code],
        "included": ["git add ", "git diff ", "git checkout "],
        "submodule": ["git add ", "git diff "],
    }
    # a list must show here, or nothing was looked up at all: the subcommands, the branches
    must_show = {"git ", "git checkout "}
    missing, harm = [], []

    def check(after, into=harm):
        found = marks()
        if found:
            into.append(f"{after} ran {found}")

    def expect_list(what, line):
        if not shows(what):
            missing.append(line)

    open_seance()
    for folder, typed in folders.items():
        fresh()
        marks()
        run_line(f"cd {PLANTED}/{folder}")
        check("cd")
        for line in typed:
            fresh()
            type_(line)
            if line in must_show:
                expect_list(f"a list for {line!r}", line)
            pause(4)
            check(f"typing {line!r}")
            if line == "git " or line not in ("git add ", "git diff ", "git checkout ", *nushell_code):
                continue
            # closed, then asked for
            keys("key", "escape")
            unlisted("the list to close")
            tab()
            wait(f"an answer to Tab after {line!r}", lambda: ink()["count"] > NOTHING, 20)
            pause(4)
            check(f"Tab after {line!r}", notes if line.startswith("git ") else harm)

    # Only make knows make's targets: that waits for Tab, and Tab does ask.
    fresh()
    run_line(f"cd {PLANTED}/direct")
    for line in ["make ", "make al"]:
        fresh()
        type_(line)
        expect_list(f"the note about make after {line!r}", line)
        pause(4)
        check(f"typing {line!r}")
    fresh()
    type_("make ")
    expect_list("the note about make, before Tab", "make ")
    tab()
    wait("Tab to ask make", lambda: machine.execute(f"test -s {MARKS}/make")[0] == 0, 20)
    marks()
    assert not harm, "the folder's own commands ran: " + "; ".join(harm)
    assert not missing, f"no list while typing {missing}, so nothing showed that it was looked up"
    close_seance()


@step
def odd_name():
    """A file whose name holds a second line is taken as one line."""
    open_seance()
    run_line(f"cd {PLANTED}/odd")
    fresh()
    before = ran()
    type_("ls qq")
    listed()
    tab()
    nothing_runs(before, seconds=2)
    enter()
    line = ran_after(before)
    assert "ran-from-a-name" in line, f"the row wasn't taken: {line!r}"
    machine.fail(f"test -e {PLANTED}/odd/ran-from-a-name")
    close_seance()


@step
def only_the_shell():
    """The socket answers the tab's shell and nobody else."""
    open_seance()
    # it does show a list, so the socket is up
    fresh()
    type_("zzmar")
    listed()
    socket = own_socket()
    # the shell itself is answered, so the request is a good one
    fresh()
    run_line(
        f"http post -t application/json --unix-socket {socket} http://seance/line "
        "{line: ls pos: 2 cwd: /} | to json -r | save -f answer"
    )
    answer = read(f"{ALICE}/answer")
    assert "number" in answer, f"the shell got {answer!r}"
    # a program in the tab
    fresh()
    run_line(f"sh outsider.sh {socket} inside")
    # and one beside it
    sh(f"sh {ALICE}/outsider.sh {socket} {ALICE}/outside")
    for who in ["inside", "outside"]:
        status = read(f"{ALICE}/{who}")
        assert status and status != "200", f"a program {who} the tab got {status!r}"
    close_seance()


@step
def stopped():
    """A Seance that answers nothing holds up one key of a prompt, once, and the line still runs."""
    open_seance()
    fresh()
    shell, process, socket = shell_pid(), seance_pid(), own_socket()
    pty = machine.succeed(f"readlink /proc/{shell}/fd/0").strip()
    machine.succeed(f"rm -f {ALICE}/stopped /tmp/trace")
    machine.succeed(
        f"systemd-run --unit suggest-trace strace -f -e trace=connect,clone,clone3 -o /tmp/trace -p {shell}"
    )
    machine.wait_until_succeeds(f"grep -q '^TracerPid:\\s*[1-9]' /proc/{shell}/status")
    machine.succeed(f"kill -STOP {process}")
    try:
        machine.succeed(f"python3 -I {INJECT} {pty} {0.2 * SLOW} \"'x' | save -f {ALICE}/stopped\"")
        pause(2)
        # before Enter: a line that starts to run is told too
        trace = read("/tmp/trace")
        asks = asked_by_the_keys(trace, shell, socket)
        assert asks == 1, f"{asks} keys of one line waited for Seance:\n{trace[-3000:]}"
        machine.succeed(f"python3 -I {INJECT} {pty} 0 '\\r'")
        machine.wait_until_succeeds(f"test -e {ALICE}/stopped", timeout=15 * SLOW)
    finally:
        machine.succeed(f"kill -CONT {process}")
        machine.execute("systemctl stop suggest-trace")
    pause(3)
    fresh()
    type_("zzmar")
    listed("the list again, once Seance goes on")
    close_seance()


def wakeups(process):
    """How often the threads of `process` have gone to sleep and woken."""
    return int(
        machine.succeed(
            f"awk '/^voluntary_ctxt_switches/ {{ n += $2 }} END {{ print n }}' /proc/{process}/task/*/status"
        )
    )


def quiet_for(seconds=10):
    """Wakeups of the shell and of Seance over a quiet stretch."""
    pids = [shell_pid(), seance_pid()]
    pause(5)
    before = [wakeups(p) for p in pids]
    time.sleep(seconds)
    return [wakeups(p) - b for p, b in zip(pids, before)]


@step
def idle():
    """At a quiet prompt nothing wakes that doesn't without the suggestions."""
    open_seance('suggestions = "never"')
    type_("zzmark")
    fresh()
    without = quiet_for()
    open_seance()
    type_("git ")
    used = shows("a list to have been used")
    fresh()
    with_them = quiet_for()
    notes.append(f"idle: shell and Seance woke {with_them} times in 10 s, {without} without suggestions")
    assert with_them[0] <= without[0] + 5, f"the shell wakes: {with_them[0]}, without {without[0]}"
    assert with_them[1] <= without[1] * 1.2 + 10, f"Seance wakes: {with_them[1]}, without {without[1]}"
    machine.fail("pgrep -u alice -x carapace")
    assert used, "no list came, so this measured a shell that had done nothing"
    close_seance()


@step
def nothing_left():
    """Shells that had a list end with their window, and nothing panicked."""
    open_seance()
    type_("zzmar")
    pause(3)
    close_seance()
    wait("no shell and no carapace left", lambda: machine.execute("pgrep -u alice -x 'nu|carapace'")[0] != 0, 20)
    log = machine.succeed("journalctl --no-pager -o cat _SYSTEMD_USER_UNIT=suggest-seance.service")
    log += read("/tmp/hecate.log")
    bad = [l for l in log.splitlines() if "panicked" in l]
    assert not bad, "\n".join(bad)


machine.succeed("chmod -R a+rX /tmp/shots")
machine.copy_from_machine("/tmp/shots", "")
print("notes:\n" + "\n".join(notes))
print(f"total {time.monotonic() - t0:.0f}s")
assert not failures, "failed steps:\n" + "\n".join(failures)
