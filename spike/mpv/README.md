# V0: libmpv inside iced (spike, deleted after)

Throwaway spike for task V0 of the hecate portal plan (cakeos `docs/plans/hecate-portal.md`,
part 10d). It puts libmpv into an iced 0.14 window four ways and measures each:

| Route | What | Where it runs |
| --- | --- | --- |
| `sub` | libmpv's OpenGL render API on an EGL window surface on a `wl_subsurface` below the iced surface; iced leaves a transparent hole and draws controls on top; `wp_viewport` crops it inside a scrolling pane | everywhere |
| `dmabuf` | libmpv's OpenGL render API (surfaceless EGL) into LINEAR dmabufs that iced's Vulkan device allocated and exported, sampled by an iced shader primitive; one surface, no copy | GPU only (needs a render node and dmabuf export) |
| `copy` | libmpv's OpenGL render API into an FBO, read back with `glReadPixels`, uploaded to a wgpu texture | everywhere |
| `sw` | libmpv's software render API into a CPU buffer, uploaded to a wgpu texture | everywhere |

Scenarios: `play` (12 s), `storm` (the window resized by the compositor, `hecate msg action
resize_to`, as fast as it goes for 5 s; with `--layout pane`, the preview pane's size animated
inside the window instead), `scroll` (the video in a file-manager-like pane that scrolls it
from fully visible, through clipped, to gone and back). Each run prints one JSON object.

```sh
# headless hecate, lavapipe/llvmpipe (see harness/headless.sh for the hecate build)
nix-shell shell.nix --arg pkgs "import $(nix eval --raw --impure --expr \
  '(builtins.getFlake "git+file://'$PWD'/../..").inputs.nixpkgs.outPath') {}" \
  --run 'cargo build --release && harness/headless.sh <hecate> <media dir> <out dir>'

# a real hecate session on a GPU
harness/pc.sh
```

Environment switches: `MPV_SPIKE_SUB=one-per-frame` makes the subsurface route swap at most once
per iced frame while it is synchronized; `MPV_SPIKE_RESIZE=iced` makes a full-window storm use
iced's `window::resize` instead of `hecate msg action resize_to`. `./harness/pc.sh followup`
runs the short second PC set.
