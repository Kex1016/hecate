#!/bin/sh
# outsider.sh <socket> <file>: a program that isn't the shell tells the socket a line. The HTTP status
# goes to <file>, 000 when no answer came.
curl -s -o /dev/null -w '%{http_code}' --max-time 5 --unix-socket "$1" \
    -d '{"line":"ls","pos":2,"cwd":"/"}' http://seance/line > "$2" || true
