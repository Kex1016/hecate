#!/usr/bin/env bash
# V0 on David's PC: the same cases as the headless run, on the real GPU, inside the running
# hecate session, plus the dmabuf route and VA-API decoding. About 10 minutes; a window opens and
# closes about 40 times. Don't touch the mouse or keyboard while it runs.
#
#   git clone -b portal/mpv-spike https://github.com/Kex1016/hecate /tmp/v0-hecate
#   cd /tmp/v0-hecate/spike/mpv && ./harness/pc.sh
#
# It prints a summary at the end and leaves everything in /tmp/v0-pc (results.tar.gz is what to
# send back).
#
# Follow-up run (about 4 minutes, 12 cases: the fixed subsurface resize sync, its
# one-swap-per-window-frame variant, dropped frames counted only while measuring, and looping
# animated WebP), results in /tmp/v0-pc2:
#
#   cd /tmp/v0-hecate && git pull && cd spike/mpv && ./harness/pc.sh followup
set -u
cd "$(dirname "$(realpath "$0")")/.."
SET=${1:-${V0_SET:-full}}
if [[ $SET == followup ]]; then OUT=${OUT:-/tmp/v0-pc2}; else OUT=${OUT:-/tmp/v0-pc}; fi
mkdir -p $OUT/media
if [[ -z ${IN_V0_SHELL:-} ]]; then
  echo "== entering the spike's nix shell (first time downloads mpv, ffmpeg and Rust)"
  NP=$(nix eval --raw --impure --expr "(builtins.getFlake \"git+file://$(realpath ../..)\").inputs.nixpkgs.outPath")
  exec nix-shell shell.nix --arg pkgs "import $NP {}" --arg software false --run "IN_V0_SHELL=1 V0_SET=$SET OUT=$OUT $0"
fi

echo "== building the spike"
cargo build --release 2>&1 | tail -2
BIN=$PWD/target/release/mpv-spike

echo "== making test media in /tmp/v0-pc/media (once)"
mk() { [[ -s $M/$1 ]] || ffmpeg -hide_banner -loglevel error -y "${@:2}" $M/$1; }
M=/tmp/v0-pc/media
mkdir -p $M
mk h264-1080p60.mp4 -f lavfi -i "testsrc2=size=1920x1080:rate=60,format=yuv420p" -f lavfi -i "sine=frequency=440" -t 20 -c:v libx264 -preset ultrafast -crf 23 -c:a aac -shortest
mk hevc-2160p60.mp4 -f lavfi -i "testsrc2=size=3840x2160:rate=60,format=yuv420p10le" -f lavfi -i "sine=frequency=440" -t 20 -c:v libx265 -preset ultrafast -x265-params log-level=error -tag:v hvc1 -c:a aac -shortest
mk av1-2160p60.mkv -f lavfi -i "testsrc2=size=3840x2160:rate=60,format=yuv420p10le" -t 20 -c:v libsvtav1 -preset 12
mk anim.webp -f lavfi -i "testsrc2=size=640x360:rate=25" -t 4 -c:v libwebp_anim -loop 0 -q:v 70

echo "== GPU and decoder facts"
{
  echo "## vainfo"; vainfo 2>&1 | grep -E "Driver|VAProfile(HEVC|AV1|H264)" || echo "vainfo not available"
  echo "## outputs"; hecate msg outputs 2>/dev/null | head -40 || true
  echo "## uname"; uname -a
} > $OUT/facts.txt 2>&1

HPID=$(pgrep -x .hecate-wrapped || pgrep -x hecate | head -1)
ticks() { awk '{print $14+$15}' /proc/$1/stat 2>/dev/null || echo 0; }
HZ=$(getconf CLK_TCK)
rm -f $OUT/summary.txt

# name | args [| env]
if [[ $SET == followup ]]; then
  OPF=MPV_SPIKE_SUB=one-per-frame
  LOOP="--mpv loop-file=no --mpv loop-playlist=inf"
  cases=(
    "sub-storm|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm"
    "sub-storm-opf|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm|$OPF"
    "dmabuf-storm|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm"
    "sub-panestorm|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm --layout pane"
    "sub-panestorm-opf|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm --layout pane|$OPF"
    "dmabuf-panestorm|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm --layout pane"
    "sub-scroll|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario scroll"
    "sub-scroll-opf|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario scroll|$OPF"
    "sub-hevc4k-play|--route sub --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi --size 1920x1080"
    "dmabuf-hevc4k-play|--route dmabuf --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi --size 1920x1080"
    "sub-webp-loop|--route sub --file $M/anim.webp $LOOP"
    "dmabuf-webp-loop|--route dmabuf --file $M/anim.webp $LOOP"
  )
else
cases=(
  "sub-1080p-play|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi"
  "dmabuf-1080p-play|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi"
  "copy-1080p-play|--route copy --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi"
  "sw-1080p-play|--route sw --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi-copy"
  "sub-hevc4k-play|--route sub --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi --size 1920x1080"
  "dmabuf-hevc4k-play|--route dmabuf --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi --size 1920x1080"
  "copy-hevc4k-play|--route copy --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi --size 1920x1080"
  "sw-hevc4k-play|--route sw --file $M/hevc-2160p60.mp4 --mpv hwdec=vaapi-copy --size 1920x1080"
  "sub-hevc4k-nohw|--route sub --file $M/hevc-2160p60.mp4 --mpv hwdec=no --size 1920x1080"
  "sub-av1-4k-play|--route sub --file $M/av1-2160p60.mkv --mpv hwdec=vaapi --size 1920x1080"
  "dmabuf-av1-4k-play|--route dmabuf --file $M/av1-2160p60.mkv --mpv hwdec=vaapi --size 1920x1080"
  "sub-webp-play|--route sub --file $M/anim.webp"
  "dmabuf-webp-play|--route dmabuf --file $M/anim.webp"
  "sw-webp-play|--route sw --file $M/anim.webp"
  "sub-storm|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm"
  "dmabuf-storm|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm"
  "copy-storm|--route copy --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm"
  "sw-storm|--route sw --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi-copy --scenario storm"
  "sub-panestorm|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm --layout pane"
  "dmabuf-panestorm|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario storm --layout pane"
  "sw-panestorm|--route sw --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi-copy --scenario storm --layout pane"
  "sub-scroll|--route sub --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario scroll"
  "dmabuf-scroll|--route dmabuf --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi --scenario scroll"
  "sw-scroll|--route sw --file $M/h264-1080p60.mp4 --mpv hwdec=vaapi-copy --scenario scroll"
)
fi
export ICED_BACKEND=wgpu
for c in "${cases[@]}"; do
  IFS='|' read -r name args envs <<<"$c"
  h0=$(ticks $HPID); t0=$(date +%s.%N)
  # shellcheck disable=SC2086
  env ${envs:-} $BIN $args --duration 12 --out $OUT/$name.json > $OUT/$name.log 2>&1
  rc=$?
  h1=$(ticks $HPID); t1=$(date +%s.%N)
  hc=$(echo "scale=1; 100*($h1-$h0)/$HZ/($t1-$t0)" | bc)
  echo "$name rc=$rc hecate_cpu_pct=$hc $(cat $OUT/$name.json 2>/dev/null)" | tee -a $OUT/summary.txt
  sleep 1
done
tar -czf $OUT/results.tar.gz -C $OUT --exclude media --exclude results.tar.gz .
echo
echo "== done: send $OUT/results.tar.gz (or paste $OUT/summary.txt)"
