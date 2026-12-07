#!/usr/bin/env bash
# Start headless hecate with a software renderer and two 1920x1080 outputs, then print the
# environment a client needs:   eval "$(harness/hecate.sh <hecate binary> <log>)"
#
# The binary must carry the local headless patch (harness/headless-outputs.patch: renderer,
# HECATE_E2E_OUTPUTS, HECATE_E2E_SIZE, and HECATE_E2E_KEYS: keys typed through the seat). The patch is for measuring only, never for hecate.
set -euo pipefail
bin=$(realpath "${1:?hecate binary}")
log=$(realpath -m "${2:?log file}")
here=$(cd "$(dirname "$0")" && pwd)
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/n1}
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
keys=$XDG_RUNTIME_DIR/keys
[[ -p $keys ]] || mkfifo "$keys"
HECATE_E2E_KEYS=$keys HECATE_NO_SESSION=1 HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=2 HECATE_E2E_SIZE=1920x1080 \
  setsid "$bin" --backend headless --config "$here/hecate.toml" >"$log" 2>&1 </dev/null &
for _ in $(seq 1 100); do
  grep -q 'WAYLAND_DISPLAY=' "$log" && break
  sleep 0.1
done
display=$(grep -o 'WAYLAND_DISPLAY=[^ ]*' "$log" | head -1 | cut -d= -f2 | tr -d '"\033' | sed 's/\[0m//g')
sock=$(ls -t "$XDG_RUNTIME_DIR"/hecate.*.sock | head -1)
echo "export XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR WAYLAND_DISPLAY=$display HECATE_SOCKET=$sock HECATE_BIN=$bin HECATE_KEYS=$keys"
