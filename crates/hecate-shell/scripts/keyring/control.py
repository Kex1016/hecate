"""Unlocks the login keyring in the gnome-keyring-daemon that runs, as PAM's module does: over the
daemon's control socket, with the password on stdin. The daemon's own `--unlock` starts a second
daemon and leaves the first one locked.

Exit code: 0 unlocked, 1 the daemon said no, 2 no daemon listens.
"""

import os
import socket
import struct
import sys

UNLOCK = 1
LIMIT = 10


def main():
    folder = os.environ.get("GNOME_KEYRING_CONTROL") or os.path.join(
        os.environ.get("XDG_RUNTIME_DIR", "/nonexistent"), "keyring"
    )
    password = sys.stdin.buffer.read()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as daemon:
        daemon.settimeout(LIMIT)
        try:
            daemon.connect(os.path.join(folder, "control"))
        except OSError:
            return 2
        try:
            # a byte for the daemon to read our credentials with, then one packet
            daemon.sendall(b"\0")
            daemon.sendall(struct.pack(">III", 12 + len(password), UNLOCK, len(password)) + password)
            answer = b""
            while len(answer) < 8:
                part = daemon.recv(8 - len(answer))
                if not part:
                    return 1
                answer += part
        except OSError:
            return 1
    return 0 if struct.unpack(">II", answer) == (8, 0) else 1


if __name__ == "__main__":
    sys.exit(main())
