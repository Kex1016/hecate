# Gamepad VM test (`checks.vm-gamepad`, task G8)

The plan's part 12: gamepad mode tested with nobody holding a pad. `../gamepad.nix` is the
test; this folder is its harness.

| File | What it is |
| --- | --- |
| `pads.py` | Root service: two uinput pads with xpad's capabilities, a 360 pad (`045e:028e`, "Microsoft X-Box 360 pad") and Steam's virtual pad (`28de:11ff`, "Microsoft X-Box 360 pad 0", G0's ids). Commands from the FIFO `/run/gamepad-pads` (`tap 360 a`, `chord 360 view+menu`, `hold`/`release`, `stick`, `trigger`, `dpad`); every report is a line in `/run/gamepad-marks` with both clocks. |
| `fakes.py` | One script under three names, so `/proc/<pid>/comm` is what an owner check expects: `steam` (the client: holds every pad, never counts; with `steam://rungameid/<id>` it launches the fixture's game), `fake-game` (opens the pad, logs every event it reads to `/tmp/gamepad/game-<appid>.log`, runs inside a `foot` window so it descends from the window's pid), `winedevice.exe` (Wine's service: holds Steam's virtual pad with `SteamAppId`). A Proton game is a `foot --app-id gamescope` window around a pad-less `fake-game` and a `winedevice.exe`. |
| `owner.py` | The owner rules of part 2 as G0 corrected them, in plain Python: the oracle G1's owner check is compared with, and the baseline for the 5 ms scan budget. |
| `steam-fixture.py` | `~/.local/share/Steam` for the games service (G4): `libraryfolders.vdf`, four `appmanifest_*.acf` (two native, two Proton), `localconfig.vdf` with last played and playtime, a binary `shortcuts.vdf` with one non-Steam game, `config/loginusers.vdf`, and placeholder cover, hero and logo art per game in `appcache/librarycache/<appid>/`. Also `games.json` for `fakes.py`. |

uinput devices all live under `/devices/virtual/input`, where only Steam's pads count, so the
test sets `HECATE_TEST_PADS=1` for every process: G1's shell and `owner.py` then count virtual
pads as real ones. Nothing else sets it. G1 also ships `hecate-testpad` (a uinput pad driven
from stdin, and `hold` for a stand-in game); this test keeps `pads.py` for its FIFO (steps from
the test script at any time, two pads in one process) and its marks file with both clocks, which
the press-to-frame budget needs.

## Steps today

1. **pads**: both pads appear with their ids and names, each with an event and a js node,
   udev tags them as joysticks, logind's uaccess gives alice (on tty1) read/write, and the
   owner rules see both, or only Steam's without the test allowance.
2. **steam-client**: the Steam stand-in holds all four nodes and the owner stays `free`.
3. **native-game**: `steam steam://rungameid/400100` opens the game's window; the owner is
   `game`, the holder `fake-game` with app id 400100; A and D-pad presses reach it.
4. **background-game**: another window focused, the game still holding the pad: `free`.
5. **unplug**: the pads go away (game logs `lost`, no pads, `free`) and come back (the game
   opens them again, `game`).
6. **proton-game**: a `gamescope` window; the holder is `winedevice.exe` on Steam's virtual pad
   with app id 400200, found by descending from the window's pid.
7. **owner-scan-budget**: `owner.py` 50 times with the session's processes and with 300 more.

Outputs: `shots/`, `budgets.json`, the marks file and the stand-ins' logs.

## Steps G1 to G7 add

Each one lands with the task that makes it possible. What the test needs from the shell is
listed so those tasks can build to it (or say what they built instead):

| Step | Needs | What it checks | What the test needs |
| --- | --- | --- | --- |
| owner agrees | G1 | In every step above, the shell's owner and game pid equal `owner.py`'s | G1's `services::gamepad::State` (mode, owner) readable from outside: `hecate-shell msg gamepad state` printing it as JSON, with the game's pid and the pads (node, `vendor:product`) |
| enter pad mode | G1, G2 | A pad press with no game focused: `mode` is `pad`, hecate hides the pointer | G2 merged; the shell sends `hide_pointer` on entering |
| controller home | G3, G4, G5 | View+Menu tap opens the home; covers come from the fixture, only the focused one in colour; screenshot | The layer namespaces of home, games page and square menu, in G5's hand-back |
| move and launch | G3, G5 | D-pad moves focus (screenshot per move), A on a game writes `rungameid/<id>` to `steam-launches.log`; the owner turns `game` and the home closes | The home launches through `steam` on PATH (the stand-in) |
| square menu | G5 | Hold View+Menu: the 3x3 grid; stick to a cell, release opens it; centre cancels | Cell config in the shell config |
| shell menu over a game | G7 | View+Menu over the game opens the shell menu; while open the game's log gets no events (EVIOCGRAB); B closes it and events reach the game again; the same with the shell killed (`kill -9`) and with the pad unplugged while the menu is open: the game reads the pad afterwards | The menu's namespace |
| game exits | G1 | Stopping the game: the next pad press enters pad mode | – |
| leave pad mode | G1, G2, G6 | A key press leaves pad mode; typing in the launcher's search field keeps it | hecate's e2e key FIFO (`HECATE_E2E_KEYS`, as in `vm-native-shell.nix`) |
| pad layouts | G6 | A screenshot of every panel's pad layout (bar, launcher, quick panel, notifications, media, session menu, settings pages) | Each panel's namespace, as in `vm-native-shell.nix` |
| budgets | G1, G5 | Pad press to frame ≤ 50 ms (D-pad on the home); the shell's owner scan ≤ 5 ms; home opens ≤ 150 ms with art cached (second open) | Press to frame: the marks file joined with the shell's `WAYLAND_DEBUG` commits on the pad layer, N16's `parse.py` way. Owner scan: the shell logs each scan's duration at debug level (or `msg gamepad state` carries the last one) |

The shell joins the test the way `vm-native-shell.nix` runs it (a `hecate-shell` user service
against the headless hecate, `HECATE_E2E_KEYS`); that test's helpers (`wait_layer`, `shot`)
move over then.
