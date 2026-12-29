# hecate-steam

Steam's big-screen UI, fullscreen in gamescope, on the output you are on (plan part 13).

- `hecate-steam.sh`: the script. Asks hecate for the focused window's output (else the focused
  output), its logical size (a rotated or scaled output is not its mode's size) and refresh, runs
  `gamescope --backend wayland -f -W -H -r [--adaptive-sync] --mangoapp -e -- steam -gamepadui
  -steamos3 -steampal -steamdeck` as the transient user unit `hecate-steam` (stop the unit and
  everything in it ends), and moves gamescope's window to that output if it opened elsewhere.
  `--stop` (also the launcher entry's "Stop" and Steam's "Switch to Desktop") refuses while a game
  runs in the session (exit 3, with a notification), else asks Steam to quit and waits for it, so
  cloud saves are synced; `--stop --force` ends it with the game.
  The unit gets the SteamOS session's variables for the quick access menu's performance overlay
  and frame limiter (`STEAM_USE_MANGOAPP`, `MANGOHUD_CONFIGFILE` under the runtime dir, since
  `/tmp` is private in Steam's sandbox, `STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER`, tearing, scaling). `--run <appid>` starts a game in the session's Steam: handed over when the session
  is up, else desktop Steam is shut down first and the session starts with the game. A game
  already running in desktop Steam is never shut down (exit 3). `--keep` refuses to touch desktop
  Steam (exit 2).
- `shims/`: SteamOS helpers for Steam's PATH, first in line only inside the session. `steamos-update`
  is Steam's own "Check for updates" (below), the BIOS and dock firmware checks say "nothing to update"
  (exit 0, else Steam pops an error on every update check), `steamos-session-select` ends the
  session (`hecate-steam --stop`), the polkit helpers that would format, rename or reset the machine
  refuse (exit 1), and the time zone is set through timedated, which says no where the system
  configuration sets it. Games inherit this PATH: `pkexec` runs Steam's own helpers as the user
  and hands everything else to the real one.
- `steamos-update-host.sh`: what `steamos-update` does. Steam's sandbox can't become root and has
  its own `/etc`, so the shim starts this outside with `systemd-run --user`. It reads
  `/etc/hecate/steam-update` (`programs.hecate.gaming.steamSession.update`; without it Steam is told
  "no update"): a program that says whether there is an update, a system unit that installs it for
  the next start (polkit has to let the user start it), and the log Steam's progress bar is counted
  from. The unit goes on when Steam quits. When it is done, and no game runs, the shell asks to
  restart (`hecate-shell msg restart ask`), over Steam. Nothing here switches the running system. It only
  installs what a check found: Steam's button also says "install" for the system when just the client
  has an update, and its first-run setup does without asking (if that checks first, the update does go in, for the next start).
- `test.sh`: the package's install check, `--stop`, the updates and the shims against stand-ins.
- `nixos.nix` + the package's `fhsHelpers`: Steam calls `/usr/bin/steamos-polkit-helpers/...` by
  absolute path, which PATH never reaches, so the NixOS option
  `programs.hecate.gaming.steamSession.enable` (on by default with `gaming.enable` and
  `programs.steam.enable`) puts the same shims there through `programs.steam.extraPackages`.
- `default.nix`, `hecate-steam.desktop`: the package and its launcher entry.
- `../tests/vm-steam.nix`: VM test with hecate headless and stand-in `steam` and `gamescope`.

Enable with `wayland.windowManager.hecate.gaming.steamSession.enable` (adds the package and the
window rule for gamescope's window, which matches every gamescope window: a game you start in
gamescope yourself opens fullscreen and frameless too, unless a rule of yours says otherwise); it
needs `programs.hecate.gaming.enable` and Steam, whose NixOS side then adds the FHS helpers by
itself.
