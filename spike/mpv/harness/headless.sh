#!/usr/bin/env bash
# Runs every V0 case on headless hecate (lavapipe/llvmpipe), one output 1920x1080.
# Run inside spike/mpv/shell.nix:
#   harness/headless.sh <hecate binary> <media dir> <out dir> [case filter regex]
set -u
HECATE=${1:?hecate binary}; MEDIA=$(realpath ${2:?media}); OUT=$(realpath -m ${3:?out}); FILTER=${4:-.}
BIN=$(dirname $(realpath $0))/../target/release/mpv-spike
mkdir -p $OUT; rm -rf /tmp/v0rt; mkdir -p -m 700 /tmp/v0rt
export XDG_RUNTIME_DIR=/tmp/v0rt
printf '[splash]\nenable = false\n[animations]\nenable = false\n' > $OUT/hecate.toml
HECATE_CONFIG=$OUT/hecate.toml HECATE_NO_SESSION=1 HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=1 \
  HECATE_E2E_SIZE=1920x1080 setsid $HECATE --backend headless > $OUT/hecate.log 2>&1 </dev/null &
HPID=$!
for _ in $(seq 1 100); do ls $XDG_RUNTIME_DIR/wayland-? $XDG_RUNTIME_DIR/hecate.*.sock >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $XDG_RUNTIME_DIR/wayland-? | head -1))
export HECATE_SOCKET=$(ls $XDG_RUNTIME_DIR/hecate.*.sock | head -1)
export ICED_BACKEND=wgpu PATH=$(dirname $HECATE):$PATH
ticks() { awk '{print $14+$15}' /proc/$1/stat; }
HZ=$(getconf CLK_TCK)

# name | shot at (s) | args
cases=(
  "sub-1080p-play|6|--route sub --file $MEDIA/h264-1080p60.mp4"
  "copy-1080p-play|6|--route copy --file $MEDIA/h264-1080p60.mp4"
  "sw-1080p-play|6|--route sw --file $MEDIA/h264-1080p60.mp4"
  "sub-2160p-play|6|--route sub --file $MEDIA/h264-2160p60.mp4"
  "copy-2160p-play|6|--route copy --file $MEDIA/h264-2160p60.mp4"
  "sw-2160p-play|6|--route sw --file $MEDIA/h264-2160p60.mp4"
  "sub-1080p-fast|6|--route sub --file $MEDIA/h264-1080p60.mp4 --mpv profile=fast"
  "copy-1080p-fast|6|--route copy --file $MEDIA/h264-1080p60.mp4 --mpv profile=fast"
  "sub-2160p-fast|6|--route sub --file $MEDIA/h264-2160p60.mp4 --mpv profile=fast"
  "copy-2160p-fast|6|--route copy --file $MEDIA/h264-2160p60.mp4 --mpv profile=fast"
  "sub-webp-play|6|--route sub --file $MEDIA/anim.webp"
  "copy-webp-play|6|--route copy --file $MEDIA/anim.webp"
  "dmabuf-1080p-play|6|--route dmabuf --file $MEDIA/h264-1080p60.mp4"
  "sw-webp-play|6|--route sw --file $MEDIA/anim.webp"
  "sw-webp-playlistloop|6|--route sw --file $MEDIA/anim.webp --mpv loop-file=no --mpv loop-playlist=inf"
  "sub-1080p-storm|5|--route sub --file $MEDIA/h264-1080p60.mp4 --scenario storm"
  "sub-1080p-faststorm|5|--route sub --file $MEDIA/h264-1080p60.mp4 --scenario storm --mpv profile=fast"
  "copy-1080p-storm|5|--route copy --file $MEDIA/h264-1080p60.mp4 --scenario storm"
  "sw-1080p-storm|5|--route sw --file $MEDIA/h264-1080p60.mp4 --scenario storm"
  "sub-1080p-panestorm|5|--route sub --file $MEDIA/h264-1080p60.mp4 --scenario storm --layout pane"
  "copy-1080p-panestorm|5|--route copy --file $MEDIA/h264-1080p60.mp4 --scenario storm --layout pane"
  "sw-1080p-panestorm|5|--route sw --file $MEDIA/h264-1080p60.mp4 --scenario storm --layout pane"
  "sub-1080p-scroll|5.2|--route sub --file $MEDIA/h264-1080p60.mp4 --scenario scroll"
  "sub-1080p-fastpanestorm|5|--route sub --file $MEDIA/h264-1080p60.mp4 --scenario storm --layout pane --mpv profile=fast"
  "copy-1080p-scroll|5.2|--route copy --file $MEDIA/h264-1080p60.mp4 --scenario scroll"
  "sw-1080p-scroll|5.2|--route sw --file $MEDIA/h264-1080p60.mp4 --scenario scroll"
)
for c in "${cases[@]}"; do
  IFS='|' read -r name shot args <<<"$c"
  [[ $name =~ $FILTER ]] || continue
  h0=$(ticks $HPID); t0=$(date +%s.%N)
  # shellcheck disable=SC2086
  $BIN $args --mpv ao=null --duration ${DURATION:-12} --out $OUT/$name.json > $OUT/$name.log 2>&1 &
  pid=$!
  (sleep $shot; grim $OUT/$name.png 2>/dev/null; if [[ $name =~ storm|scroll ]]; then for i in 1 2 3; do sleep 0.37; grim $OUT/$name-$i.png 2>/dev/null; done; fi) &
  wait $pid; rc=$?
  h1=$(ticks $HPID); t1=$(date +%s.%N)
  hc=$(echo "scale=1; 100*($h1-$h0)/$HZ/($t1-$t0)" | bc)
  echo "$name rc=$rc hecate_cpu_pct=$hc $(cat $OUT/$name.json 2>/dev/null)" | tee -a $OUT/summary.txt
  sleep 1
done
kill $HPID
