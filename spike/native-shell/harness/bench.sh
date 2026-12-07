#!/usr/bin/env bash
# N1 measurements for one spike binary, in a fresh headless hecate per phase.
# Run it inside harness/shell.nix:
#
#   harness/bench.sh <spike binary> <out dir> <hecate binary> [runs]
#
# Phases (each logs WAYLAND_DEBUG to <out>/<phase>-<run>.log, stdout to .out):
#   start   bars only: launch -> first frame on each output, then 20 s idle (frames, CPU)
#   type    bars + launcher: 28 keys typed, RSS/PSS with both open, then 20 s idle
#   ime     bars + launcher with fcitx5 (pinyin): "nihao" + space must commit 你好
#   lock    lock both outputs, unplug output 2, plug it back, unlock
# Screenshots of every phase go to <out>/*.png. harness/parse.py turns the logs into numbers.
set -euo pipefail
spike=$(realpath "${1:?spike binary}")
out=$(realpath -m "${2:?out dir}")
hecate=$(realpath "${3:?hecate binary}")
runs=${4:-3}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
export HAIIRO_FONTS_DIR=${HAIIRO_FONTS_DIR:?set HAIIRO_FONTS_DIR to hecate\'s haiiro-fonts}

now_us() { date +%s%6N; }

start_hecate() {
  pkill -f -- "--backend headless --config $here/hecate.toml" 2>/dev/null || true
  sleep 0.3
  eval "$("$here/hecate.sh" "$hecate" "$out/hecate-$1.log")"
  export XDG_RUNTIME_DIR WAYLAND_DISPLAY HECATE_SOCKET HECATE_KEYS
}
stop_hecate() { pkill -f -- "--backend headless --config $here/hecate.toml" 2>/dev/null || true; sleep 0.3; }

# Wait until the log shows N buffer commits on surfaces of the given role (or 15 s).
wait_frames() {
  local log=$1 role=$2 n=$3
  for _ in $(seq 1 150); do
    [[ $(python3 -I "$here/parse.py" --count "$role" "$log" 2>/dev/null || echo 0) -ge $n ]] && return 0
    sleep 0.1
  done
  echo "timed out waiting for $n $role frame(s) in $log" >&2
  return 1
}

# Keep an idle window clear of the bar clock's minute tick.
avoid_minute_edge() {
  local s
  s=$(date +%S); s=$((10#$s))
  if ((s > 30)); then sleep $((61 - s)); fi
}

mem() {
  local pid=$1
  grep -E '^(VmRSS|VmHWM)' "/proc/$pid/status" | sed 's/^/SPIKE mem /'
  grep -E '^(Pss|Pss_Anon|Pss_File):' "/proc/$pid/smaps_rollup" | sed 's/^/SPIKE mem /'
}

idle() {
  local pid=$1 log=$2 secs=${3:-20}
  echo "SPIKE phase idle $(now_us)" >>"$log"
  pidstat -u -p "$pid" 1 "$secs" >"${log%.log}.pidstat" 2>&1 || true
  echo "SPIKE phase end $(now_us)" >>"$log"
}

for run in $(seq 1 "$runs"); do
  # --- start + idle, bars only
  avoid_minute_edge
  start_hecate "start-$run"
  log=$out/start-$run.log
  echo "SPIKE t0 $(now_us)" >"$log"
  WAYLAND_DEBUG=1 "$spike" shell >"$out/start-$run.out" 2>>"$log" &
  pid=$!
  wait_frames "$log" bar 2
  sleep 3
  idle "$pid" "$log" 20
  mem "$pid" >>"$log"
  [[ $run == 1 ]] && grim -o headless-1 "$out/bar-1.png" && grim -o headless-2 "$out/bar-2.png"
  kill "$pid"; wait "$pid" 2>/dev/null || true
  stop_hecate

  # --- typing, memory with bar + launcher, idle with both
  avoid_minute_edge
  start_hecate "type-$run"
  log=$out/type-$run.log
  echo "SPIKE t0 $(now_us)" >"$log"
  WAYLAND_DEBUG=1 "$spike" shell --launcher >"$out/type-$run.out" 2>>"$log" &
  pid=$!
  wait_frames "$log" launcher 1
  sleep 2
  # wtype can lose its very first key on a fresh virtual keyboard: prime it with a no-op key
  wtype -k Shift_L
  sleep 0.5
  echo "SPIKE phase typing $(now_us)" >>"$log"
  wtype -d 120 "visual studio code"
  sleep 0.5
  for _ in 1 2 3 4 5 6 7 8 9 10; do wtype -k BackSpace; sleep 0.12; done
  sleep 1
  echo "SPIKE phase settled $(now_us)" >>"$log"
  mem "$pid" >>"$log"
  [[ $run == 1 ]] && grim -o headless-1 "$out/launcher.png"
  sleep 1
  idle "$pid" "$log" 20
  kill "$pid"; wait "$pid" 2>/dev/null || true
  stop_hecate
done

# --- popup (bar menu as an xdg_popup on the layer surface)
start_hecate popup
log=$out/popup.log
: >"$log"
WAYLAND_DEBUG=1 "$spike" shell --popup >"$out/popup.out" 2>>"$log" &
pid=$!
wait_frames "$log" popup 1 || true
sleep 1
grim -o headless-1 "$out/popup-1.png"; grim -o headless-2 "$out/popup-2.png"
kill "$pid"; wait "$pid" 2>/dev/null || true
stop_hecate

# --- IME: fcitx5 with pinyin over zwp_input_method_v2
start_hecate ime
log=$out/ime.log
: >"$log"
fcitx_home=$out/fcitx5-home
mkdir -p "$fcitx_home/.config/fcitx5"
cat >"$fcitx_home/.config/fcitx5/profile" <<'EOF'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=pinyin

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=pinyin
Layout=

[GroupOrder]
0=Default
EOF
# Keys go through hecate's seat (the patch's FIFO, harness/keys.py): a virtual keyboard
# (wtype) reaches the client directly and never passes the input method's keyboard grab.
(
  export HOME=$fcitx_home XDG_CONFIG_HOME=$fcitx_home/.config HECATE_KEYS
  dbus_conf=$(dirname "$(command -v dbus-daemon)")/../share/dbus-1/session.conf
  dbus-run-session --config-file="$dbus_conf" -- bash -c "
    fcitx5 >'$out/fcitx5.log' 2>&1 &
    sleep 3
    WAYLAND_DEBUG=1 '$spike' shell --launcher >'$out/ime.out' 2>>'$log' &
    pid=\$!
    sleep 3
    fcitx5-remote -o; sleep 0.3
    echo \"SPIKE ime-state \$(fcitx5-remote -n) \$(fcitx5-remote)\" >>'$log'
    python3 -I '$here/keys.py' \"\$HECATE_KEYS\" nihao --delay 150; sleep 0.8
    grim -o headless-1 '$out/ime-candidates.png'
    python3 -I '$here/keys.py' \"\$HECATE_KEYS\" --key space; sleep 1
    grim -o headless-1 '$out/ime.png'
    kill \$pid; wait \$pid 2>/dev/null
    fcitx5-remote -e 2>/dev/null || pkill -x fcitx5
  "
) || true
stop_hecate

# --- lock: both outputs, unplug output 2, plug it back, unlock
start_hecate lock
log=$out/lock.log
: >"$log"
WAYLAND_DEBUG=1 "$spike" lock >"$out/lock.out" 2>>"$log" &
pid=$!
wait_frames "$log" lock 2 || true
sleep 1
grim -o headless-1 "$out/lock-1.png"; grim -o headless-2 "$out/lock-2.png"
echo "SPIKE phase unplug $(now_us)" >>"$log"
"$hecate" msg set outputs.headless-2.enable false >>"$out/lock.out" 2>&1 || true
sleep 2
echo "SPIKE alive-after-unplug $(kill -0 "$pid" 2>/dev/null && echo yes || echo no)" >>"$log"
"$hecate" msg outputs >>"$out/lock.out" 2>&1 || true
grim -o headless-1 "$out/lock-unplugged-1.png" || true
echo "SPIKE phase replug $(now_us)" >>"$log"
"$hecate" msg set outputs.headless-2.enable true >>"$out/lock.out" 2>&1 || true
sleep 2
echo "SPIKE alive-after-replug $(kill -0 "$pid" 2>/dev/null && echo yes || echo no)" >>"$log"
grim -o headless-2 "$out/lock-replugged-2.png" || true
echo "SPIKE phase unlock $(now_us)" >>"$log"
wtype -k Shift_L; sleep 0.3
wtype unlock; wtype -k Return
sleep 2
echo "SPIKE exited-after-unlock $(kill -0 "$pid" 2>/dev/null && echo no || echo yes)" >>"$log"
kill "$pid" 2>/dev/null || true
stop_hecate
echo "done: $out"
