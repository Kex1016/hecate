# Gamepad VM test (`checks.vm-gamepad`, task G8)

The plan's part 12: gamepad mode tested with nobody holding a pad. `../gamepad.nix` is the
test; this folder is its harness.

| File | What it is |
| --- | --- |
| `pads.py` | Root service: two uinput pads with xpad's capabilities, a 360 pad (`045e:028e`, "Microsoft X-Box 360 pad") and Steam's virtual pad (`28de:11ff`, "Microsoft X-Box 360 pad 0", G0's ids). Commands from the FIFO `/run/gamepad-pads` (`tap 360 a`, `chord 360 view+menu`, `hold`/`release`, `wait`, `stick`, `trigger`, `dpad`); every report, and every rumble played on a pad, is a line in `/run/gamepad-marks` with both clocks. |
| `fakes.py` | One script under three names, so `/proc/<pid>/comm` is what an owner check expects: `steam` (the client: holds every pad, never counts; with `steam://rungameid/<id>` it launches the fixture's game), `fake-game` (opens the pad, logs every event it reads to `/tmp/gamepad/game-<appid>.log`, runs inside a `foot` window so it descends from the window's pid), `winedevice.exe` (Wine's service: holds Steam's virtual pad with `SteamAppId`). A Proton game is a `foot --app-id gamescope` window around a pad-less `fake-game` and a `winedevice.exe`. |
| `owner.py` | The owner rules of part 2 as G0 corrected them, in plain Python: the oracle G1's owner check is compared with, and the baseline for the 5 ms scan budget. |
| `steam-fixture.py` | `~/.local/share/Steam` for the games service (G4): `libraryfolders.vdf`, four `appmanifest_*.acf` (two native, two Proton), `localconfig.vdf` with last played and playtime, a binary `shortcuts.vdf` with one non-Steam game, `config/loginusers.vdf`, and placeholder cover, hero and logo art per game in `appcache/librarycache/<appid>/`. Also `games.json` for `fakes.py`. |

uinput devices all live under `/devices/virtual/input`, where only Steam's pads count, so the
test sets `HECATE_TEST_PADS=1` for every process: G1's shell and `owner.py` then count virtual
pads as real ones. Nothing else sets it. G1 also ships `hecate-testpad` (a uinput pad driven
from stdin, `hold` for a stand-in game, and `rumble`); this test keeps `pads.py` for its FIFO (steps from
the test script at any time, two pads in one process) and its marks file with both clocks, which
the press-to-frame budget needs.

## Steps

Harness steps (always on):

1. **pads**: both pads appear with their ids and names, each with an event and a js node,
   udev tags them as joysticks, logind's uaccess gives alice (on tty1) read/write, and the
   owner rules see both, or only Steam's without the test switch.
2. **steam-client**: the Steam stand-in holds all four nodes and the owner stays `free`.
3. **native-game**: the game's window (`steam_app_400100`) opens; the owner is `game`, the
   holder `fake-game` with app id 400100; A and D-pad presses reach it.
4. **background-game**: another window focused, the game still holding the pad: `free`.
5. **unplug**: the pads go away (game logs `lost`, no pads, `free`) and come back (the game
   opens them again, `game`).
6. **proton-game**: a `gamescope` window; the holder is `winedevice.exe` on Steam's virtual pad
   with app id 400200, found by descending from the window's pid.
7. **owner-scan-budget**: `owner.py` 50 times with the session's processes and with 300 more.

Shell steps, each on when its source is in the tree (`gamepad.nix` checks the paths):

| Step | Needs | What it checks |
| --- | --- | --- |
| owner agrees | G1 | In every owner step above, `hecate-shell msg gamepad state` gives the same owner and holder pid as `owner.py` (30 s to come round: `recheck` is asynchronous) |
| shell-start | G1 | The shell sees both pads (`vendor:product`), mode `desktop` |
| pad-threads | G1 | `hecate-pads` and `gilrs` sleep for 10 s with two pads lying still and with none (fewer than 20 wakeups each), pads plugged in after that are listed within 20 s, and `hecate-testpad rumble` (the shell's own rumble) plays on the 360 pad |
| enter-pad-mode | G1 (G5) | A pad press with nothing focused: mode `pad`, and the home opens (`hecate-shell:padHome`) |
| home-moves | G5 | D-pad moves, RB to the games page, B closes, `padHomeOpen` reopens; a screenshot per move |
| chord-over-home | G5, G7 | View+Menu+RB over the home takes a screenshot and leaves the page alone (RB alone turns it) |
| dpad-release | G1 | The D-pad (a hat) tapped and held past the repeat delay: afterwards `gamepad state` has nothing in `held` |
| launcher-b | N7, G6 | `searchToggle` in pad mode with nothing searched: B, B closes. Again, typing `steam`: D-pad down then up (the caret comes back), B, B closes |
| square-menu | G5, G7 | Hold View+Menu: `hecate-shell:padSquare`; stick up, back to the centre, release: cancelled, still pad mode |
| locked-pad | G5, N18 #2 | With the home open, `lock activate`: mode `desktop`, the home closes; A, RB, X, Y and the d-pad under the lock enter no pad mode, map no `hecate-shell:pad*` layer and launch nothing; the password unlocks and the next press enters pad mode |
| native-game | G5 | A on the home's first tile writes `hecate-steam --run 400100`; the game's window takes the focus, mode `game`, the home closes |
| shell-menu | G7 | View+Menu over the game: the menu grabs the pads (the test waits for the shell's "pads grabbed" line) and the game reads nothing; B closes it and the game reads again |
| shell-menu-releases | G7, RG1 #1 | View up, then Menu 5 s later: the menu grabs only after Menu is up, and every View/Menu press the game saw has its release |
| shell-menu-idle | G7 | No pad input for 30 s: the menu lets go and closes, the game reads again |
| shell-menu-killed | G7 | The shell's process SIGKILLed with the menu open: the game survives (launches run in their own scope) and reads the pad again; the shell is restarted |
| shell-menu-unplug | G7 | Every pad unplugged with the menu open: the menu closes, the replugged pad is the game's |
| games-exit | G1 | The games stopped: owner `free`; the next pad press enters pad mode |
| leave-pad-mode | G1, G2 | A key press leaves pad mode (G2's input activity; off until G2 is in the tree) |
| terminal-server | G1 | A game started from a window of `foot --server` (one process for all its windows): with a terminal window focused the owner is `free`, with the game's own window it is `game` |

Not yet: G6's pad layouts of the panels (a screenshot step per panel once G6 merges), press to
frame through a real evdev read (budgets below), Big Picture.

Outputs: `shots/`, `budgets.json`, the shell's journal, the marks file and the stand-ins' logs.
With a reused VM state directory the driver nests a stale copy: take the newest `budgets.json`.

## Budgets

`bench.sh` measures the home's budgets on a headless host the way N16 measured the launcher
(see its header). Under TCG the VM's timings mean nothing; with KVM in CI, `budgets.json` carries
the shell's own owner-check durations (`last_check_us`).
