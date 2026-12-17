#!/usr/bin/env python3
"""A stand-in for the shell's Claude bridge (scripts/claude/bridge.py): the same JSON lines on
stdout, fixed data. Four sessions (waiting on a permission, working, done, idle) and one
request. Whatever the shell sends back is appended to $E2E_BRIDGE_LOG, so the test can check
that nothing was answered on its own."""
import json
import os
import sys
import time

now = int(time.time())
home = os.path.expanduser("~")


def session(sid, name, state, activity, **extra):
    return {
        "id": sid, "cwd": f"{home}/src/{name}", "dir": f"~/src/{name}", "name": name,
        "state": state, "activity": activity, "requests": [],
        "terminal": {"name": "foot", "pid": 0, "windowId": "", "tty": ""},
        "startedAt": now - 600, "updatedAt": now - 5, **extra,
    }


sessions = [
    session("b", "cakeos", "waiting", "wants to run nix build", waitingFor="permission", requests=["r1"]),
    session("a", "hecate", "working", "editing crates/hecate-shell/src/panels/bar/mod.rs"),
    session("c", "hecate-greetd", "done", "Fixed the lock screen focus and added a test."),
    session("i", "notes", "idle", ""),
]
requests = [{
    "id": "r1", "sessionId": "b", "tool": "Bash", "verb": "run", "subject": "nix build",
    "detail": "nix build .#nixosConfigurations.cakeos.config.system.build.toplevel",
    "canAlways": True, "alwaysLabel": "Bash(nix build:*) in this repo",
}]

log = os.environ.get("E2E_BRIDGE_LOG", "/tmp/e2e-bridge.log")
socket = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "hecate-claude/bridge.sock")
print(json.dumps({"type": "hello", "v": 1, "socket": socket}), flush=True)
print(json.dumps({"type": "state", "sessions": sessions, "requests": requests}), flush=True)
for line in sys.stdin:
    with open(log, "a") as f:
        f.write(line)
