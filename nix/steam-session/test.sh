#!/usr/bin/env bash
# hecate-steam --stop and the shims against stand-ins for systemd, pgrep, Steam and notify-send.
# Run by the package's install check: test.sh <libexec/hecate-steam>.
set -euo pipefail

dir=$1
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export STATE=$tmp/state
mkdir -p "$tmp/bin" "$STATE"

real_timeout=$(command -v timeout)
real_sleep=$(command -v sleep)
export real_timeout real_sleep

stub() {
    printf '#!%s\n%s\n' "$BASH" "$2" >"$tmp/bin/$1"
    chmod +x "$tmp/bin/$1"
}
# The unit and Steam are up while their files exist; every call is logged. shellcheck can't see
# into the stand-ins, whose variables are meant for them.
# shellcheck disable=SC2016
{
    stub systemctl 'echo "systemctl $*" >>"$STATE/log"
case "$*" in
*is-active*) [ -e "$STATE/unit" ] ;;
*" stop "*) rm -f "$STATE/unit" "$STATE/steam" "$STATE/game" ;;
esac'
    stub steam 'echo "steam $*" >>"$STATE/log"
[ ! -e "$STATE/stuck" ] || exec "$real_sleep" 600
[ "$1" != -shutdown ] || [ -e "$STATE/hung" ] || rm -f "$STATE/steam" "$STATE/unit"'
    stub pgrep 'case "$*" in
*"-x steam"*) [ -e "$STATE/steam" ] ;;
*SteamLaunch*) [ ! -e "$STATE/game" ] || echo "77 /x/reaper SteamLaunch AppId=730 -- game" ;;
esac'
    stub notify-send 'echo "notify $*" >>"$STATE/log"'
    stub systemd-run 'echo "systemd-run $*" >>"$STATE/log"'
    stub sleep ':'
    # a second is enough here
    stub timeout 'echo "timeout $*" >>"$STATE/log"
exec "$real_timeout" -k 1 1 "${@:4}"'
}
export PATH=$tmp/bin:$PATH HECATE_STEAM_SHIMS=$dir/shims HECATE_STEAM_MANGOAPP=/none/mangoapp

fail() {
    echo "FAILED: $*" >&2
    cat "$STATE/log" >&2 || true
    exit 1
}
session() {
    rm -rf "$STATE"
    mkdir -p "$STATE"
    touch "$STATE/log"
    for f in "$@"; do touch "$STATE/$f"; done
}
run() { code=0; "$real_timeout" 20 "$dir/hecate-steam" "$@" 2>"$STATE/err" || code=$?; }
logged() { grep -qF -- "$1" "$STATE/log"; }

session
run --stop
[ "$code" = 0 ] || fail "--stop without a session exits $code"
! logged "stop hecate-steam" || fail "stopped a unit that wasn't up"

# a game keeps the session up, and says so where there is no terminal
session unit steam game
run --stop
[ "$code" = 3 ] || fail "--stop with a game running exits $code"
[ -e "$STATE/unit" ] || fail "the session ended under a running game"
! logged "steam -shutdown" || fail "Steam was told to quit under a running game"
logged "notify" || fail "no notification"
grep -q 730 "$STATE/err" || fail "the game isn't named"

# no game: Steam quits by itself, and the unit ends with it
session unit steam
run --stop
[ "$code" = 0 ] || fail "--stop exits $code"
logged "steam -shutdown" || fail "Steam wasn't asked to quit"
! logged "stop hecate-steam" || fail "the unit was stopped though Steam quit"

# Steam doesn't answer: ended after the wait
session unit steam hung
run --stop
[ "$code" = 0 ] || fail "--stop with a hung Steam exits $code"
logged "stop hecate-steam.service" || fail "a hung Steam was left running"

# ... nor does the command that asks it
session unit steam stuck
run --stop
[ "$code" = 0 ] || fail "--stop with a Steam that never answers exits $code"
logged "timeout -k 5 30 steam -shutdown" || fail "asking Steam to quit has no time limit"
logged "stop hecate-steam.service" || fail "a Steam that never answers was left running"

# the same for desktop Steam, before the session starts
session steam stuck
run --output X --width 1280 --height 720 --refresh 60
[ "$code" = 4 ] || fail "starting beside a Steam that never answers exits $code"

# --force: asked first all the same
session unit steam game hung
run --stop --force
[ "$code" = 0 ] || fail "--stop --force exits $code"
logged "steam -shutdown" || fail "--force didn't ask Steam first"
[ ! -e "$STATE/unit" ] || fail "--force left the session up"

# gamescope still up before Steam is
session unit
run --stop
logged "stop hecate-steam.service" || fail "a session without Steam stayed up"

# pkexec: Steam's helpers are ours, by name or by SteamOS's path; anything else isn't
shims=$dir/shims
code=0
"$shims/pkexec" --disable-internal-agent /usr/bin/steamos-polkit-helpers/steamos-update check 2>/dev/null || code=$?
[ "$code" = 7 ] || fail "pkexec steamos-update exits $code"
code=0
"$shims/pkexec" steamos-format-sdcard /dev/null 2>/dev/null || code=$?
[ "$code" = 1 ] || fail "pkexec steamos-format-sdcard exits $code"
for cmd in "touch $tmp/ran" "$tmp/bin/steam x" pkexec; do
    session
    # shellcheck disable=SC2086
    ! "$shims/pkexec" $cmd 2>"$STATE/err" || fail "pkexec $cmd ran"
    grep -q /run/wrappers/bin/pkexec "$STATE/err" || fail "pkexec $cmd didn't go to the real one"
done
if [ -e "$tmp/ran" ] || logged "steam x"; then
    fail "pkexec ran a command as the user"
fi

echo "hecate-steam: all checks passed"
