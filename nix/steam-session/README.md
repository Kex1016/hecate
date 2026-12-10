# hecate-steam

Steam's big-screen UI, fullscreen in gamescope, on the output you are on (plan part 13).

- `hecate-steam.sh`: the script. Asks hecate for the focused window's output (else the focused
  output), its logical size (a rotated or scaled output is not its mode's size) and refresh, runs
  `gamescope --backend wayland -f -W -H -r [--adaptive-sync] --mangoapp -e -- steam -gamepadui
  -steamos3 -steampal -steamdeck` as the transient user unit `hecate-steam` (stop the unit and
  everything in it ends), and moves gamescope's window to that output if it opened elsewhere.
  The unit gets the SteamOS session's variables for the quick access menu's performance overlay
  and frame limiter (`STEAM_USE_MANGOAPP`, `MANGOHUD_CONFIGFILE` under the runtime dir, since
  `/tmp` is private in Steam's sandbox, `STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER`, tearing, scaling). `--run <appid>` starts a game in the session's Steam: handed over when the session
  is up, else desktop Steam is shut down first and the session starts with the game. A game
  already running in desktop Steam is never shut down (exit 3). `--keep` refuses to touch desktop
  Steam (exit 2).
- `shims/`: SteamOS helpers for Steam's PATH, first in line only inside the session. Update
  checks say "no update" (exit 7), the BIOS and dock firmware checks say "nothing to update"
  (exit 0, else Steam pops an error on every update check), `steamos-session-select` ends the
  session, the polkit helpers that would format, rename or reset the machine refuse (exit 1).
- `nixos.nix` + the package's `fhsHelpers`: Steam calls `/usr/bin/steamos-polkit-helpers/...` by
  absolute path, which PATH never reaches, so the NixOS option
  `programs.hecate.gaming.steamSession.enable` (on by default with `gaming.enable` and
  `programs.steam.enable`) puts the same shims there through `programs.steam.extraPackages`.
- `default.nix`, `hecate-steam.desktop`: the package and its launcher entry.
- `../tests/vm-steam.nix`: VM test with hecate headless and stand-in `steam` and `gamescope`.

Enable with `wayland.windowManager.hecate.gaming.steamSession.enable` (adds the package and the
window rule for gamescope's window); it needs `programs.hecate.gaming.enable` and Steam, whose
NixOS side then adds the FHS helpers by itself.
