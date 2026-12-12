#!/usr/bin/env bash
# Start the stub ScreenCast backend and the xdg-desktop-portal frontend. Inside p0sh, after `. /run/p0/env`.
set -eu
RUN=/run/p0
T=${P0_BIN:-$(cd "$(dirname "$0")/.." && pwd)/target/release}
mkdir -p $RUN/portals $XDG_CONFIG_HOME/xdg-desktop-portal
cat > $RUN/portals/hecatep0.portal <<T
[portal]
DBusName=org.freedesktop.impl.portal.desktop.hecatep0
Interfaces=org.freedesktop.impl.portal.ScreenCast;
UseIn=hecate
T
cat > $XDG_CONFIG_HOME/xdg-desktop-portal/hecate-portals.conf <<T
[preferred]
default=none
org.freedesktop.impl.portal.ScreenCast=hecatep0
T
# With XDG_DESKTOP_PORTAL_DIR set, xdp reads portals.conf from that directory, not XDG_CONFIG_HOME.
cp $XDG_CONFIG_HOME/xdg-desktop-portal/hecate-portals.conf $RUN/portals/
P0_CAST=$T/p0-cast $T/p0-portal > $RUN/portal.log 2>&1 & echo $! > $RUN/portal.pid
sleep 0.5
XDG_DESKTOP_PORTAL_DIR=$RUN/portals G_MESSAGES_DEBUG=all $P0_XDP/libexec/xdg-desktop-portal -r -v > $RUN/xdp.log 2>&1 & echo $! > $RUN/xdp.pid
sleep 1.5
grep -iE "screencast|hecatep0|error" $RUN/xdp.log | head -10
