#!/usr/bin/env bash
# Starts `update-cakeos apply` as a system service of its own and returns once it runs. Root runs
# this, for the shell's updater (src/panels/updater/apply.rs).
#
# An update that switches restarts the shell, and systemd ends everything in the shell's service
# with it, so an update started there ends in the middle of its own switch. Its output goes to a
# file: a pipe to a shell that is gone would end it too. The next shell reads on from that file.
#
# usage: start.sh <folder> <update-cakeos> <boot|switch> <run>
# In <folder>: `run` (the run's name, who started it, the mode), `log`, and, once it has ended,
# `exit` (its exit code).
set -euo pipefail

dir=$1 tool=$2 mode=$3 run=$4
unit=hecate-update.service

case $(systemctl is-active "$unit" || true) in
    active | activating | deactivating | reloading)
        echo "!!! an update is running already" >&2
        exit 75
        ;;
esac

mkdir -p -m 755 "$dir"
rm -f "$dir/exit"
# only who started it reads what it prints
install -m 600 /dev/null "$dir/log"
chown "${SUDO_UID:-0}" "$dir/log"
printf '%s %s %s\n' "$run" "${SUDO_UID:-0}" "$mode" > "$dir/run.new"
mv -f "$dir/run.new" "$dir/run"

# the same environment it had as a child of sudo
env=()
while IFS= read -r name; do
    env+=("--setenv=$name")
done < <(compgen -e)

# shellcheck disable=SC2016 # for the service's bash
systemd-run --quiet --collect --service-type=exec --unit="$unit" \
    --description="CakeOS update" "${env[@]}" -- \
    "$BASH" -c '
        code=0
        "$2" apply --mode "$3" >> "$1/log" 2>&1 < /dev/null || code=$?
        echo "$code" > "$1/exit.new"
        mv -f "$1/exit.new" "$1/exit"
    ' hecate-update "$dir" "$tool" "$mode" || {
    code=$?
    # nothing runs: the next shell has no end to wait for
    rm -f "$dir/run"
    exit "$code"
}
