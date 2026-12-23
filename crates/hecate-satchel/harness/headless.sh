#!/usr/bin/env bash
# F2a's run on headless sway (pixman, lavapipe for wgpu): one screenshot per scripted step.
#   crates/hecate-satchel/harness/headless.sh <out dir> [filter regex]
# Run it inside the dev shell. Needs on PATH or as variables: SWAY (sway-unwrapped's sway),
# grim, wtype, magick; VK_ICD_FILENAMES for lavapipe and vulkan-loader on LD_LIBRARY_PATH;
# HAIIRO_FONTS_DIR; PY, a python with pywayland, and VPGEN for vpointer.py (see there).
# Build first: cargo build -p hecate-satchel, or point SATCHEL at a built binary.
# Headless sway has no input devices. Every wtype run adds a keyboard and takes it away again,
# and a client only binds the keyboard once the seat says it has one, so the first keys of a run
# are lost: a wtype that sleeps for the whole run keeps a keyboard on the seat.
set -u
OUT=$(realpath -m ${1:?out dir}); FILTER=${2:-.}
HERE=$(dirname $(realpath $0)); BIN=${SATCHEL:-$HERE/../../../target/${PROFILE:-debug}/hecate-satchel}
mkdir -p $OUT; rm -f $OUT/*.png $OUT/{steps,asks}.txt
RT=$(mktemp -d /tmp/satchel-rt.XXXX); chmod 700 $RT
export XDG_RUNTIME_DIR=$RT
printf 'output HEADLESS-1 resolution 1600x1000\ndefault_border none\nseat seat0 hide_cursor 0\n' > $OUT/sway.conf
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
  setsid ${SWAY:-sway} -c $OUT/sway.conf > $OUT/compositor.log 2>&1 </dev/null &
CPID=$!
for _ in $(seq 1 100); do ls $RT/wayland-? >/dev/null 2>&1 && break; sleep 0.1; done
export WAYLAND_DISPLAY=$(basename $(ls $RT/wayland-? | head -1))
export SWAYSOCK=$(ls $RT/sway-ipc.* | head -1)
export ICED_BACKEND=${ICED_BACKEND:-wgpu}
setsid wtype -s 3600000 x >/dev/null 2>&1 </dev/null &
KPID=$!

H=$OUT/home; bash $HERE/make-fixture.sh $H
# the pause steps copy a big file (BIG_MB, 6 GiB by default; zeros, not sparse)
case $FILTER in *pause*) head -c ${BIG_MB:-6144}M /dev/zero > $H/project/big.bin ;; esac
export HOME=$H XDG_CONFIG_HOME=$H/.config XDG_DATA_HOME=$H/.local/share XDG_STATE_HOME=$H/.local/state XDG_CACHE_HOME=$H/.cache
# MODE=pad: the pad comes from a stand-in for the shell's pad route (J1), stepped through a FIFO
if [ "${MODE:-window}" = pad ]; then
  FIFO=$OUT/pad.fifo; rm -f $FIFO; mkfifo $FIFO; exec 7<>$FIFO
  export HECATE_PAD_SOCKET=$RT/pad.sock
  python3 $HERE/../../haiiro-iced/harness/fake-pad-shell.py $HECATE_PAD_SOCKET $FIFO > $OUT/pad-shell.log 2>&1 &
  SPID=$!
  sleep 0.5
fi
# a stand-in for the shell: notes what it is asked
mkdir -p $OUT/bin
printf '#!/bin/sh\necho "$@" >> %s\n' $OUT/asks.txt > $OUT/bin/hecate-shell; chmod +x $OUT/bin/hecate-shell
export PATH=$OUT/bin:$PATH
RUST_LOG=${RUST_LOG:-hecate_satchel=debug} $BIN $H/project > $OUT/satchel.log 2>&1 &
APID=$!
sleep ${START_S:-4}

# A step is "name|keys": p:<line> sends a pad route line (MODE=pad), t:<text> types, k:<key> presses (wtype names), c:<x> is Ctrl+x,
# a:<x> is Alt+x,
# m:<x>,<y>,<left|right|middle|move> clicks there, w:<s> waits, s:<shell> runs a command as another
# process would (no ';' in it; $H is the fixture home), and
# d:<x>,<y>,<x2>,<y2>,<hold s> drags in the background (the shot lands while it hovers).
send() {
  local tok
  IFS=';' read -ra toks <<<"$1"
  for tok in "${toks[@]}"; do
    case $tok in
      t:*) wtype -d 30 -- "${tok#t:}" ;;
      k:*) wtype -k "${tok#k:}" ;;
      c:*) wtype -M ctrl "${tok#c:}" -m ctrl ;;
      a:*) wtype -M alt "${tok#a:}" -m alt ;;
      w:*) sleep "${tok#w:}" ;;
      s:*) H=$H bash -c "${tok#s:}" ;;
      p:*) echo "${tok#p:}" >&7 ;;
      m:*) IFS=, read -r x y b <<<"${tok#m:}"; $PY $HERE/vpointer.py $x $y $b ;;
      d:*) IFS=, read -r x y x2 y2 hold <<<"${tok#d:}"
           VP_HOLD=$hold setsid $PY $HERE/vpointer.py $x $y left $x2 $y2 </dev/null &
           sleep $(echo "$hold" | awk '{print $1 / 2 + 1.5}') ;;
    esac
    sleep 0.25
  done
}
if [ "${MODE:-window}" = pad ]; then steps=(
  "pad-on|p:on one;w:1"
  "pad-moved|p:cmd move down;p:cmd move down;p:cmd move down"
  "pad-actions|p:cmd y"
  "pad-actions-moved|p:cmd move down"
  "pad-actions-closed|p:cmd b"
  "pad-places|p:cmd menu"
  "pad-places-moved|p:cmd move down;p:cmd move down"
  "pad-places-closed|p:cmd b"
  "pad-into-folder|p:cmd move up;p:cmd move up;p:cmd move up;p:cmd a;w:1"
  "pad-up-a-folder|p:cmd b;w:1"
  "pad-find|p:view"
  "pad-find-closed|p:cmd b"
  "pad-360|p:on 360"
  # what is typed with the pad: the shell's keyboard (asks.txt has what a stand-in was asked)
  "pad-keyboard|p:view;w:1"
  "pad-keyboard-away|p:cmd move down"
  "pad-keyboard-again|p:cmd y;w:1"
  "pad-keyboard-done|p:cmd b;w:1"
  "pad-off|p:off"
  # the service menu on the last file, a picture
  "menu-file|p:on one;w:1;p:cmd step 1;w:1;p:cmd y"
  "menu-closed|p:cmd b;p:off"
); else steps=(
  "start|"
  "text|t:/;t:READ;k:Return"
  "code|t:/;t:src;k:Return;t:l"
  "back-up|t:h;t:/;t:tarn;k:Return;w:2"
  "spot|k:Tab"
  "which-key-goto|k:Escape;t:g"
  "sort-hints|k:Escape;t:,"
  "create-prompt|k:Escape;t:a;t:new-folder/"
  "help|k:Escape;t:~"
  "help-filter|t:/;t:sort"
  "archive|k:Escape;k:Escape;t:/;t:bundle;k:Return;t:l;w:1"
  "archive-deeper|t:j;t:l"
  "zip|t:h;t:h;t:/;t:spells;k:Return;t:l;w:1"
  "select|t:h;t:gg;k:space;k:space;t:v;t:j;t:j"
  "trash|k:Escape;k:Escape;t:/;t:blob;k:Return;t:d;w:1"
  "undo|t:u;w:1"
  "delete-confirm|t:/;t:blob;k:Return;t:D"
  "linemode-perms|t:n;t:mp"
  "linemode-size|t:,s"
  "context-menu|m:500,180,right"
  "menu-click-extract|m:570,379,left;w:1.5"
  "open-with|k:Escape;t:/;t:notes;k:Return;t:O"
  "conflict|k:Escape;t:y;t:/;t:docs;k:Return;t:l;t:p;w:1"
  "conflict-done|t:b;w:1"
  "tabs|t:h;t:t;t:/;t:src;k:Return;t:l"
  "search|t:1;t:s;t:chapter;k:Return;w:2"
  "filter|k:Escape;t:f;t:.md"
  "hidden|k:Escape;k:Escape;t:."
  "typed-cd|c:l;t:~/proj"
  "drag-spring|k:Escape;k:Escape;c:l;t:~/project;k:Return;w:1;t:gg;d:290,251,290,37,2.5"
  "drop-menu|w:2"
  "dropped-copy|m:350,101,left;w:1.5"
  "rubber-band|d:700,700,600,40,2"
  # a folder changed while off screen is listed again when it comes back (XF #1)
  "stale-leave|k:Escape;k:Escape;c:l;t:~/Downloads;k:Return;w:1;c:l;t:~/Documents;k:Return;w:1"
  "stale-back|s:printf hi > \$H/Downloads/arrived-while-away.txt;w:0.5;c:l;t:~/Downloads;k:Return;w:1.5"
  "stale-home-count|t:h;w:1.5"
  "quit-check|k:Escape;t:q"
  # pause and resume a copy from the task list (run them alone: headless.sh <out> pause)
  "pause-running|w:1;t:gg;t:jj;t:y;t:/;t:docs;k:Return;t:l;t:p;w:0.5;t:w"
  "pause-paused|k:space"
  "pause-still|w:2"
  "pause-resumed|k:space;w:1"
  "pause-done|w:15"
  # F2b (run them alone: headless.sh <out> f2b)
  "f2b-goto|w:1;t:g"
  "f2b-bookmark|t:1;w:1"
  "f2b-bulk|t:gg;t:v;t:j;t:j;t:r;w:1"
  "f2b-bulk-edit|t:A;t:-draft;k:Escape;t:j;t:A;t:-old;k:Escape;w:0.5"
  "f2b-bulk-done|t::;t:w;k:Return;w:1.5"
  "f2b-tasks|t:w"
  "f2b-trash|k:Escape;t:h;t:/;t:blob;k:Return;t:d;w:1.5;t:gt;w:1.5"
  "f2b-restore|t:r;w:2"
  "f2b-connect|k:Escape;t:gn;t:sftp://cakes@universe.local/srv/media"
  "f2b-recent|k:Escape;k:Escape;t:gr;w:0.5"
  "f2b-template|k:Escape;k:Escape;t:g1;w:1;t:a;k:Tab"
  # the spot, checksums, archives and actions by key (run them alone: headless.sh <out> parity)
  "parity-spot|w:1;t:/;t:notes;k:Return;k:Tab"
  "parity-sums|t:s;w:1;t:S"
  "parity-md5|t:jj;k:Return;w:1"
  "parity-spot-picture|k:Tab;t:/;t:tarn;k:Return;w:2;k:Tab;w:1"
  "parity-spot-folder|k:Tab;t:/;t:docs;k:Return;k:Tab;w:1"
  "parity-compress|k:Tab;t:C"
  "parity-extract-to|k:Escape;k:Escape;t:/;t:bundle;k:Return;w:1;s:true;a:e"
  "parity-extracted|k:Return;w:2"
  "parity-actions|t::;k:Tab"
  "parity-paste-name|k:Escape;k:Escape;s:printf hello | wl-copy;w:1;t:p;w:1"
); fi
for s in "${steps[@]}"; do
  IFS='|' read -r name keys <<<"$s"
  if [[ $name =~ $FILTER ]]; then
    send "$keys"; sleep ${STEP_S:-1.2}
    n=$(printf %02d $(( $(ls $OUT/*.png 2>/dev/null | wc -l) + 1 )))
    grim $OUT/$n-$name.png 2>>$OUT/grim.log && echo "$n $name" >> $OUT/steps.txt
  fi
  kill -0 $APID 2>/dev/null || { echo "satchel exited after $name" | tee -a $OUT/steps.txt; break; }
done
grep -E "panicked|Protocol error|ERROR" $OUT/satchel.log $OUT/compositor.log | tail -5
kill ${SPID:-} $APID $KPID 2>/dev/null; sleep 0.5; kill $CPID
