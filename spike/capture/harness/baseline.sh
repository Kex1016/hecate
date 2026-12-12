#!/usr/bin/env bash
# Compositor + ticker CPU with no capture. Usage: baseline.sh <label> <secs>
. $(dirname "$0")/cpu.sh
OUT=${P0_LOGS:-/tmp/p0-logs}/$1; mkdir -p $OUT; S=$2
HP=$(cat /run/p0/hecate.pid); TP=$(cat /run/p0/ticker.pid)
h0=$(cpu_ticks $HP); t0=$(cpu_ticks $TP); sleep $S
echo "{\"hecate\":$(cpu_pct $HP $h0 $S),\"ticker\":$(cpu_pct $TP $t0 $S)}" | tee $OUT/cpu.json
