#!/usr/bin/env bash
# What Steam's steamos-update helper does outside Steam's sandbox, as the user.
#
#   steamos-update-host check     exit 0: an update is there, 7: none, 1: couldn't tell
#   steamos-update-host install   installs it for the next start, printing "NN%"; exit 0 or 1,
#                                 or 7 when no check has found one since the last install
#
# The system says how in /etc/hecate/steam-update (programs.hecate.gaming.steamSession.update);
# without that file there is never an update. The install is a system unit that polkit lets the
# user start, so it needs no password and outlives Steam. `run` (its own user unit) starts it and
# waits; `restart` (another) then asks to restart, once no game runs. Neither depends on Steam or
# on the helper still being there.
set -euo pipefail

conf=${HECATE_STEAM_UPDATE_CONF:-/etc/hecate/steam-update}
state=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/hecate-steam-update
self=${HECATE_STEAM_UPDATE_HOST:-$0}
# hecate-shell is in the user's profile, which a user unit's PATH may not have.
PATH=$PATH:/etc/profiles/per-user/$(id -un)/bin:/run/current-system/sw/bin

say() { echo "[hecate-steam] steamos-update: $*" >&2; }
value() { sed -n "s/^$1=//p" "$conf" | head -n 1; }
notify() { notify-send -a Steam -i steam "$@" >/dev/null 2>&1 || true; }
active() { systemctl --user is-active --quiet "$1.service"; }
game_runs() { pgrep -u "$(id -u)" -f 'reaper SteamLaunch AppId=' >/dev/null; }

if [ ! -r "$conf" ]; then
    say "no updates from Steam on this system"
    exit 7
fi

# How far the build is, from Nix's own lines after the last one that begins the build: what it
# said it would fetch and build, and what it has begun since. Never 100 before it is done.
percent() {
    local log
    log=$(value log)
    # an older run's log says nothing about this one
    if [ -z "$log" ] || [ ! "$log" -nt "$state/started" ]; then
        echo 1
        return
    fi
    awk -v from="$(value begins)" '
        from == "" || index($0, from) == 1 { if (!on || from != "") { on = 1; all = done = 0 } }
        !on { next }
        /^this .* will be (built|fetched)/ { all += 1 }
        /^these [0-9]+ .* will be (built|fetched)/ { all += $2 }
        /^(copying path|building) \047/ { done += 1 }
        END {
            p = !on ? 1 : !all ? 5 : 5 + int(90 * done / all)
            print (p > 95 ? 95 : p)
        }' "$log"
}

case ${1:-} in
check)
    # Being installed right now: Steam's "install" then follows that.
    ! active hecate-steam-update || exit 0
    code=0
    timeout -k 5 180 "$(value check)" || code=$?
    case $code in
    0)
        mkdir -p "$state"
        touch "$state/offered"
        ;;
    7)
        rm -f "$state/offered"
        exit 7
        ;;
    *)
        say "the check failed ($code)"
        exit 1
        ;;
    esac
    ;;
install)
    mkdir -p "$state"
    if ! active hecate-steam-update; then
        # Steam's button says "install" for the system when only the client has an update, and its
        # first-run setup does without asking anybody (if it checks first, that still goes through).
        if [ ! -e "$state/offered" ]; then
            say "no check found an update"
            exit 7
        fi
        rm -f "$state/result"
        touch "$state/started"
        systemd-run --user --collect --quiet --unit=hecate-steam-update "$self" run || {
            # somebody else's got in first
            active hecate-steam-update || exit 1
        }
    fi
    last=0
    while [ ! -e "$state/result" ]; do
        if ! active hecate-steam-update && [ ! -e "$state/result" ]; then
            say "the update stopped without saying how it went"
            exit 1
        fi
        p=$(percent)
        if [ "$p" -gt "$last" ]; then
            last=$p
            echo "$p%"
        fi
        sleep 1
    done
    [ "$(cat "$state/result")" = 0 ] || exit 1
    echo "100%"
    ;;
run)
    mkdir -p "$state"
    code=0
    systemctl start --no-ask-password "$(value unit)" || code=1
    # In place at once: the helper reads it as soon as it is there.
    echo "$code" >"$state/result.new"
    mv "$state/result.new" "$state/result"
    if [ "$code" != 0 ]; then
        notify "The update failed" "journalctl -u $(value unit) says why."
        exit 1
    fi
    rm -f "$state/offered"
    systemd-run --user --collect --quiet --unit=hecate-steam-restart "$self" restart ||
        say "already waiting to ask about the restart"
    ;;
restart)
    # The question takes the pad, and a restart loses what a game hasn't saved.
    if game_runs; then
        notify "Update installed" "It starts with the next restart. You'll be asked once the game is closed."
        while game_runs; do sleep 5; done
    fi
    # A shell that is restarting is back in a moment.
    for _ in 1 2 3 4 5; do
        ! hecate-shell msg restart ask || exit 0
        sleep 2
    done
    notify "Update installed" "It starts with the next restart."
    ;;
*)
    say "check or install"
    exit 64
    ;;
esac
