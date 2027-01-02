"""icloud-drive-signin.sh against a stand-in for rclone, in a terminal of its own:
python3 crates/hecate-shell/scripts/apple/test_signin.py"""
import json
import os
import pty
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = Path(os.environ.get("SIGNIN_SCRIPT", HERE / "icloud-drive-signin.sh"))

# Notes its command line, and answers the few commands the script uses: a sign-in that asks for a code.
RCLONE = r'''
import http.server, json, os, socketserver, sys
argv = sys.argv[1:]
here = os.path.dirname(os.path.abspath(__file__))
ASK = {"State": "2fa", "Option": {"Help": "Two-factor code"}, "Error": "", "Result": ""}
DONE = {"State": "", "Option": None, "Error": "", "Result": ""}
def note(name, what):
    with open(os.path.join(here, name), "a") as f:
        f.write(json.dumps(what) + "\n")
note("argv", ["rclone", *argv])
class Rc(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        note("calls", [self.path, body])
        out = DONE if body["opt"].get("continue") else ASK
        if body["opt"].get("result") == "111111":
            out = {"error": 'srpInit: Get "https://idmsa.apple.com/appleauth/auth/authorize/signin?response_type=code": '
                            "dial tcp: lookup idmsa.apple.com: no such host", "input": body}
        if body["opt"].get("result") == "000000":
            out = {"error": "validate2FACode failed: -21669", "input": body}
        data = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(data))); self.end_headers()
        self.wfile.write(data)
    def address_string(self): return "peer"
    def log_message(self, *a): pass
if argv[:1] == ["rcd"]:
    path = argv[argv.index("--rc-addr") + 1].removeprefix("unix://")
    socketserver.UnixStreamServer(path, Rc).serve_forever()
elif argv[:1] == ["obscure"]:
    print("obscured-" + sys.stdin.read())
elif argv[:1] == ["config"] and argv[1] in ("create", "update"):
    print(json.dumps(DONE if "--continue" in argv else ASK))
'''


@unittest.skipUnless(all(map(shutil.which, ("bash", "curl", "jq"))), "needs bash, curl and jq")
class SignIn(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        (self.dir / "run").mkdir(0o700)
        self.program("rclone", f"#!{sys.executable}\n{RCLONE}")
        for name in ("curl", "jq"):
            self.program(name, f'#!/bin/sh\nprintf "%s\\n" "{name} $*" >> "{self.dir}/argv"\nexec {shutil.which(name)} "$@"\n')

    def program(self, name, text):
        path = self.dir / name
        path.write_text(text)
        path.chmod(path.stat().st_mode | stat.S_IXUSR)

    def sign_in(self, *answers):
        """Types each answer when the script asks for it; what the terminal showed."""
        env = {**os.environ, "PATH": f"{self.dir}:{os.environ['PATH']}", "XDG_RUNTIME_DIR": str(self.dir / "run")}
        pid, tty = pty.fork()
        if pid == 0:
            os.execvpe("bash", ["bash", str(SCRIPT), "icloud", "me@example.org"], env)
        shown, ends = b"", time.monotonic() + 20
        waiting = list(zip((b"Apple ID password:", b">", b"close this window."), answers))
        while time.monotonic() < ends:
            try:
                shown += os.read(tty, 4096)
            except OSError:
                break
            if waiting and shown.rstrip().endswith(waiting[0][0]):
                time.sleep(0.2)  # the prompt comes before the echo goes off
                os.write(tty, waiting.pop(0)[1].encode() + b"\n")
        os.close(tty)
        os.waitpid(pid, 0)
        return shown.decode()

    def calls(self):
        return [json.loads(l) for l in (self.dir / "calls").read_text().splitlines()]

    def test_the_password_and_the_code_are_on_no_command_line(self):
        shown = self.sign_in("hunter2", "123456", "")
        self.assertIn("iCloud Drive is ready", shown)
        self.assertNotIn("hunter2", shown)
        argv = (self.dir / "argv").read_text()
        for secret in ("hunter2", "123456"):
            self.assertNotIn(secret, argv)
        (path, create), (_, answer) = self.calls()
        self.assertEqual(path, "/config/create")
        self.assertEqual(create["parameters"], {"apple_id": "me@example.org", "password": "obscured-hunter2"})
        self.assertEqual((answer["opt"]["state"], answer["opt"]["result"]), ("2fa", "123456"))
        self.assertEqual(list((self.dir / "run").iterdir()), [], "nothing is left behind")

    def test_a_wrong_code_says_so_without_repeating_the_request(self):
        shown = self.sign_in("hunter2", "000000", "")
        self.assertIn("did not accept the two-factor code", shown)
        self.assertNotIn("hunter2", shown)
        self.assertIn('"delete"', (self.dir / "argv").read_text(), "a sign-in that failed leaves no remote")

    def test_no_network_is_not_called_a_wrong_code(self):
        shown = self.sign_in("hunter2", "111111", "")
        self.assertIn("Could not reach Apple's servers", shown)
        self.assertNotIn("two-factor code. Codes expire", shown)


if __name__ == "__main__":
    unittest.main()
