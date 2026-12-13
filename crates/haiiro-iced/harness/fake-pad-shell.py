#!/usr/bin/env python3
"""A stand-in for the shell's end of the pad route (haiiro_iced::pad::route), for headless
screenshots of an app's pad layout without a pad or a shell.

    fake-pad-shell.py <socket> <script>

Serves <socket>; the first app that connects gets the hello, then the script's lines in order
(the wire format: `on one`, `cmd tab 1`, `stick 0.8 0`, `off`, ...). `sleep <ms>` pauses,
`#` lines are skipped. <script> may be a FIFO: lines are sent as they are written, so a harness
can step the pad between its screenshots (keep a writer open, `exec 7<>fifo`). The real shell sends only to the focused window's app; this sends to
whoever connects.
"""
import os, socket, sys, threading, time

path, script = sys.argv[1], sys.argv[2]
try:
    os.unlink(path)
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path)
srv.listen(4)

def serve(conn):
    with conn:
        conn.sendall(b"hecate-pad 1\n")
        for l in open(script):
            l = l.strip()
            if not l or l.startswith("#"):
                continue
            if l.startswith("sleep "):
                time.sleep(int(l.split()[1]) / 1000)
                continue
            print(f"pad-shell: {l}", flush=True)
            conn.sendall((l + "\n").encode())
        time.sleep(3600)

while True:
    c, _ = srv.accept()
    threading.Thread(target=serve, args=(c,), daemon=True).start()
