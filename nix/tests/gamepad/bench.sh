#!/usr/bin/env bash
# Home-open and press-to-frame budgets of the controller home (plan part 12), measured the way
# N16 measured the launcher: headless hecate (the e2e build, rendering on llvmpipe), the shell on
# lavapipe with WAYLAND_DEBUG=client, the Steam fixture as ~/.local/share/Steam. No pad: the
# home's own IPC stand-ins (`shortcut trigger padHomeOpen`, `padHomeRight`) are the presses, so
# the figures leave out the evdev read (G1's reader thread) and include `hecate-shell msg`
# starting up, which is the larger of the two.
#
#   bench.sh <out dir>     needs HECATE=<e2e hecate bin>, SHELL_BIN=<hecate-shell bin dir>,
#                          MESA, VKL (mesa and vulkan-loader store paths), STEAM=<fixture dir>
#   OPENS=10 MOVES=5
# Writes shell.log (WAYLAND_DEBUG surface lines), marks, and results.json via bench.py.
set -eu
OUT=$(realpath -m "${1:?usage: bench.sh <out dir>}")
HERE=$(cd "$(dirname "$0")" && pwd)
OPENS=${OPENS:-10}; MOVES=${MOVES:-5}
: "${HECATE:?}" "${SHELL_BIN:?}" "${MESA:?}" "${VKL:?}" "${STEAM:?}"
mkdir -p "$OUT"
TMPRUN=$(mktemp -d /tmp/g8-bench.XXXX); chmod 700 "$TMPRUN"
cleanup() { kill ${SPID:-} ${HPID:-} 2>/dev/null || true; rm -rf "$TMPRUN"; }
trap cleanup EXIT

export HOME="$TMPRUN/home" XDG_RUNTIME_DIR="$TMPRUN/run"
export XDG_CONFIG_HOME="$HOME/.config" XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME/.config/illogical-impulse" "$HOME/.local/share" "$HOME/.cache" && mkdir -m 700 "$XDG_RUNTIME_DIR"
cp -r --no-preserve=mode "$STEAM" "$HOME/.local/share/Steam"
echo '{"hyprland":{"idle":{"lock":0,"screenOff":0,"suspend":0}}}' >"$HOME/.config/illogical-impulse/config.json"
unset WAYLAND_DISPLAY DISPLAY
export VK_ICD_FILENAMES="$MESA/share/vulkan/icd.d/lvp_icd.x86_64.json" LD_LIBRARY_PATH="$VKL/lib:${LD_LIBRARY_PATH:-}"
export XDG_CURRENT_DESKTOP=hecate
# hecate's GLES renderer on Mesa's software EGL.
export __EGL_VENDOR_LIBRARY_FILENAMES="$MESA/share/glvnd/egl_vendor.d/50_mesa.json" LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
if [[ -z ${HECATE_CONFIG:-} ]]; then
  HECATE_CONFIG="$TMPRUN/hecate.toml"
  printf '[animations]\nenable = false\n' >"$HECATE_CONFIG"
fi

HECATE_CONFIG=$HECATE_CONFIG HECATE_E2E_OUTPUTS=1 HECATE_E2E_RENDER=1 HECATE_NO_SESSION=1 \
  "$HECATE" --backend headless >"$OUT/hecate.log" 2>&1 &
HPID=$!
for _ in $(seq 60); do ls "$XDG_RUNTIME_DIR"/wayland-? "$XDG_RUNTIME_DIR"/hecate.*.sock >/dev/null 2>&1 && break; sleep 0.5; done
export WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-? | head -1)")
export HECATE_SOCKET=$(ls "$XDG_RUNTIME_DIR"/hecate.*.sock | head -1)

TZ=UTC WAYLAND_DEBUG=client "$SHELL_BIN/hecate-shell" \
  2> >(grep -a --line-buffered -E 'wl_surface#[0-9]+\.(commit|attach|destroy)\(|get_layer_surface' >"$OUT/shell.log") \
  >"$OUT/shell.out" &
SPID=$!
MARKS="$OUT/marks"; : >"$MARKS"
now_us() { local t=$EPOCHREALTIME; echo "${t/./}"; }
mark() { echo "$1 $(now_us)" >>"$MARKS"; }
mapped() { "$HECATE" msg --json layers 2>/dev/null | grep -q "\"hecate-shell:$1\""; }
wait_for() { for _ in $(seq 200); do mapped "$1" && return 0; sleep 0.1; done; echo "no $1"; return 1; }
msg() { "$SHELL_BIN/hecate-shell" msg "$@" >/dev/null; }

wait_for bar
sleep 3
# What one `hecate-shell msg` costs by itself (start, connect, answer): part of every figure.
for _ in $(seq 10); do a=$(now_us); msg gamepad state; echo "msg-cost $(( $(now_us) - a ))" >>"$MARKS"; done
for i in $(seq "$OPENS"); do
  mark open; msg shortcut trigger padHomeOpen
  wait_for padHome; sleep 2
  for _ in $(seq "$MOVES"); do mark right; msg shortcut trigger padHomeRight; sleep 0.5; done
  mark close; msg shortcut trigger padHomeClose
  sleep 1.5
done
sleep 1
python3 "$HERE/bench.py" "$OUT" | tee "$OUT/results.txt"
