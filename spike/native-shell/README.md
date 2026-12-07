# N1: two-toolkit spike for the native shell

Throwaway code for task N1 of the native shell plan (cakeos `docs/plans/native-shell.md`):
the same small shell written twice, in **iced** 0.14 + `iced_layershell`/`iced_sessionlock`
0.19 and in **gpui** (Zed v1.30.2), measured on headless hecate against N1's bar. Deleted once
the toolkit is chosen. Results and the verdict: cakeos `docs/plans/native-shell/results/N1.md`.

Each spike has:

- a bar (layer shell, top, 32 px, exclusive zone) on **every output**, following hotplug;
- a popup menu from the bar (an `xdg_popup` on the layer surface);
- a launcher (overlay layer, exclusive keyboard) with a text field, IME through
  `text-input-v3`, filtering the same 400 app names (`shared/apps.rs`);
- a session lock (`ext-session-lock-v1`) on every output, with a surface for an output
  plugged in while locked; typing `unlock` + Enter unlocks.

```
iced/            spike-iced: shell [--launcher] [--popup] | lock
gpui/            spike-gpui: the same
gpui/patches/    session-lock.patch: the one gpui patch (popups are upstream since v1.30)
gpui/fetch-zed.sh  checks Zed out at the pin into gpui/zed and applies the patch
shared/apps.rs   the app list both launchers filter
harness/         headless hecate, the bench, the parser, the dev shell
```

## Running it

Everything runs inside `harness/shell.nix` with hecate's own nixpkgs (rustc 1.98, Mesa for
lavapipe/llvmpipe, fcitx5 with pinyin, grim, wtype, sysstat):

```sh
cd spike/native-shell
nixpkgs=$(nix eval --raw --impure --expr '(builtins.getFlake "git+file://'"$PWD"'/../..").inputs.nixpkgs.outPath')
nix-shell harness/shell.nix --arg pkgs "import $nixpkgs {}"

gpui/fetch-zed.sh
(cd iced && cargo build --release)
(cd gpui && cargo build --release)
```

The bench needs a hecate binary with `harness/headless-outputs.patch` applied (local only,
never for hecate itself): it gives `--backend headless` a renderer (so grim works), N outputs
(`HECATE_E2E_OUTPUTS`, `HECATE_E2E_SIZE`) and a FIFO that types through the seat
(`HECATE_E2E_KEYS`, used by `harness/keys.py`; a virtual keyboard skips the input method's grab).

```sh
git -C ../.. apply spike/native-shell/harness/headless-outputs.patch   # then build hecate
export HAIIRO_FONTS_DIR=$(nix build --no-link --print-out-paths ../..#haiiro-fonts)
harness/bench.sh iced/target/release/spike-iced out/iced ../../target/release/hecate 3
harness/bench.sh gpui/target/release/spike-gpui out/gpui ../../target/release/hecate 3
harness/parse.py out/iced iced; harness/parse.py out/gpui gpui
git -C ../.. checkout crates/hecate/src/cli.rs                         # drop the patch again
```

`bench.sh` starts a fresh hecate (two 1920x1080 outputs, no animations, no blobs) for each
phase: start + 20 s idle with bars only, typing + memory + 20 s idle with the launcher open,
the popup, fcitx5 pinyin (`nihao` + space must commit 你好), and the lock (both outputs, unplug
output 2 with `hecate msg set outputs.headless-2.enable false`, plug it back, unlock). Frames
are buffer commits in the client's `WAYLAND_DEBUG` log; `parse.py` explains the rules.
