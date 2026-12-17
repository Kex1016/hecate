#!/usr/bin/env bash
# Screenshots of the gallery, headless: cage on pixman (no GPU), lavapipe for wgpu, grim.
# Run it inside harness/shell.nix.
#
#   harness/shot.sh <binary> <out dir> [scale ...]        default scales: 1 2
#
# Every gallery page is written as <out>/<page>@<scale>x.png (1280x800 logical pixels, or
# SHOT_SIZE=1920x1080).
# SHOT_PAGES="frame buttons" limits the pages; SHOT_KEYS="Tab Tab" sends keys before each grab;
# SHOT_IDLE_S=5 counts the frames each page draws while nothing happens into idle.txt (must be 0).
set -euo pipefail

if [[ ${1:-} != --inside ]]; then
  bin=$(realpath "${1:?binary}")
  out=$(realpath -m "${2:?output directory}")
  shift 2
  mkdir -p "$out"
  for scale in ${@:-1 2}; do
    export XDG_RUNTIME_DIR=$(mktemp -d)
    WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
      cage -- "$0" --inside "$bin" "$out" "$scale" >"$out/cage@${scale}x.log" 2>&1 || true
    rm -rf "$XDG_RUNTIME_DIR"
  done
  exit 0
fi

bin=$2 out=$3 scale=$4
output=$(wlr-randr | awk 'NR==1{print $1}')
size=${SHOT_SIZE:-1280x800}
w=${size%x*} h=${size#*x}
wlr-randr --output "$output" --custom-mode "$((w * scale))x$((h * scale))" --scale "$scale"
pages=${SHOT_PAGES:-$("$bin" --list-pages)}
for page in $pages; do
  log="$out/$page@${scale}x.log"
  WAYLAND_DEBUG=1 "$bin" --page "$page" 2>"$log" &
  pid=$!
  # wait for the first frame, then until no frame has been drawn for a second
  for _ in $(seq 1 150); do grep -q 'wl_surface#[0-9]*.commit()' "$log" && break; sleep 0.2; done
  last=-1
  while :; do
    n=$(grep -c 'commit()' "$log" || true)
    [[ $n == "$last" ]] && break
    last=$n
    sleep 1
  done
  for key in ${SHOT_KEYS:-}; do wtype -k "$key"; sleep 0.3; done
  grim "$out/$page@${scale}x.png"
  before=$(grep -c 'commit()' "$log" || true)
  sleep "${SHOT_IDLE_S:-0}"
  after=$(grep -c 'commit()' "$log" || true)
  echo "$page@${scale}x idle-frames $((after - before)) over ${SHOT_IDLE_S:-0}s" >>"$out/idle.txt"
  kill "$pid"
  wait "$pid" 2>/dev/null || true
  [[ ${SHOT_KEEP_LOGS:-0} == 1 ]] || rm -f "$log"
done
