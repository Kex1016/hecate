# F0: Satchel spike

Throwaway code for task F0 of the hecate portal plan (cakeos `docs/plans/hecate-portal.md`).
Results: cakeos `docs/plans/hecate-portal/results/F0.md`. Deleted once F1 starts.

Its own Cargo workspace, never built by hecate's. Build inside hecate's dev shell:

```sh
cd spike/files && nix develop ../..# -c cargo build --release
```

- `bench` (`f0-bench`): `list <dir>` (threaded listing in batches + natural sort),
  `watch <dir> [n]` (inotify setup and event latency; `F0_WRITE_DIR` writes through another
  path), `mime <dir> [--file]` (xdg-mime by name and by name+magic against `file`),
  `one <file>`.
- `satchel-b`: route (b), a stock iced 0.14 window with its own `wl_data_device` on a second
  Wayland connection made from winit's `wl_display` (`src/wl.rs`). Drag out and in, clipboard
  copy/cut/paste in the formats Dolphin and GTK use, image and text previews, j/k/l/h/Enter,
  y (copy), x (cut), p (paste).

The headless harness (hecate with the key/button FIFO patch, scripts, tool closures) is in the
project files `portal/F0/harness/`, not here.
