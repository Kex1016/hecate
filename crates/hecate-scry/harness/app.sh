#!/usr/bin/env bash
# V3's screenshots: the hecate-scry app on headless sway (pixman, llvmpipe), driven by its own
# --script (keys and pad input go in as a person's would), one screenshot per `mark`.
#   crates/hecate-scry/harness/app.sh <media dir from app-media.sh> <out dir> [case regex]
# Needs: cargo build -p hecate-scry --bin hecate-scry, SWAY=<sway-unwrapped>/bin/sway, grim,
# libmpv on HECATE_LIBMPV, ffmpegthumbnailer on PATH, dbus-daemon (for MPRIS), and
# HAIIRO_FONTS_DIR when the fonts aren't baked in.
set -u
MEDIA=$(realpath ${1:?media dir}); OUT=$(realpath -m ${2:?out dir}); FILTER=${3:-.}
HERE=$(dirname $(realpath $0))
BIN=${BIN:-$HERE/../../../target/${PROFILE:-debug}/hecate-scry}
mkdir -p $OUT; RT=$(mktemp -d /tmp/scry-rt.XXXX); chmod 700 $RT
# A home that reads like the boards': ~/pictures/wallpapers, ~/music/field, and fonts.
H=$OUT/home; rm -rf $H; mkdir -p $H/pictures $H/music $H/.config
cp -r $MEDIA/wallpapers $H/pictures/; cp -r $MEDIA/music/field $H/music/
mkdir -p $H/.local/share/fonts; cp $HERE/../../../resources/fonts/haiiro/*.[ot]tf $H/.local/share/fonts/
printf 'XDG_PICTURES_DIR="$HOME/pictures"\nXDG_MUSIC_DIR="$HOME/music"\n' > $H/.config/user-dirs.dirs
# No sound device in a container: mpv would drop the sound track and end at once.
mkdir -p $H/.config/hecate-scry; printf '[mpv]\nao = "null"\n' > $H/.config/hecate-scry/hecate-scry.toml
export HOME=$H XDG_RUNTIME_DIR=$RT XDG_CACHE_HOME=$H/.cache XDG_CONFIG_HOME=$H/.config XDG_DATA_HOME=$H/.local/share
printf 'output HEADLESS-1 resolution %s\ndefault_border none\n' "${SCRY_SIZE:-1600x1000}" > $OUT/sway.conf
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
  setsid ${SWAY:-sway} -c $OUT/sway.conf > $OUT/compositor.log 2>&1 </dev/null &
CPID=$!
eval $(dbus-daemon --session --fork --print-address=1 --print-pid=1 | {
  read a; read p; echo "export DBUS_SESSION_BUS_ADDRESS=$a; DPID=$p"; })
for _ in $(seq 1 100); do ls $RT/wayland-? >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $RT/wayland-? | head -1))
export ICED_BACKEND=${ICED_BACKEND:-wgpu}

mpris() {
  dbus-send --session --print-reply --dest=org.mpris.MediaPlayer2.scry /org/mpris/MediaPlayer2 \
    org.freedesktop.DBus.Properties.GetAll string:org.mpris.MediaPlayer2.Player 2>&1
}

# name | start (relative to $HOME) | script
cases=(
  "single|pictures/wallpapers/ridge.jpg|single.txt"
  "video|pictures/wallpapers/timelapse.mkv|video.txt"
  "audio|music/field/01-rain-on-pines.flac|audio.txt"
  "pad|pictures/wallpapers/ridge.jpg|pad.txt"
  "route|pictures/wallpapers/ridge.jpg|route.txt"
  "font|.local/share/fonts/Jacquard24-Regular.ttf|font.txt"
)
for c in "${cases[@]}"; do
  IFS='|' read -r name start script <<<"$c"
  [[ $name =~ $FILTER ]] || continue
  rm -f $OUT/$name-*.png $OUT/$name.steps
  # J1: the pad comes from the shell's pad route; a stand-in shell sends route-shell.txt
  unset HECATE_PAD_SOCKET SPID
  if [[ -f $HERE/scripts/$name-shell.txt ]]; then
    export HECATE_PAD_SOCKET=$RT/pad.sock
    python3 $HERE/../../haiiro-iced/harness/fake-pad-shell.py $HECATE_PAD_SOCKET \
      $HERE/scripts/$name-shell.txt > $OUT/$name.shell.log 2>&1 &
    SPID=$!
  fi
  timeout 300 $BIN --script $HERE/scripts/$script "$H/$start" 2> $OUT/$name.log | while read -r line; do
    echo "$line" >> $OUT/$name.steps; set -- $line
    if [[ $1 == MARK ]]; then
      sleep 0.6; grim $OUT/$name-$(printf %02d $(grep -c ^MARK $OUT/$name.steps))-$2.png 2>/dev/null
      [[ $name == audio || $name == video ]] && { echo "== $2"; mpris; } >> $OUT/$name.mpris
    fi
  done
  [[ -n ${SPID:-} ]] && kill $SPID 2>/dev/null
  echo "$name: $(grep -c ^MARK $OUT/$name.steps 2>/dev/null) shots" | tee -a $OUT/summary.txt
  grep -E "panicked|Protocol error|ERROR" $OUT/$name.log $OUT/compositor.log | tail -3
  sleep 1
done
kill $CPID ${DPID:-} 2>/dev/null
