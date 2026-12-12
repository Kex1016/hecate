#!/usr/bin/env bash
# E1: 1080p60 output capture, shm, embedded cursor. Usage: e1.sh <label> <secs> [cast args...]
# Needs: up.sh done, a ticker running (pid in /run/p0/ticker.pid). Run inside p0sh after `. /run/p0/env`.
set -u
. $(dirname "$0")/cpu.sh
T=${P0_BIN:-$(cd "$(dirname "$0")/.." && pwd)/target/release}
L=$1; S=$2; shift 2
OUT=${P0_LOGS:-/tmp/p0-logs}/$L; mkdir -p $OUT
HP=$(cat /run/p0/hecate.pid); TP=$(cat /run/p0/ticker.pid)
$T/p0-cast "$@" --seconds $((S+4)) > $OUT/cast.out 2> $OUT/cast.err & CP=$!
sleep 2
$T/p0-sink --target p0-cast --seconds $S ${SINK_ARGS:-} > $OUT/sink.out 2> $OUT/sink.err & SP=$!
sleep 1
h0=$(cpu_ticks $HP); t0=$(cpu_ticks $TP); c0=$(cpu_ticks $CP); s0=$(cpu_ticks $SP)
M=$((S-3)); sleep $M
echo "{\"hecate\":$(cpu_pct $HP $h0 $M),\"ticker\":$(cpu_pct $TP $t0 $M),\"cast\":$(cpu_pct $CP $c0 $M),\"sink\":$(cpu_pct $SP $s0 $M)}" > $OUT/cpu.json
wait $SP; wait $CP
echo "== $L"; cat $OUT/cpu.json; grep SUMMARY $OUT/cast.out $OUT/sink.out | sed 's/.*SUMMARY //'
