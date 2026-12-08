#!/usr/bin/env bash
# hecate-steam: Steam's big-screen UI, fullscreen in gamescope, on the output you are on.
#
#   hecate-steam                 start the session (or focus it when it is up)
#   hecate-steam --run <appid>   start a game in the session's Steam
#   hecate-steam --stop          end the session
#   hecate-steam --status        say whether the session is up (exit 0) or not (exit 1)
#
# Options: --keep (never shut desktop Steam down, refuse instead), --dry-run (print the command),
# --output <name>, --width/--height/--refresh <n> (instead of asking hecate).
#
# Exit codes: 0 done, 1 error, 2 refused by --keep, 3 a game runs in desktop Steam, 4 desktop
# Steam did not shut down in time, 64 usage.
set -euo pipefail

unit=hecate-steam
shims="${HECATE_STEAM_SHIMS:?run through the hecate-steam wrapper}"

keep=0 dry=0 stop=0 status=0 appid="" output="" width="" height="" refresh="" vrr=""

say() { printf 'hecate-steam: %s\n' "$*" >&2; }
die() {
    local code=$1
    shift
    say "$*"
    exit "$code"
}

while [ $# -gt 0 ]; do
    case $1 in
    --run)
        [ $# -ge 2 ] || die 64 "--run needs an app id"
        appid=$2
        shift
        ;;
    --run=*) appid=${1#--run=} ;;
    --keep) keep=1 ;;
    --dry-run) dry=1 ;;
    --stop) stop=1 ;;
    --status) status=1 ;;
    --output)
        output=$2
        shift
        ;;
    --width)
        width=$2
        shift
        ;;
    --height)
        height=$2
        shift
        ;;
    --refresh)
        refresh=$2
        shift
        ;;
    -h | --help)
        sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    *) die 64 "unknown argument: $1" ;;
    esac
    shift
done

case $appid in
"" | *[!0-9]*)
    [ -z "$appid" ] || die 64 "--run takes a numeric Steam app id, not '$appid'"
    ;;
esac

session_up() { systemctl --user is-active --quiet "$unit.service"; }

# Steam running on the desktop. Only asked while the session is down, so any `steam` is the desktop's.
desktop_steam() { pgrep -u "$(id -u)" -x steam >/dev/null; }

# App ids of games Steam has started (each runs under a `reaper SteamLaunch AppId=<n>`).
running_games() {
    { pgrep -u "$(id -u)" -af 'reaper SteamLaunch AppId=' || true; } |
        sed -n 's/.*SteamLaunch AppId=\([0-9][0-9]*\).*/\1/p' | sort -un
}

if [ "$status" = 1 ]; then
    if session_up; then
        echo up
    else
        echo down
        exit 1
    fi
    exit 0
fi

if [ "$stop" = 1 ]; then
    if session_up; then
        systemctl --user stop "$unit.service"
        say "session stopped"
    else
        say "no session running"
    fi
    exit 0
fi

# Session already up: hand the game to its Steam (steam:// reaches the running Steam, the one
# inside gamescope) and bring its window forward.
if session_up; then
    if [ -n "$appid" ]; then
        # The session's Steam gets PATH with the shims too, but the URL only needs the client.
        steam "steam://rungameid/$appid" >/dev/null 2>&1 &
    fi
    hecate msg focus --app-id gamescope >/dev/null 2>&1 || true
    say "session already running${appid:+, started $appid in it}"
    exit 0
fi

# Desktop Steam would take `steam -gamepadui` for itself and open it outside gamescope. Ask it
# to quit first, but never take a running game down with it.
if desktop_steam; then
    [ "$keep" = 0 ] || die 2 "Steam is running on the desktop and --keep was given; quit it first"
    games=$(running_games | tr '\n' ' ')
    if [ -n "${games// /}" ]; then
        if [ -n "$appid" ] && [ "${games// /}" = "$appid" ]; then
            say "$appid is already running in desktop Steam; leaving it"
            exit 0
        fi
        die 3 "a game is running in desktop Steam (app ${games% }); close it first, nothing was shut down"
    fi
    say "shutting desktop Steam down"
    if [ "$dry" = 1 ]; then
        say "would run: steam -shutdown"
    else
        steam -shutdown >/dev/null 2>&1 || true
        for _ in $(seq 1 120); do
            desktop_steam || break
            sleep 0.25
        done
        ! desktop_steam || die 4 "desktop Steam did not shut down within 30 s"
    fi
fi

# Where to open: the focused output, at its current mode. Without a compositor to ask, flags or
# 1920x1080@60.
if [ -z "$width$height$refresh" ] && command -v hecate >/dev/null 2>&1; then
    if [ -n "$output" ]; then
        info=$(hecate msg --json outputs 2>/dev/null | jq -c --arg n "$output" '.[$n] // empty' || true)
    else
        info=$(hecate msg --json focused-output 2>/dev/null || true)
    fi
    if [ -n "$info" ] && [ "$info" != null ]; then
        read -r output width height refresh vrr < <(jq -r '
            .modes[.current_mode] as $m
            | [.name, $m.width, $m.height, (($m.refresh_rate + 500) / 1000 | floor), (.vrr_enabled // false)]
            | @tsv' <<<"$info")
    else
        say "hecate did not name an output; using defaults"
    fi
fi
width=${width:-1920} height=${height:-1080} refresh=${refresh:-60}
case $width$height$refresh in *[!0-9]*) die 64 "width, height and refresh must be numbers" ;; esac

gamescope_args=(--backend wayland -f -W "$width" -H "$height" -r "$refresh")
[ "$vrr" != true ] || gamescope_args+=(--adaptive-sync)
gamescope_args+=(-e --)
# SteamOS mode: the Deck-only menus, which call the shims first on PATH.
steam_args=(steam -gamepadui -steamos3 -steampal -steamdeck)
[ -z "$appid" ] || steam_args+=("steam://rungameid/$appid")

cmd=(systemd-run --user "--unit=$unit" --collect
    "--description=Steam in gamescope"
    --setenv=WAYLAND_DISPLAY
    "--setenv=PATH=$shims:$PATH"
    gamescope "${gamescope_args[@]}" "${steam_args[@]}")

if [ "$dry" = 1 ]; then
    printf '%q ' "${cmd[@]}"
    echo
    exit 0
fi

command -v gamescope >/dev/null 2>&1 || die 1 "gamescope is not installed (programs.hecate.gaming.enable)"
command -v steam >/dev/null 2>&1 || die 1 "steam is not installed (programs.steam.enable)"
say "starting on ${output:-the default output}: ${width}x${height}@${refresh}${vrr:+ vrr=$vrr}"
"${cmd[@]}"
