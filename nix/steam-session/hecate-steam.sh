#!/usr/bin/env bash
# hecate-steam: Steam's big-screen UI, fullscreen in gamescope, on the output you are on.
#
#   hecate-steam                 start the session (or focus it when it is up)
#   hecate-steam --run <appid>   start a game in the session's Steam
#   hecate-steam --stop          end the session (not while a game runs in it, see --force)
#   hecate-steam --status        say whether the session is up (exit 0) or not (exit 1)
#
# Options: --keep (never shut desktop Steam down, refuse instead), --dry-run (print the command),
# --output <name>, --width/--height/--refresh <n> (instead of asking hecate), --force (--stop even
# with a game running: what it hasn't saved is lost).
#
# Exit codes: 0 done, 1 error, 2 refused by --keep, 3 a game is running and nothing was shut down,
# 4 desktop Steam did not shut down in time, 64 usage.
set -euo pipefail

unit=hecate-steam
shims="${HECATE_STEAM_SHIMS:?run through the hecate-steam wrapper}"
mangoapp="${HECATE_STEAM_MANGOAPP:?run through the hecate-steam wrapper}"

keep=0 dry=0 stop=0 force=0 status=0 appid="" output="" width="" height="" refresh="" vrr=""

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
    --force) force=1 ;;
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
        sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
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

# Steam running anywhere: the session's while it is up, else the desktop's (the two never run at
# the same time).
steam_runs() { pgrep -u "$(id -u)" -x steam >/dev/null; }

# Wait up to 30 s for a command to fail.
until_not() {
    for _ in $(seq 1 120); do
        "$@" || return 0
        sleep 0.25
    done
    ! "$@"
}

# Ask Steam to quit, for 30 s at most: beside a Steam that hangs, `steam -shutdown` may never
# return, and Sunshine waits for `--stop` before it ends a stream.
quit_steam() { timeout -k 5 30 steam -shutdown >/dev/null 2>&1 || true; }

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

# Ending the unit signals Steam and the game together, so the game can't save and Steam can't sync
# it. Refuse while one runs, and let Steam close by itself first; the unit ends with it.
if [ "$stop" = 1 ]; then
    if ! session_up; then
        say "no session running"
        exit 0
    fi
    games=$(running_games | tr '\n' ' ')
    games=${games% }
    if [ -n "$games" ] && [ "$force" = 0 ]; then
        # "Switch to Desktop" and the launcher's "Stop" have no terminal to read this in.
        [ -t 2 ] || notify-send -a Steam -i steam "Close the game first" \
            "A game is still running in Steam (app $games). The session stays up." >/dev/null 2>&1 || true
        die 3 "a game is running in the session (app $games); close it first or use --force, nothing was stopped"
    fi
    if steam_runs && command -v steam >/dev/null 2>&1; then
        say "asking Steam to quit"
        quit_steam
        until_not session_up || say "Steam did not quit within 30 s; ending it"
    fi
    if session_up; then
        systemctl --user stop "$unit.service"
    fi
    say "session stopped"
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
if steam_runs; then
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
        quit_steam
        until_not steam_runs || die 4 "desktop Steam did not shut down within 30 s"
    fi
fi

# Where to open: the output of the focused window (focused-output alone flips with the pointer,
# found on David's PC), else the focused output; at its logical size (a rotated or scaled output
# is not its mode's size) and its current refresh. Without a compositor to ask, flags or
# 1920x1080@60.
if [ -z "$width$height$refresh" ] && command -v hecate >/dev/null 2>&1; then
    if [ -z "$output" ]; then
        output=$(hecate msg --json focused-window 2>/dev/null | jq -r '.output // empty' 2>/dev/null || true)
    fi
    if [ -n "$output" ]; then
        info=$(hecate msg --json outputs 2>/dev/null | jq -c --arg n "$output" '.[$n] // empty' || true)
    else
        info=$(hecate msg --json focused-output 2>/dev/null || true)
    fi
    if [ -n "$info" ] && [ "$info" != null ]; then
        # "|"-separated: tabs are IFS whitespace, so an empty field would shift the rest.
        IFS='|' read -r output width height refresh vrr < <(jq -r '
            (if .current_mode == null then null else .modes[.current_mode] end) as $m
            | [.name,
               (.logical.width // $m.width // "" | if type == "number" then round else . end),
               (.logical.height // $m.height // "" | if type == "number" then round else . end),
               (if $m == null then "" else (($m.refresh_rate + 500) / 1000 | floor) end),
               (.vrr_enabled // false)]
            | map(tostring) | join("|")' <<<"$info")
    else
        say "hecate did not name an output; using defaults"
        output=""
    fi
fi
width=${width:-1920} height=${height:-1080} refresh=${refresh:-60}
case $width$height$refresh in *[!0-9]*) die 64 "width, height and refresh must be numbers" ;; esac

# The performance overlay and frame limiter in Steam's quick access menu: Steam writes the
# overlay preset to MANGOHUD_CONFIGFILE and gamescope's mangoapp draws it. The file must be
# outside /tmp, which is private inside Steam's FHS sandbox; the runtime dir is shared.
# The frame limit is the GAMESCOPE_FPS_LIMIT atom, which gamescope's Vulkan WSI layer enforces in
# the game (programs.gamescope.enableWsi, set by the NixOS module). SteamOS's own
# STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER is left out: it limits by changing the panel's refresh rate,
# which a nested gamescope cannot do (David's second run: the limit did nothing). Steam's
# scaling, NIS, tearing and VRR switches are left out too until each is checked on the PC.
rundir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/hecate-steam"
session_env=(
    STEAM_USE_MANGOAPP=1
    STEAM_MANGOAPP_PRESETS_SUPPORTED=1
    STEAM_MANGOAPP_HORIZONTAL_SUPPORTED=1
    STEAM_DISABLE_MANGOAPP_ATOM_WORKAROUND=1
    "MANGOHUD_CONFIGFILE=$rundir/mangohud.config"
    ENABLE_GAMESCOPE_WSI=1
    SRT_URLOPEN_PREFER_STEAM=1
)

gamescope_args=(--backend wayland -f -W "$width" -H "$height" -r "$refresh")
[ "$vrr" != true ] || gamescope_args+=(--adaptive-sync)
# --mangoapp: gamescope starts mangoapp itself, inside its X server, with this environment.
gamescope_args+=(--mangoapp -e --)
# SteamOS mode: the Deck-only menus, which call the shims first on PATH.
steam_args=(steam -gamepadui -steamos3 -steampal -steamdeck)
[ -z "$appid" ] || steam_args+=("steam://rungameid/$appid")

cmd=(systemd-run --user "--unit=$unit" --collect
    "--description=Steam in gamescope"
    --setenv=WAYLAND_DISPLAY
    "--setenv=PATH=$shims:${mangoapp%/*}:$PATH"
    "${session_env[@]/#/--setenv=}"
    gamescope "${gamescope_args[@]}" "${steam_args[@]}")

if [ "$dry" = 1 ]; then
    printf '%q ' "${cmd[@]}"
    echo
    exit 0
fi

command -v gamescope >/dev/null 2>&1 || die 1 "gamescope is not installed (programs.hecate.gaming.enable)"
command -v steam >/dev/null 2>&1 || die 1 "steam is not installed (programs.steam.enable)"
say "starting on ${output:-the default output}: ${width}x${height}@${refresh}${vrr:+ vrr=$vrr}"
# Nothing shows before Steam has picked an overlay preset.
mkdir -p "$rundir"
echo no_display >"$rundir/mangohud.config"
"${cmd[@]}"

# hecate opens a new window on the focused output, which may have moved since we asked. Put
# gamescope's window where its size was measured for, once it shows up (in the background, so
# the launcher does not wait).
if [ -n "$output" ]; then
    (
        for _ in $(seq 1 120); do
            win=$(hecate msg --json window --app-id gamescope 2>/dev/null || true)
            on=$(jq -r '(.window.output // .output) // empty' <<<"$win" 2>/dev/null || true)
            if [ -n "$on" ]; then
                [ "$on" = "$output" ] || hecate msg action --app-id gamescope move-to-output "$output" >/dev/null 2>&1 || true
                exit 0
            fi
            sleep 0.25
        done
    ) </dev/null >/dev/null 2>&1 &
fi
