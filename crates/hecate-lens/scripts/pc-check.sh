#!/usr/bin/env bash
# Lens (C1) on a real GPU: what hecate offers per output (DMA-BUF formats and modifiers), a
# screenshot's time, and a 60 fps cast of the main output consumed by GStreamer twice, once with
# DMA-BUF and once with shm, with the CPU of hecate-lens and of hecate during each.
#
# Run it inside a hecate session (it captures your screen for about a minute; nothing is kept
# but the files below). It builds hecate-lens from the branch first (a few minutes the first
# time). Output: ~/lens-pc-<time>/, send back the whole folder (or `summary.txt`).
#
#   bash pc-check.sh                 # the branch portal/lens-library
#   REF=path:/home/me/hecate bash pc-check.sh
set -u
REF=${REF:-github:Kex1016/hecate/portal/lens-library}
OUT=${OUT:-$HOME/lens-pc-$(date +%Y%m%d-%H%M)}
SECS=${SECS:-20}
mkdir -p "$OUT"
exec > >(tee "$OUT/summary.txt") 2>&1
echo "== lens pc check $(date -Is) ref $REF"

echo "== building hecate-lens and GStreamer"
LENS=$(nix build --no-link --print-out-paths "$REF#hecate-lens") || { echo "build failed"; exit 1; }
L=$LENS/bin/hecate-lens
GST=$(nix build --no-link --print-out-paths 'nixpkgs#gst_all_1.gstreamer^*' 'nixpkgs#gst_all_1.gst-plugins-base^*' 'nixpkgs#pipewire^*')
GST_PLUGIN_SYSTEM_PATH_1_0=$(for p in $GST; do [ -d "$p/lib/gstreamer-1.0" ] && printf '%s:' "$p/lib/gstreamer-1.0"; done)
export GST_PLUGIN_SYSTEM_PATH_1_0
LAUNCH=$(for p in $GST; do [ -x "$p/bin/gst-launch-1.0" ] && echo "$p/bin/gst-launch-1.0"; done | head -1)

echo "== outputs and windows"
$L list | tee "$OUT/list.txt"
OUTPUTS=$($L list --json | sed -n 's/^ *"name": "\(.*\)",$/\1/p')
for o in $OUTPUTS; do
    echo "== offer $o"
    $L offer --output "$o" | tee "$OUT/offer-$o.json"
done
MAIN=${MAIN:-$(echo "$OUTPUTS" | head -1)}

echo "== still of $MAIN (3 times)"
for i in 1 2 3; do $L still --output "$MAIN" -o "$OUT/still-$i.png"; done

ticks() { awk '{print $14+$15}' "/proc/$1/stat" 2>/dev/null || echo 0; }
# pct <ticks before> <ticks after> <seconds>: % of one core (100 ticks a second).
pct() { awk -v a="$1" -v b="$2" -v s="$3" 'BEGIN { printf "%.2f", (b - a) / s }'; }
HP=$(pgrep -x hecate | head -1)

# cast <label> <caps> [lens args]
cast() {
    local label=$1 caps=$2
    shift 2
    echo "== cast $MAIN $label for ${SECS}s"
    $L cast --output "$MAIN" --node-name lens-pc --max-fps 60 --seconds $((SECS + 4)) "$@" \
        > "$OUT/cast-$label.out" 2> "$OUT/cast-$label.err" &
    local cp=$!
    sleep 2
    "$LAUNCH" -e pipewiresrc target-object=lens-pc ! "$caps" ! fpsdisplaysink video-sink=fakesink \
        text-overlay=false sync=false -v > "$OUT/gst-$label.txt" 2>&1 &
    local gp=$!
    sleep 1
    local h0 c0
    h0=$(ticks "$HP")
    c0=$(ticks $cp)
    sleep $((SECS - 3))
    echo "hecate cpu: $(pct "$h0" "$(ticks "$HP")" $((SECS - 3)))% of one core"
    echo "hecate-lens cpu: $(pct "$c0" "$(ticks $cp)" $((SECS - 3)))% of one core"
    kill -INT $gp 2> /dev/null
    wait $cp
    grep -E "format|SUMMARY|stopped|WARN|ERROR" "$OUT/cast-$label.err" "$OUT/cast-$label.out" | cut -c1-400
    grep -E "last-message" "$OUT/gst-$label.txt" | tail -1 | cut -c1-200
    grep -E "ERROR|negotiat" "$OUT/gst-$label.txt" | head -3
}

echo "== hecate alone for 5 s"
h0=$(ticks "$HP"); sleep 5; echo "hecate cpu without a cast: $(pct "$h0" "$(ticks "$HP")" 5)% of one core"
cast dmabuf 'video/x-raw(memory:DMABuf)'
cast shm 'video/x-raw' --no-dmabuf
echo "== done: $OUT"
