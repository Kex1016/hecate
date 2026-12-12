# P0 capture spike (delete after P1a and C1)

An `ext-image-copy-capture-v1` client feeding a PipeWire video source, on headless hecate.
Results and numbers: cakeos `docs/plans/hecate-portal/results/P0.md`.

| Binary | What it does |
| --- | --- |
| `p0-cast` | the capture client: output or toplevel source, shm buffers that are PipeWire's own memfds (zero copy in the client), header + damage metas, `NODE <id>` on stdout, stats on stderr |
| `p0-ticker` | test source: commits a fresh full frame at a fixed rate with the commit time drawn as a 64-cell code; `--layer` (full-output layer surface) or a toplevel, `--callbacks` to draw only after frame callbacks like a real client |
| `p0-sink` | PipeWire consumer: decodes the code, reports fps, end-to-end latency, gaps, metas |
| `p0-portal` | stub `org.freedesktop.impl.portal.ScreenCast` backend (no dialog) so OBS and browsers reach `p0-cast` through xdg-desktop-portal |

## Run

```sh
NP=$(nix eval --raw --impure --expr '(builtins.getFlake "git+file://'$PWD'/../..").inputs.nixpkgs.outPath')
nix-shell --arg pkgs "import $NP {}"          # tools: pipewire, wireplumber, xdp, gst, obs, firefox
cargo build --release
# hecate with harness/headless-renderer.patch applied (local only, never commit it), then:
HECATE=/path/to/patched/hecate harness/up.sh   # dbus, pipewire, wireplumber, headless hecate
. /run/p0/env
target/release/p0-ticker --layer &             # 1080p60 source
harness/e1.sh run1 30 --output headless-1 --max-fps 120
harness/portal-up.sh                           # then Firefox / OBS with the files in harness/
harness/down.sh
```
