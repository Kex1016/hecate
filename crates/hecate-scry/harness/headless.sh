#!/usr/bin/env bash
# V2's checks on a headless compositor (llvmpipe): the scry-harness example in the viewer's
# layout and in Satchel's preview-pane layout, one screenshot per scripted key.
#   crates/hecate-scry/harness/headless.sh <hecate binary | sway> <media dir> <out dir> [filter regex]
# PROFILE=release uses target/release (for timings). <media dir> holds a folder of stills, an animated WebP, a video and a FLAC with a cover (make-media.sh makes them).
# Needs: cargo build -p hecate-scry --examples, grim, libmpv on HECATE_LIBMPV
# or the library path, and ffmpegthumbnailer on PATH for video posters. A headless hecate:
# nix/tests/e2e-hecate.nix; for sway, SWAY=<sway-unwrapped>/bin/sway (the wrapper's dbus-run-session
# fails in some containers).
set -u
COMP=${1:?hecate binary or sway}; MEDIA=$(realpath ${2:?media dir}); OUT=$(realpath -m ${3:?out dir})
FILTER=${4:-.}
TARGET=$(dirname $(realpath $0))/../../../target/${PROFILE:-debug}/examples
mkdir -p $OUT; RT=$(mktemp -d /tmp/scry-rt.XXXX); chmod 700 $RT
export XDG_RUNTIME_DIR=$RT XDG_CACHE_HOME=$OUT/cache
rm -rf $OUT/cache
if [[ $COMP == sway ]]; then
  printf 'output HEADLESS-1 resolution 1920x1080\ndefault_border none\n' > $OUT/sway.conf
  WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
    setsid ${SWAY:-sway} -c $OUT/sway.conf > $OUT/compositor.log 2>&1 </dev/null &
else
  printf '[splash]\nenable = false\n[animations]\nenable = false\n' > $OUT/hecate.toml
  HECATE_CONFIG=$OUT/hecate.toml HECATE_NO_SESSION=1 HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=1 \
    HECATE_E2E_SIZE=1920x1080 setsid $COMP --backend headless > $OUT/compositor.log 2>&1 </dev/null &
fi
CPID=$!
for _ in $(seq 1 100); do ls $RT/wayland-? >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $RT/wayland-? | head -1))
export ICED_BACKEND=wgpu

# name | layout | start file | keys (one shot 1.2 s after each)
cases=(
  "full|full|folder/tarn.png|.,1,d,d,b,b,r,R,l,.,+,0,l,+,+,+,l,l,.,m,l,."
  "pane|pane|folder/dusk-photo.jpg|.,l,l,l,l,l,.,p,.,l,h,h,h,h,h,p,.,h"
  "music|full|music/rain-on-pines.flac|.,.,l,."
)
for c in "${cases[@]}"; do
  IFS='|' read -r name layout start keys <<<"$c"
  [[ $name =~ $FILTER ]] || continue
  $TARGET/scry-harness $MEDIA/$start --layout $layout --script "$keys" --step-ms ${STEP_MS:-2500} \
    2> $OUT/$name.log | while read -r line; do
      echo "$line" >> $OUT/$name.steps; set -- $line
      [[ $1 == step ]] && { sleep 1.2; grim $OUT/$name-$(printf %02d $2)-$3.png 2>/dev/null; }
    done
  echo "$name: $(grep -c ^step $OUT/$name.steps) steps; $(grep -E '^(ready|mpv)' $OUT/$name.steps | tr '\n' ';')" | tee -a $OUT/summary.txt
  grep -E "panicked|Protocol error" $OUT/$name.log $OUT/compositor.log | tail -3
  sleep 1
done
kill $CPID
