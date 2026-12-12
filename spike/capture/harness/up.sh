#!/usr/bin/env bash
# Bring up: session D-Bus, PipeWire, WirePlumber, headless hecate (renderer on). Run inside p0sh.
# Env: OUTPUTS (1), SIZE (1920x1080), RUN (/run/p0)
set -eu
RUN=${RUN:-/run/p0}
rm -rf "$RUN"; mkdir -p -m 700 "$RUN"
export XDG_RUNTIME_DIR=$RUN XDG_CONFIG_HOME=$RUN/config XDG_STATE_HOME=$RUN/state XDG_DATA_HOME=$RUN/data XDG_CACHE_HOME=$RUN/cache HOME=$RUN/home
mkdir -p "$XDG_CONFIG_HOME/hecate" "$HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME"
# A plain config: no shell, no splash, no animations.
cat > "$XDG_CONFIG_HOME/hecate/config.toml" <<'T'
[animations]
enable = false
T
cat > "$RUN/dbus.conf" <<T
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$RUN/bus</listen>
  <servicedir>$P0_XDP/share/dbus-1/services</servicedir>
  <servicedir>$RUN/dbus-services</servicedir>
  <policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>
T
mkdir -p "$RUN/dbus-services"
dbus-daemon --config-file="$RUN/dbus.conf" --nofork --print-address > "$RUN/dbus.addr" 2> "$RUN/dbus.log" &
echo $! > "$RUN/dbus.pid"
sleep 0.5
export DBUS_SESSION_BUS_ADDRESS=unix:path=$RUN/bus
pipewire > "$RUN/pipewire.log" 2>&1 & echo $! > "$RUN/pipewire.pid"
sleep 0.5
wireplumber > "$RUN/wireplumber.log" 2>&1 & echo $! > "$RUN/wireplumber.pid"
HECATE_E2E_RENDER=1 HECATE_E2E_OUTPUTS=${OUTPUTS:-1} HECATE_E2E_SIZE=${SIZE:-1920x1080} RUST_LOG=${RUST_LOG:-info} \
  ${HECATE:-hecate} --backend headless > "$RUN/hecate.log" 2>&1 &
echo $! > "$RUN/hecate.pid"
for i in $(seq 50); do grep -q "WAYLAND_DISPLAY=" "$RUN/hecate.log" && break; sleep 0.2; done
WD=$(grep -o 'WAYLAND_DISPLAY=[^ ]*' "$RUN/hecate.log" | head -1 | cut -d= -f2 | tr -d '"')
cat > "$RUN/env" <<T
export XDG_RUNTIME_DIR=$RUN XDG_CONFIG_HOME=$RUN/config XDG_STATE_HOME=$RUN/state XDG_DATA_HOME=$RUN/data XDG_CACHE_HOME=$RUN/cache HOME=$RUN/home
export DBUS_SESSION_BUS_ADDRESS=unix:path=$RUN/bus WAYLAND_DISPLAY=$WD XDG_CURRENT_DESKTOP=hecate XDG_SESSION_TYPE=wayland
T
echo "up: WAYLAND_DISPLAY=$WD"
