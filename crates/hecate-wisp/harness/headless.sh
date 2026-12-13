#!/usr/bin/env bash
# M2's run on headless sway (pixman, lavapipe for wgpu): one screenshot per scripted step.
#   crates/hecate-wisp/harness/headless.sh <out dir> [filter regex]
# Run it inside the dev shell. Needs on PATH or as variables: SWAY (sway-unwrapped's sway), grim,
# wtype; VK_ICD_FILENAMES for lavapipe (mesa's lvp_icd.x86_64.json) and vulkan-loader on
# LD_LIBRARY_PATH; HAIIRO_FONTS_DIR (resources/fonts/haiiro). Build first: cargo build -p hecate-wisp,
# or point WISP at a built binary. Headless sway has no input devices, and every wtype run adds a
# keyboard and takes it away again, so one that sleeps for the whole run keeps a keyboard on the seat.
# The shots show whatever the machine runs: two stand-in processes (deepwell.x86_64, zen) are
# started for the steps to act on (never filter on a name a real process has: a step that ends
# the selection would end it; hecate-shell is a stand-in the "ends the desktop" question asks about).
# WISP_SIZE sets the output size (default 1600x1000).
set -u
# The steps end processes, so the run lives in its own PID namespace (and shows only its own
# processes): a step that lands on the wrong row ends a stand-in, never the machine's.
if [ -z "${WISP_NS:-}" ]; then
  if unshare -pf --mount-proc true 2>/dev/null; then
    WISP_NS=1 exec unshare -pf --mount-proc "$0" "$@"
  fi
  echo "no PID namespace here (unshare -pf --mount-proc): refusing to run steps that end processes" >&2
  exit 1
fi
OUT=$(realpath -m ${1:?out dir}); FILTER=${2:-.}
HERE=$(dirname $(realpath $0)); BIN=${WISP:-$HERE/../../../target/${PROFILE:-debug}/hecate-wisp}
mkdir -p $OUT; rm -f $OUT/*.png $OUT/steps.txt
RT=$(mktemp -d /tmp/wisp-rt.XXXX); chmod 700 $RT
export XDG_RUNTIME_DIR=$RT
printf 'output HEADLESS-1 resolution %s\ndefault_border none\nseat seat0 hide_cursor 0\n' "${WISP_SIZE:-1600x1000}" > $OUT/sway.conf
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
  setsid ${SWAY:-sway} -c $OUT/sway.conf > $OUT/compositor.log 2>&1 </dev/null &
CPID=$!
for _ in $(seq 1 100); do ls $RT/wayland-? >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $RT/wayland-? | head -1))
export SWAYSOCK=$(ls $RT/sway-ipc.* | head -1)
export ICED_BACKEND=${ICED_BACKEND:-wgpu}
setsid wtype -s 3600000 x >/dev/null 2>&1 </dev/null &
KPID=$!

H=$OUT/home; rm -rf $H; mkdir -p $H
export HOME=$H XDG_CONFIG_HOME=$H/.config XDG_DATA_HOME=$H/.local/share XDG_STATE_HOME=$H/.local/state XDG_CACHE_HOME=$H/.cache
# a few processes to act on: they are this run's, so the shots can end them
for n in deepwell.x86_64 zen hecate-shell; do
  printf '#!/bin/sh\nwhile :; do sleep 1; done\n' > $H/$n; chmod +x $H/$n
done
mkdir -p $H/.config/hecate-wisp; printf 'interval = 0.5\n' > $H/.config/hecate-wisp/config.toml
$H/deepwell.x86_64 & P1=$!
$H/zen & P2=$!
$H/hecate-shell & P3=$!
# MODE=pad: the pad comes from a stand-in for the shell's pad route (J1), stepped through a FIFO
if [ "${MODE:-window}" = pad ]; then
  FIFO=$OUT/pad.fifo; rm -f $FIFO; mkfifo $FIFO; exec 7<>$FIFO
  export HECATE_PAD_SOCKET=$RT/pad.sock
  python3 $HERE/../../haiiro-iced/harness/fake-pad-shell.py $HECATE_PAD_SOCKET $FIFO > $OUT/pad-shell.log 2>&1 &
  SPID=$!
  sleep 0.5
fi
RUST_LOG=${RUST_LOG:-hecate_wisp=debug} $BIN ${ARGS:-} > $OUT/wisp.log 2>&1 &
APID=$!
sleep ${START_S:-40}

# A step is "name|keys": p:<line> sends a pad route line (MODE=pad), t:<text> types, k:<key> presses (wtype names), d:<key> holds it for 1.5 s, c:<x> is Ctrl+x, w:<s> waits.
send() {
  local tok
  IFS=';' read -ra toks <<<"$1"
  for tok in "${toks[@]}"; do
    case $tok in
      t:*) wtype -d 30 -- "${tok#t:}" ;;
      k:*) wtype -k "${tok#k:}" ;;
      c:*) wtype -M ctrl "${tok#c:}" -m ctrl ;;
      d:*) (wtype -P "${tok#d:}" -s 1500 -p "${tok#d:}" &) ;;
      w:*) sleep "${tok#w:}" ;;
      p:*) echo "${tok#p:}" >&7 ;;
    esac
    sleep 0.25
  done
}
if [ "${MODE:-window}" = overlay ]; then
  steps=(
    "overlay-open|"
    "overlay-ask|k:Down;k:Down;t:a"
    "overlay-holding|d:x;w:0.55"
    "overlay-no|w:1.2;t:b"
    "overlay-priority|t:y;k:Right;k:Right;k:Right"
    "overlay-set|t:a"
    "overlay-corner|t:e"
  )
elif [ "${MODE:-window}" = pad ]; then
  steps=(
    "pad-processes|t:2;w:1;p:on one"
    "pad-tree|p:cmd y;p:cmd move down;p:cmd move down"
    "pad-unit|p:cmd a"
    "pad-signal|p:cmd x"
    "pad-signal-moved|p:cmd move down"
    "pad-signal-cancel|p:cmd b"
    "pad-priority|p:cmd menu"
    "pad-sorted|p:cmd b;p:cmd step 1"
    "pad-overview|p:cmd tab 1"
    "pad-360|p:on 360"
    "pad-off|p:off"
  )
else
steps=(
  "overview|"
  "overview-boxes|t:b"
  "overview-hidden|t:g;k:Return;k:Escape"
  "overview-back|t:b;t:g;k:Return;k:Escape"
  "processes|t:2;w:2"
  "processes-list|t:t"
  "processes-parent|t:t"
  "processes-unit|t:t;t:j;t:j;k:Return"
  "signal-menu|t:K"
  "priority-menu|k:Escape;t:p"
  "nice-prompt|t:n"
  "nice-typed|k:BackSpace;k:BackSpace;t:-5"
  "nice-rejected|t:9;k:Return"
  "filter|k:Escape;k:Escape;t:/;t:sleep"
  "filter-done|k:Return"
  "marks|k:Escape;k:Escape;k:Escape;t:/;t:deepwell;k:Return;t:j;k:space"
  "kill-asked|k:Escape;k:Escape;k:Escape;t:/;t:hecate-shell;k:Return;t:j;t:K;t:t"
  "sort-mem|k:Escape;k:Escape;k:Escape;t:M"
  "follow|t:F;t:j;t:j"
  "files|t:o"
  "help|t:~"
)
fi
for s in "${steps[@]}"; do
  IFS='|' read -r name keys <<<"$s"
  if [[ $name =~ $FILTER ]]; then
    send "$keys"; sleep ${STEP_S:-1.2}
    n=$(printf %02d $(( $(ls $OUT/*.png 2>/dev/null | wc -l) + 1 )))
    grim $OUT/$n-$name.png 2>>$OUT/grim.log && echo "$n $name" >> $OUT/steps.txt
  fi
  kill -0 $APID 2>/dev/null || { echo "wisp exited after $name" | tee -a $OUT/steps.txt; break; }
done
grep -E "panicked|Protocol error|ERROR" $OUT/wisp.log $OUT/compositor.log | tail -5
kill $APID $KPID $P1 $P2 $P3 ${SPID:-} 2>/dev/null; sleep 0.5; kill $CPID
