#!/usr/bin/env bash
# V1's checks on headless hecate (llvmpipe/lavapipe, one 1920x1080 output): the player example
# on both routes and every scenario, then the still viewer through a gallery.
#   crates/hecate-mpv/harness/headless.sh <hecate binary> <video> <animated image> <stills dir> <out dir> [filter regex]
# Needs: cargo build --examples (-p hecate-mpv -p hecate-preview), grim, bc, libmpv on
# HECATE_LIBMPV or the library path. A headless hecate: nix/tests/e2e-hecate.nix.
set -u
HECATE=${1:?hecate binary}; VIDEO=$(realpath ${2:?video}); ANIM=$(realpath ${3:?animated image})
STILLS=$(realpath ${4:?stills dir}); OUT=$(realpath -m ${5:?out dir}); FILTER=${6:-.}
TARGET=$(dirname $(realpath $0))/../../../target/debug/examples
mkdir -p $OUT; RT=$(mktemp -d /tmp/hecate-mpv-rt.XXXX); chmod 700 $RT
export XDG_RUNTIME_DIR=$RT
printf '[splash]\nenable = false\n[animations]\nenable = false\n' > $OUT/hecate.toml
HECATE_CONFIG=$OUT/hecate.toml HECATE_NO_SESSION=1 HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=1 \
  HECATE_E2E_SIZE=1920x1080 setsid $HECATE --backend headless > $OUT/hecate.log 2>&1 </dev/null &
HPID=$!
for _ in $(seq 1 100); do ls $RT/wayland-? $RT/hecate.*.sock >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $RT/wayland-? | head -1))
export HECATE_SOCKET=$(ls $RT/hecate.*.sock | head -1)
export ICED_BACKEND=wgpu PATH=$(dirname $HECATE):$PATH

# name | shots (s after start) | player args
cases=(
  "sub-play|6|$VIDEO"
  "sub-storm|4.6 5.0 5.4|$VIDEO --scenario storm"
  "sub-densestorm|3.5 3.8 4.1 4.4 4.7 5.0 5.3 5.6 5.9 6.2 6.5 6.8 7.1 7.4 7.7 8.0|$VIDEO --scenario storm"
  "sw-densestorm|3.5 3.8 4.1 4.4 4.7 5.0 5.3 5.6 5.9 6.2 6.5 6.8 7.1 7.4 7.7 8.0|$VIDEO --sw --scenario storm"
  "sub-panestorm|4.6 5.4|$VIDEO --layout pane --scenario storm"
  "sub-scroll|4.4 5.2 6.0|$VIDEO --layout pane --scenario scroll"
  "sub-hide|4.3 4.8|$VIDEO --layout pane --scenario hide"
  "sub-webp|4 7|$ANIM --loop reopen"
  "sw-play|6|$VIDEO --sw"
  "sw-storm|4.6 5.4|$VIDEO --sw --scenario storm"
  "sw-scroll|4.4 5.2|$VIDEO --sw --layout pane --scenario scroll"
  "sw-webp|4 7|$ANIM --sw --loop reopen"
)
for c in "${cases[@]}"; do
  IFS='|' read -r name shots args <<<"$c"
  [[ $name =~ $FILTER ]] || continue
  # shellcheck disable=SC2086
  $TARGET/player $args --mpv ao=null --duration ${DURATION:-10} > $OUT/$name.json 2> $OUT/$name.log &
  pid=$!
  (for s in $shots; do sleep $(echo "$s - ${prev:-0}" | bc); prev=$s; grim $OUT/$name-${s}s.png 2>/dev/null; done) &
  wait $pid; echo "$name rc=$? $(cat $OUT/$name.json)" | tee -a $OUT/summary.txt
  grep -E "panicked|Protocol error" $OUT/$name.log $OUT/hecate.log | tail -3
  sleep 1
done

if [[ still =~ $FILTER ]]; then
  # One shot per scripted key, 1.2 s after it.
  $TARGET/still-viewer $(ls -d $STILLS/* | head -1) --script ".,l,l,i,i,l,+,+,+,+,b,b,l,l,l,r,0" --step-ms 2500 \
    2> $OUT/still.log | while read -r line; do
      echo "$line" >> $OUT/still.steps; set -- $line
      [[ $1 == step ]] && { sleep 1.2; grim $OUT/still-$(printf %02d $2).png 2>/dev/null; }
    done
  echo "still steps=$(wc -l < $OUT/still.steps)" | tee -a $OUT/summary.txt
fi
kill $HPID
