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
*"start --no-ask-password"*)
    [ ! -e "$STATE/broken" ] || exit 1
    ;;
*" stop "*) rm -f "$STATE/unit" "$STATE/steam" "$STATE/game" ;;
esac'
    stub steam 'echo "steam $*" >>"$STATE/log"
[ ! -e "$STATE/stuck" ] || exec "$real_sleep" 600
[ "$1" != -shutdown ] || [ -e "$STATE/hung" ] || rm -f "$STATE/steam" "$STATE/unit"'
    stub pgrep 'case "$*" in
*"-x steam"*) [ -e "$STATE/steam" ] ;;
*SteamLaunch*)
    [ -e "$STATE/game" ] || exit 1
    echo "77 /x/reaper SteamLaunch AppId=730 -- game"
    # a game that quits while it is waited for
    [ ! -e "$STATE/quits" ] || rm "$STATE/game"
    ;;
esac'
    stub notify-send 'echo "notify $*" >>"$STATE/log"'
    # Units run at once and in turn: what one leaves behind is there when systemd-run returns.
    stub systemd-run 'echo "systemd-run $*" >>"$STATE/log"
case "$*" in *--unit=*) [ ! -e "$STATE/nounit" ] || exit 0 ;; esac
while [[ "$1" = -* ]]; do shift; done
case $1 in *steamos-update-host) exec "$@" ;; esac'
    stub hecate-shell 'echo "hecate-shell $*" >>"$STATE/log"
[ ! -e "$STATE/noshell" ]'
    stub check 'exit "$(cat "$STATE/check")"'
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
HECATE_STEAM_UPDATE_CONF=/none "$shims/pkexec" --disable-internal-agent \
    /usr/bin/steamos-polkit-helpers/steamos-update check 2>/dev/null || code=$?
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

# Steam's updater. HECATE_STEAM_UPDATE_CONF is /etc/hecate/steam-update.
export XDG_RUNTIME_DIR=$tmp/run HECATE_STEAM_UPDATE_CONF=$tmp/steam-update
mkdir -p "$XDG_RUNTIME_DIR"
update() { code=0; out=$("$real_timeout" 20 "$shims/steamos-polkit-helpers/steamos-update" "$@" 2>"$STATE/err") || code=$?; }

# Steam checks before it installs
offer() { echo 0 >"$STATE/check"; update check; [ "$code" = 0 ] || fail "nothing was offered"; }

session
for args in "" check; do
    # shellcheck disable=SC2086
    update $args
    [ "$code" = 7 ] || fail "steamos-update $args exits $code where nothing is set up"
done

printf 'check=%s\nunit=os-update.service\nlog=%s\nbegins===> Rebuilding\n' \
    "$tmp/bin/check" "$tmp/update.log" >"$HECATE_STEAM_UPDATE_CONF"
session
update --supports-duplicate-detection
[ "$code" = 0 ] || fail "--supports-duplicate-detection exits $code"
update --frobnicate
[ "$code" = 7 ] || fail "an unknown argument exits $code"
[ ! -s "$STATE/log" ] || fail "a question about the helper ran something"

for want in "0 0" "7 7" "1 1" "124 1"; do
    session
    echo "${want% *}" >"$STATE/check"
    for flag in "" --enable-duplicate-detection; do
        # shellcheck disable=SC2086
        update $flag check
        [ "$code" = "${want#* }" ] || fail "check answers ${want% *}, Steam is told $code"
    done
    ! logged "start --no-ask-password" || fail "a check installed something"
done

# "install" without an update found (Steam's client has one, or its first-run setup) does nothing
session
echo 7 >"$STATE/check"
update check
update --enable-duplicate-detection
[ "$code" = 7 ] || fail "an install of nothing exits $code"
! logged "start --no-ask-password" || fail "installed what no check found"

# installed for the next start, then asked about; nothing here restarts anything
session
offer
update --enable-duplicate-detection
[ "$code" = 0 ] || fail "an update that worked exits $code"
[ "$out" = "100%" ] || fail "said $out"
logged "start --no-ask-password os-update.service" || fail "the unit wasn't started"
logged "hecate-shell msg restart ask" || fail "nobody was asked to restart"
update
[ "$code" = 7 ] || fail "installed twice after one check"

session broken
offer
update
[ "$code" = 1 ] || fail "an update that failed exits $code"
[ -z "$out" ] || fail "a failed update said $out"
logged "notify" || fail "a failed update isn't said"
! logged "restart ask" || fail "asked to restart after a failed update"

# not over a game: once it is closed
session game quits
offer
update
[ "$code" = 0 ] || fail "an update beside a game exits $code"
grep -A1 notify "$STATE/log" | grep -q "restart ask" || fail "the game was asked over, or nobody was"

session noshell
offer
update
[ "$code" = 0 ] || fail "an update without a shell exits $code"
logged "notify" || fail "an update without a shell isn't said"

# the unit went away without a word
session nounit
offer
update
[ "$code" = 1 ] || fail "an update that vanished exits $code"

# how far it is, from Nix's lines
progress() {
    session unit
    mkdir -p "$XDG_RUNTIME_DIR/hecate-steam-update"
    rm -f "$XDG_RUNTIME_DIR"/hecate-steam-update/*
    touch -d '1 minute ago' "$XDG_RUNTIME_DIR/hecate-steam-update/started"
    printf '%s\n' "$@" >"$tmp/update.log"
    # `unit` never says it is done here, so what it printed until then is the answer
    out=$("$real_timeout" 1 "$shims/steamos-update" 2>/dev/null) || true
}
progress "==> Fetching" "these 2 paths will be fetched (1 MiB)" "copying path 'a' from 'b'..."
[ "$out" = "1%" ] || fail "before the build it is at $out"
progress "copying path 'a' from 'b'..." "==> Rebuilding the system" "this derivation will be built:" \
    "these 3 paths will be fetched (1 MiB)" "copying path 'a' from 'b'..." "building 'c'..."
[ "$out" = "50%" ] || fail "halfway it is at $out"
progress "==> Rebuilding the system" "this path will be fetched" "copying path 'a'" "copying path 'b'"
[ "$out" = "95%" ] || fail "with more than was said it is at $out"
progress "==> Rebuilding the system"
[ "$out" = "5%" ] || fail "with nothing said it is at $out"
touch -d '1 hour ago' "$tmp/update.log"
out=$("$real_timeout" 1 "$shims/steamos-update" 2>/dev/null) || true
[ "$out" = "1%" ] || fail "an older run's log says $out"

echo "hecate-steam: all checks passed"
