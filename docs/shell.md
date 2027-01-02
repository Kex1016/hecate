# The desktop shell

The hecate desktop shell is `hecate-shell`: one native process written in Rust with
[iced](https://iced.rs). It draws the bar, the panels, the lock screen and the login screen,
and runs the services behind them (audio, network, Bluetooth, MPRIS, notifications, tray,
polkit, idle, Claude). There is no QML and no Quickshell: the older shell from
illogical-impulse and end4-pC was removed when the native shell took over. Its history and
licence notes are in git.

The shell talks to hecate through hecate's own IPC crate (`hecate-ipc`), typed, over one
event-stream connection. Nothing parses `hecate msg -j` output.

## What it is

- **One process, many surfaces.** `hecate-shell` runs one iced daemon on `iced_exwlshell` 0.21.
  Every surface is a wlr-layer-shell surface (or an xdg_popup on one of them), drawn per output.
  The lock is ext-session-lock, through the same crate: the shell asks for the lock and gets a
  lock surface on every output, including outputs plugged in while locked.
- **Look.** Everything is drawn with the haiiro kit ([`crates/haiiro-iced`](../crates/haiiro-iced/README.md)).
  The colours are fixed (Rosé Pine tokens), the faces are Cantrip, Jacquard and Unifont from
  `haiiro-fonts`, and the background is the blob layer unless a wallpaper is set.
- **Idle.** A panel that is closed draws nothing. The kit's gallery pages draw zero frames
  while idle, which the harness checks.

## Crate layout

`crates/hecate-shell/src/`:

- **`core/`**: the shell process.
  - `mod.rs` is the iced daemon. Subscriptions (config file, hecate's event stream, the shell
    socket, Wayland outputs, each panel's own) become messages. After each update the core asks
    the enabled panels which surfaces they want and opens, changes or closes layer surfaces to
    match.
  - `panel.rs` is the contract. A panel is plain state with typed messages. It reads what it
    needs from `Ctx` (config, compositor state, outputs, lock state), says which surfaces it
    wants (`Panel::surfaces`), draws them (`Panel::view`) and answers its IPC targets and
    shortcuts. `Erased` lets the core hold panels with different message types in one list.
    A panel never opens or closes a surface by hand.
  - `surfaces.rs` holds the surface model: `On::{Each, Named, Focused}` for where a surface
    goes, `Kind::{Layer, Popup}` for what it is, and `plan()`, which turns the wanted surfaces
    into opens, changes and closes.
  - `panels.rs` is the list of switch names with the QML component each one replaced.
  - `probe.rs` is a label on every output that checks the core end to end. It stays as a debugging aid.
- **`ipc/`**: the shell's socket, the client side of `hecate-shell msg`, the old target names
  (`targets.rs`) and hecate's compositor connection (`compositor.rs`). See below.
- **`config/`**: the config file, read with serde. See below.
- **`services/`**: the parts that aren't drawn. Each service is a task with one state value and
  a command channel (`hub.rs`). Panels read the state with `hub::watch` and send commands
  through a `hub::Handle`. Shell-outs stay where nothing better exists yet (`pactl` for audio, the EQ script).
- **`panels/`**: the panels, one module each. See the list below.
- **`main.rs`**: the subcommands (below).

`crates/haiiro-iced/` is the kit. It is a library, plus the `haiiro-gallery` binary.

## Subcommands

```
hecate-shell                           run the shell
hecate-shell msg <target> <fn> [args]  call the shell
hecate-shell msg --targets             the target names and their functions
hecate-shell msg --native              the targets the running shell answers
hecate-shell panels                    the panel names `$HECATE_SHELL_PANELS` takes
hecate-shell greeter                   hecate-greetd's login screen (see below)
hecate-shell config path|check|schema|get <key>|set <key> <value>
```

## IPC

The socket is `$HECATE_SHELL_SOCKET`, else `$XDG_RUNTIME_DIR/hecate-shell.sock`. It speaks
newline-delimited JSON, one request line and one response line:

```
{"call":{"target":"bar","function":"toggle","args":[]}}   ->  {"ok":null}
{"call":{"target":"gameMode","function":"isOn","args":[]}} ->  {"ok":"false"}
{"call":{"target":"settings","function":"open","args":[]}} ->  {"not_mine":null}
"targets"                                                  ->  {"targets":[...]}
```

- `not_mine` means no running panel or service answers that target (its panel is switched off
  with `$HECATE_SHELL_PANELS`). `hecate-shell msg` then says "nothing answers" and exits 1.
- The targets are the old QML shell's names (`ipc/targets.rs`, with each function's arguments
  and return type). The binds (`nix/shell-binds.nix`) and hecate-greetd
  call `hecate-shell msg` with those names, so renaming nothing was needed.
- Shortcuts go through the `shortcut` target (`shortcut <name>`), which runs whichever panel
  registered that name.
- Crossroads (the portal backend) asks the person through the `portal` target: `ask <json>`
  (answered when the person answers), `update <id> <json>`, `close <id>`. The core hands each
  question to the panel that lists its `kind` (`Panel::portal_kinds`), one at a time and never
  while the session is locked (`core/portal.rs`; the contract is
  `crates/hecate-crossroads/src/shell.rs`). `hecate-shell msg portal ask '<json>'` waits for
  the answer, so the dialogs can be tried from a terminal.
- These dialogs, the sharing picker, an app's screenshot and the Bluetooth pairing question can come
  up while you type, so no key says yes until the dialog has been on screen for a second and nothing
  was typed for a second. A button waits half a second, and a second after typing. Esc refuses at once
  (`core/arm.rs`).

hecate's own socket and event stream are described in [ipc.md](ipc.md).

## Config

- **File**: `$HECATE_SHELL_CONFIG`, else `$XDG_CONFIG_HOME/illogical-impulse/config.json`.
  It is the same JSON file and the same keys the QML shell used, so settings carry over.
- **Reading** is lenient. A missing file is the defaults. A key of the wrong type falls back to
  its default with a warning. `watch` reloads the file when it changes on disk.
- **Writing**: `Store::set` takes dotted keys and writes the file in place, following the old
  `setNestedValue` (`"true"` and numbers in strings become JSON values).
- **Which panels run**: every panel but `probe` and `greeter`. `$HECATE_SHELL_PANELS`
  (comma-separated) runs only the panels it names, for demo runs and tests. `hecate-shell panels`
  prints the names. Panels that are not in the list are off, and their surfaces are closed.
  `greeter` is left out of such a list: only `hecate-shell greeter` runs the login screen. The
  config has no panel list: the old `nativeShell.panels` key is ignored.
- **Settings page**: the shell's own settings writes the same keys. Rows that belong to hecate
  go to `~/.config/hecate/shell.json` and `shell.toml` instead.
- **Keybinds**: Settings › keybinds lists every bind with where it comes from, and changes them.
  Its changes go to `~/.config/hecate/keybinds.toml`, only the binds that differ from Nix;
  deleting the file undoes them all. A change hecate refuses is taken back. The file is apart from
  `shell.toml` so that a rollback to an older hecate leaves it unread
  (`panels/settings/keybinds.rs`; the model is `panels/keys/binds.rs`).

## Panels

Switch name in brackets where it differs from the panel's module.

- **probe**: a label per output, to check the core.
- **bar** (`bar`): the 40px bar on every output. Workspaces, the focused window, clock and date,
  now playing, the modifiers sticky keys hold down, tray, the updates count, what senses you (see
  below), keyboard layout, Claude, volume, AirPods, network, battery, unread. Resting on a segment
  opens its window as an xdg_popup. The updates count
  shows while updates wait (`updates.enableCheck`), Claude while `claude.enable` and
  `claude.bridge.enable` are on, AirPods while they are connected through librepods.
  - **The window list** (`panels/windows/`, off by default: `windowList.enable`, Settings › bar) takes
    the place of the focused window's title: an icon for each app, a line under it for each of its
    windows (four at most, hollow while minimised, red when the app wants attention), and the title
    beside the app in use (`windowList.title`). Pinned apps (`windowList.pinned`, desktop entry ids)
    stay in the list, dimmed, while they are not open. `windowList.from` is `all` or `workspace`.
    Windows with the rule `skip_taskbar` are left out.
  - Click: the app's last window, again for the next one; on a pinned app that is not open, start it.
    Middle click closes a window, scrolling goes through them, a right click has the app's own
    actions (scrolled when the screen has no room for all), its pin and "close all". Resting on it lists its windows with their workspaces.
  - When there is no room the title is cut first, then pins that are not open go, then apps, into
    `+N` before the clock.
  - hecate doesn't send icons. A window's app id finds its desktop entry (its id, `StartupWMClass`,
    the last part of the id, the program), and the icon comes from `hicolor` or `pixmaps`, pressed
    into the shell's colours unless `tray.monochromeIcons` is off.
- **osd** (`osdVolume`): volume, mic, brightness and layout changes, bottom centre of the
  focused output.
- **notify** (`notify`): notification popups, top right unless `notifications.corner` says
  otherwise. Critical and permission requests stay until answered. A popup whose app takes a
  reply has a reply line (click it, or Mod+Y): it has the keyboard only while it is open, and
  never while the screen is locked.
- **launcher** (`launcher`): the launcher (Mod+A): tarot cards on the veil, the chosen one large.
  - With nothing typed the five apps opened last lie there (their ids are kept in
    `launcher-recent.json` in the shell's state directory). A search deals the best match in the
    middle and the others left and right of it; cards that don't fit wait in a deck at the side.
  - Every app of hecate's own has the keyword `hecate`, so searching for it lists them all. Lens, Reliquary, Orrery
    (Settings › displays), Ley (network and Bluetooth) and Settings have entries too (`crates/hecate-shell/data/`).
    Files and the web search are a line under the cards.
  - `←` and `→` (and the wheel) go along the cards, Tab to the line and back. `↓` on an app deals its
    desktop entry's actions beside it and `↑` puts them away; typing an action's name finds it. Enter or a
    click opens. Ctrl+arrows, Home and End move the caret.
  - The small cards along the foot are the prefixes: `>` run, `=` calculate, `v` clipboard, `:` emoji,
    `tr` translate, `/` files, `?` ask (while that is on). Pressing one keeps what is typed, and
    pressing it again leaves the mode, as Backspace in the empty field does.
  - The clipboard (`v `) has the pins left of the newest copy and the older ones right of it. Enter copies
    the entry back, and pastes it too only with `clipboard.paste`; 1 to 9 pick, Ctrl+P pins, Delete forgets.
  - Icons come from the desktop entry and the icon theme, dithered to the haiiro palette at 32 pixels; hecate's
    own apps have their own pixels, and an app without an icon gets a picture of its kind.
  - Small screens and larger text get smaller and fewer cards. In gamepad mode it is a list.
- **reliquary** (`reliquary`, IPC `clipboard`): the clipboard history (Mod+V): search, pinned
  entries first, thumbnails of pictures, the whole entry on Tab, "what it never keeps" on F1.
  It shows nothing while the screen is locked, and the service behind it keeps nothing then.
  Settings: `clipboard.max` (200), `clipboard.days` (7), `clipboard.ignore` (app ids whose
  copies are skipped), `clipboard.paste` (false), `clipboard.keep` (true; off keeps nothing new),
  `clipboard.skipSecrets` (true) and `clipboard.forgetOnLock` (false; pinned entries stay).
- **lens** (`lens`, IPC `lens`): everything the capture path does, in three windows. `lens open`
  (or `toggle`) shows them; `lens capturing` opens on the second, which a right click on the bar's
  marks calls. **record**: a screen (with its live picture), a window (picked from a list) or a region
  (the region tool takes over), what you hear, the microphone and the replay buffer (the same
  keys as Settings › recording), record, pause and "save the last 30 s". **who is looking**:
  every live capture: hecate's capture sessions and Crossroads' portal casts (what the bar's square dots
  count) and what the shell itself records (your recording, the replay buffer), each with a
  stop and "stop all". **library**: the newest 60 of `rec-*`, `clip-*` and `screenshot-*` in the
  recordings, clips and screenshots folders, with thumbnails (a video's frame needs
  `ffmpegthumbnailer`), the length from an MP4's header, open (`hecate-scry` when installed,
  else `xdg-open`), show in the file manager, copy, move to the trash (`gio trash`), a filter.
  Keys: Tab moves between the windows, `h j k l` or the arrows within one, and what acts waits
  500 ms after it opens (a key held down since before, or repeating, never acts). It shows
  nothing, runs no previews and answers no IPC while the screen is locked, and keeps no list of
  files after it closes. No pad layout.
- **keys** (`keys`, IPC `keys`): the cheat sheet (Mod+F1): every bind by family, the ones that
  don't work left out. Typing searches, Tab finds a bind by pressing its keys, Enter opens
  Settings › keybinds. It also shows a note while another program reads the keyboard through
  hecate's `chord` request. A new action needs a line in `panels/keys/names.rs` (a test says so).
- **wisp** (`wisp`, IPC `wisp`): Wisp's Game Mode overlay (the process monitor's compact view).
  `wisp toggle` puts it in a corner of the focused output: CPU and GPU load and temperature,
  RAM and VRAM, the focused window's frame rate (the compositor counts commits on demand,
  `gaming` in IPC) and the busiest apps (a unit is one app). Click-through, no keyboard, off by
  default. The one you use is a page of the pad menu (`wisp` in `gamepad.menu`, the
  `padWisp` shortcut, or `gamepad.binds` action `wisp`): up/down pick an app, X held ends it
  (asks first; what ends the desktop asks twice), Y changes its priority, LB/RB move the
  corner, B goes back to the game with the overlay at rest. Settings: `~/.config/hecate-wisp/
  config.toml` (`[overlay] corner`, `processes`), shared with the `hecate-wisp` app.
- **devices** (`devices`, IPC `devices`): removable drives. A toast when one is mounted
  ("open", "eject") or fails; the list (`devices open`) with open, eject, unlock and "never
  auto-mount" (`mounts.never`, drive UUIDs); the passphrase dialog for an encrypted drive,
  with a "remember in the keyring" switch. Needs `services.udisks2`. Nothing mounts, and
  nothing is asked, while the screen is locked.
- **session** (`session`): the session menu (log out, reboot, shut down, firmware settings), under
  your picture and name from Settings › you.
- **polkit** (`polkit`): the polkit agent's dialog. While it is on, the native agent is the
  session's agent.
- **share** (portal kind `screencast`): the screen sharing picker for Crossroads' ScreenCast
  portal, with live previews through Lens (`hecate-lens`), several sources when the app takes
  several, the pointer and "remember" switches.
- **region** (`region`): the region selector: screenshot, OCR, search, ask, record, translate,
  pick. The screen captures go to `$XDG_RUNTIME_DIR/hecate-shell/capture` (0700) and are
  removed once used. Search opens a page in the browser that sends the region straight to
  Google Lens; the page is removed after a minute. Without a file host in between, other engines
  can't fetch the picture, so `search.imageSearch.imageSearchEngineBaseUrl` has no effect, and
  a notification says so when it is set. A region of more than 4 million pixels is shrunk first, because
  Lens refuses pictures over about 20 MB.
- **settings** (`settings`): the dashboard (Mod+Esc) and its pages. `settings open <page>` (or
  `settings page <page>`) opens it on one page. The page list has four groups (shell, system,
  input, hecate), and only the group of the page you are on is open. Ley is two of the pages:
  Settings › network (`network` opens wi-fi; then ethernet, vpn with Tailscale, saved connections
  and their editor) and Settings › bluetooth, on the network, Tailscale, Bluetooth and audio
  services. Settings › accessibility shows the live screen zoom, so its two zoom rows follow the
  zoom's keys (`Mod+Alt+8` and friends, see [keybinds.md](keybinds.md#screen-zoom)). The
  "Network" and "Bluetooth" launcher entries open them. Settings › sound (also the bar's volume and
  the quick settings' mixer button) has the outputs and inputs with their volume, default, card
  profile, speaker test and microphone level, the volume and output of every app, and the rules:
  how far a volume key goes, louder than 100 %, the hearing protection. Settings › default apps
  picks the app for links, mail, folders, archives, text, documents, pictures, video and music;
  the picks go to `~/.config/hecate-mimeapps.list`, the file Satchel and Crossroads use, and only
  where they differ from the `mimeapps.list` files under it (text is always written). Settings ›
  startup apps lists what starts at login as XDG autostart entries, each on or off, and adds
  installed apps as a link to their desktop file, so they follow updates; it writes only
  `~/.config/autostart`, never over a Home Manager link, and a change applies at the next login.
  "reopen at login" on the same page (`startupApps.reopen`, off by default) starts the
  apps that had a window when the last session ended, once, right after login; hecate puts their
  windows back (see [ipc.md](ipc.md#the-last-session)). It leaves out apps that start at login
  anyway, apps with a window already, games, and apps without a desktop entry. With the pad, every page walks with the
  d-pad and A/B; on Ley's pages Menu lists every action and a text field opens the pad's
  on-screen keyboard.
  Settings › power has the power profile, what the power button and the lid do, dimming before
  the lock or the screens turning off, and the battery's charge limit; the lid and the limit
  only show on a machine that has them.
- **osk** (`osk`): the pad's dual-stick on-screen keyboard for other programs, typing into the
  focused window through `zwp_virtual_keyboard_v1` (its own keymap, so the layout doesn't
  matter). The pad chord `keyboard` (View+Menu+X) or `osk toggle` opens it; View closes it,
  Menu sends Enter and closes it. It never takes the keyboard focus. `osk terminal` opens the one
  for a terminal: a fourth layer, `ctl`, with esc, tab, ctrl and a letter and the arrows, and Menu
  leaves it open.
- **quick** (`quickPanel`, `sidebarRight`): the quick panel (Mod+N): toggles, sliders,
  notifications, calendar, to-do and timer.
- **media** (`mediaControls`): the media panel (Mod+M). Its visualiser (and the bar's media
  hover's) runs `cava` only while that window is open on a playing player, with motion on and
  Game Mode off; cava stops writing after a second of silence.
- **eq** (`equalizer`): the equalizer, driving EasyEffects through `scripts/eq/equalizer.sh`.
  Auto mode keeps running while its window is closed.
- **updater** (`cakeosUpdater`): what is new upstream, then apply through `update-cakeos` (on
  Arch, how many packages wait). Flatpak apps and device firmware are listed where `flatpak` and
  `fwupdmgr` are installed, each updated on its own. An app that asks for more than it had, or
  has been replaced by another, is asked about in its own window before anything starts, as is
  firmware; the yes wakes half a second after the window is drawn and only once all of it has
  been on screen (`y` or `j` scrolls on). Refs held back with `flatpak mask` are left out.
- **restart** (`restart`): asks to restart after an update was installed for the next start;
  `hecate-shell msg restart ask` opens it (`hecate-steam` does, after an update from Steam's
  settings). It comes up over a fullscreen window, takes the pads while it is there (but
  Steam may read one through its hidraw node, which can't be taken) and closes the shell menu. A
  held for a second, `y` or Enter restarts; B, `n` or Esc is later. The pad answers half a second
  after it is drawn, a key or a click once nobody has typed for a second, so the line somebody was writing is
  no answer. Apps that keep the session, and a game running in Steam, are asked about first. Under
  the lock it waits for the unlock.
- **widgets** (`background`): the desktop layer: the wallpaper, and the desktop widgets (free
  or in windows), the iCloud Photos widget among them.
- **wallpapers** (`wallpapers`): the wallpaper selector (`wallpaperSelector`, one folder,
  `<pictures>/Wallpapers`), the `wallpapers` target, and the iCloud Photos album as a
  wallpaper (`icloudPhotos`).
- **screenTranslator** (`screenTranslator`): the screen translator. It reads the screen with
  `hecate-ocr` (PaddleOCR's PP-OCRv6 models on ONNX Runtime, about half a second a 1080p
  screen) and translates each paragraph with `trans` (translate-shell), drawn over the text.
  One model reads Chinese, Japanese, Latin scripts and Greek; lines it can't read are read
  again with the Korean, Cyrillic, Arabic, Thai and Devanagari models. A source language set
  to one of those scripts tries its model first. The region tool's OCR and Translate use the
  same tool.
- **appleCards**: the Claude cards for the calendar and music (an event to add, the notes of the
  next event, a queue to play in Cider). Every action waits for a press.
- **claude sessions** (`claudeSessions`), **ask** (`claudeAsk`), **fail toast**
  (`claudeFailToast`): Claude's session list with permission toasts, the ask panel, and the
  failure toast. Services in `services/claude/`.
- **lock** (`lock`): the lock screen. See below.
- **idle** (`idle`): acts on the idle service's flags (lock, screens off, sleep, and screens off
  while locked) and feeds the service the session lock, running captures and a game holding a
  pad. See "Idle and lock rules" below.
- **greeter**: the login screen, `hecate-shell greeter` only. See below.
- **altTab** (`altTab`): no surfaces. Alt+Tab is hecate's own switcher, next to the overview.
  The name only keeps the old binds quiet.
- **mpris**, **brightness**, **audio**: services that answer their old targets with no surfaces.
- **apple**: the `airpods`, `icloudDrive` and `cider` targets, with no surfaces.
- **greeterSync**: runs `hecate-greetd sync --json` at start and 2 s after a change to what it
  reads (`illogical-impulse/config.json`, `~/.face`, hecate's `config.toml` and `shell.toml`),
  so the login screen shows this user's monitor layout, keyboard, input, cursor and avatar.
  The shell writes nothing itself: `hecate-greetd` reads the shell's `greeter.share`,
  `greeter.displays`, `greeter.input`, `greeter.screenOff` and `greeter.listUsers` and decides
  what to copy. Without `hecate-greetd` on
  PATH it does nothing (`$HECATE_GREETD_BIN` overrides the command).

## Services

Under `services/`: `audio` (PipeWire through `pactl`), `bluetooth` (BlueZ), `network`
(NetworkManager over D-Bus), `upower`, `login` (logind), `brightness`, `idle`
(ext-idle-notify and inhibitors), `mpris`, `notifications` (the freedesktop server), `notify`
(sending), `polkit` (the agent), `tray` (StatusNotifier), `apple` (AirPods, iCloud Drive,
Cider and its library, iCloud Photos, the calendars and their contacts through
`scripts/apple/dav.py`), `claude` (the hook bridge, the ask runner, the usage meter; the
bridge's Python stays Python), `images` (thumbnails, region detection, text colour, in Rust with
the `image` crate), `wallpapers` (the wallpaper folder, its sort modes and custom order),
`greeter_sync` (`hecate-greetd sync`), `updates` (the updates the bar counts: `update-cakeos
check` on CakeOS, `checkupdates` on Arch), `recorder` (runs Memento, see below), `privacy` (who
uses the microphone and the camera, see below),
`sounds` (the shell's own sounds by their names in the freedesktop theme, at `sound.own`),
`health` (the notices below), `sunset` (the night light's hours).
`hub.rs` runs them all; `dbus.rs` and `value.rs` are shared helpers; `testing/` is one private
D-Bus daemon for the test binary.

What the audio service keeps itself, in `audio.json` in the state directory: the output each app
was sent to, and the names of devices seen. When an output that apps were sent to comes back, it
sends them there again (PipeWire leaves them on the output they moved to). The default is
WirePlumber's to keep. The shell's own streams (meters, the speaker test, sounds) carry the
property `hecate.shell`, and the service leaves them out of its lists.

### Notices and the night light's hours

`services/health` tells of four things through the notification service, each behind its own key
in `health` (all on; Settings › general › notices):

| key | sent as | when |
| --- | --- | --- |
| `disk` | `storage` | a local disk has less than a tenth free, or less than 5 GiB; looked at every ten minutes, said again only after it had twice that |
| `drives` | `storage` | udisks2 reads a failing SMART state (needs `services.udisks2`) |
| `crashes` | `crashes` | systemd-coredump puts a new file of yours in `/var/lib/systemd/coredump`; the notice holds the program's name only |
| `portal` | `network` | NetworkManager finds a sign-in page (its connectivity check has to be on). A click on the notice opens the check's address in your browser; nothing opens by itself |

A fifth has no switch: once, as the shell starts, the service asks hecate whether a config file was
left out (`config_error`, [ipc.md](ipc.md)) and says so as `hecate`, without the error itself, since
that can hold a command line and notifications may show on the lock screen.

`services/sunset` gives the night light its hours. With `sunset.follow` (off by default) and the
night light automatic, they are sunset and sunrise where `bar.weather.city` is, while
`bar.weather.enable` is on: the city goes to the weather service once and its place is kept in the
state directory (`quickshell/user/sunset.json`). Otherwise they are `light.night.from` and `.to`.
The night light is looked at at those two moments, when the clock is set and on a new time zone,
not every minute.

### Notifications

The shell keeps `org.freedesktop.Notifications` for as long as the service runs, so another daemon
(mako, dunst) can't replace it: switch `notify` off first. One that was there before the shell keeps
the name, and the shell takes over when it ends. The history holds the newest 500; what is on screen
or waits for an answer is never dropped.

With a gamepad, a tap of A never answers a permission request in the list. On a session's request it
looks; A held for a second allows it through the session service, never through the notification, and
only when the card shows the whole command. On another app's question A held gives its first answer.

`services/notifications` keeps the list, `rules.rs` decides. Settings › notifications writes the
`notifications` section of the shell's config:

- `popups`, `sound.enable`, `sound.name`: the rule for any app. `apps.<name in small letters>`
  holds what differs for one: `popups`, `sound`, `soundName`, `lock`, `through` (comes through
  do not disturb), `reply`, `muted` (until then in milliseconds, 0 for good). A muted app's
  notifications still sit in the quick panel, without a popup, a sound or an unread mark.
- `quiet.enable`, `quiet.from`, `quiet.to`, `quiet.days` (1 is Monday, the day it starts on): do
  not disturb by the clock. The switch in the quick panel is the same do not disturb; turned by
  hand it holds until the clock's next change. `through.urgent`, `through.alarms` and
  `through.calls` say what comes through, `held` whether the rest waits in the quick panel
  (`wait`) or pops up when the quiet ends (`after`).
- `silentInFullscreen`, `silentWhileShared`: no popups over a window that fills the focused
  screen, or while the screen is shared or recorded.
- `lock.notifications`: `none`, `count`, `app` (who and how many, the default) or `all`. An app's
  `lock` can show less than that, never more.

A notification that only updates its progress never counts as unread again. Replies follow KDE's
`inline-reply`: an action of that name and the `NotificationReplied` signal, sent to the app that
asked and to no one else. A notification with buttons, or with a reply being typed, can only be replaced
by the program that sent it: `notify-send -A … -r <id>` run again brings a second one.

## Terminal: Seance

Seance is hecate's own terminal, `hecate-seance`. It is the
default terminal: Mod+Return, "open a terminal here", terminal programs in the launcher and, on CakeOS,
xdg-terminal-exec open it. `$TERMINAL`, hecate's `general.terminal` and the shell's `apps.terminal` name
another one.

Its settings are in Settings › terminal, which writes `~/.config/hecate-seance/config.toml`. The same
keys can be set from Nix with `programs.hecate.seance.settings` (written to `defaults.toml`; the
config file wins over it). The full key list, with its values and defaults, is in
[config.md](config.md#seances-own-settings). Defaults: the margin command marks are on, and the status line shows only when a mode or a question
needs it (`status_line = "needed"`).

### Suggestions

In nushell inside Seance, a list of what fits opens under the word being typed, in place of nushell's own
menu. Tab takes a row, Down moves into the list and Escape closes it. Enter takes the row only once you
moved in the list; before that it runs the line as typed. Ctrl+Space opens the list, and in an open list
shows or folds the details beside it. Other terminals, SSH and a shell started inside the shell keep
nushell's menu, and bash, zsh and fish keep their own completion.

Settings › terminal chooses when the list opens (as you type, only when asked, or never), whether the
details are open at first, and what Enter does. "never" is for new tabs: a tab that is already open acts
as with "when asked" (see [config.md](config.md#seances-own-settings)).

Seance sends a desktop notice only for a tab nobody is looking at, and at most one per tab and kind,
at most one every two seconds. There are three kinds:

- a command that ran for `toast_after` seconds (10 by default) or more, when `toast` is on;
- a command tab that stays open after its program ended, with the same time rule;
- a program's own notification, when `notifications = "away"` (the default; `"never"` turns it off).

"show" in the notice brings the tab to the front.

Seance asks before a program reads the clipboard (`read_clipboard = "ask"`), and a multi-line paste
asks first when its lines would run (`paste_lines = "run"`).

## Document viewer: Lectern

Lectern, `hecate-lectern`, is the PDF viewer. It opens PDF files and nothing else. On CakeOS it is
the default for PDF, and Okular opens the other documents (see [apps.md](apps.md)).

## Off by default

These are features that exist but do not run until you turn them on:

- **Window list in the bar**: `window_list.enable`, default `false`.
- **Reopen apps at login**: Settings › startup, `startupApps.reopen`, default `false`. It is a setting only;
  there is no logout prompt.
- **Notification sounds**: `notifications.sound.enable`, default `false`. Settings › notifications sets it; an app's own rule can turn it on or off for that app.
- **fcitx5 input method**: `cakeos.inputMethod.fcitx5.enable`, off in CakeOS and not asked by the installer.

## Scripts

The shell runs a few scripts from `crates/hecate-shell/scripts/`: the Claude hook and bridge
(`claude/`), the calendars (`apple/dav.py`) and the iCloud Drive sign-in, the keyring unlock,
and the equalizer backend. They are looked up in `$HECATE_SHELL_SCRIPTS`, then the
directory the Nix build baked in (the package links the same one as
`share/hecate-shell/scripts`), then the checkout the binary was built from. The package's
`passthru.scripts` is that directory, for other modules that need a script (cakeos's Claude hook
takes `hook.py` from it).

## Recording

`services/recorder/` runs Memento (`crates/hecate-memento`, `hecate-memento` on PATH or
`$HECATE_MEMENTO`): one process per recording and one for the replay buffer, each started with
its options as arguments, told `stop`, `pause`, `resume` or `save` on stdin, and answering with
one JSON event a line (`started`, `paused`, `resumed`, `buffered`, `saved`, `stopped`, `error`;
`hecate-memento-model` is the contract). Frames come from Lens, sound straight from PipeWire
(the default output's monitor, the default input); GStreamer encodes with VA-API and falls
back to x264 on the CPU. Stopped, nothing of it runs.

- The record key (`regionRecord`, the pad chord, the pad menu's "record a clip") stops a
  recording, else saves a clip when the replay buffer is on, else starts one (the region
  selector from the keyboard, the focused screen from the pad).
- IPC `recorder`: `status` (JSON), `toggle`, `start`, `stop`, `pause`, `save`; shortcuts
  `recorderToggle`, `recorderPause`, `recorderSave`. Lens (`lens open`) is its panel; `region
  recordRegion` starts the region tool for a recording whatever the record key would do.
- The bar shows a running recording among the marks of what senses you (red dot and time; click
  stops, right-click pauses), and an armed replay buffer right of the clock (click saves). Toasts carry "Open" and "Show in folder".
- Settings › recording: folders, container, codec, quality, frame rate, pointer, sound, the
  replay buffer's length and the memory it would take.
- A recording holds idle off like any capture (S3's rule); the replay buffer does not.

## Microphone and camera marks

`services/privacy/` knows which programs use the microphone or a camera, and `panels/bar/senses.rs`
draws them next to who sees the screen. No setting hides them.

- **PipeWire's graph** (`pipewire.rs`, `graph.rs`): every stream that listens to a source or watches
  a camera, on a thread that sleeps until the graph changes. Recording the speakers' sound is not the
  microphone. A filter (noise suppression, a virtual source) gives way to the program behind it.
- **Devices opened past PipeWire** (`devices.rs`): V4L2 cameras and ALSA capture devices. inotify tells
  when one is opened or closed, and only then is `/proc` searched for who has it. It counts once the
  picture or the sound runs, or after a second (programs open cameras to list them). A program of
  another user is not seen.
- Left out: PipeWire, WirePlumber and the PulseAudio server (`names::DAEMONS`, by an executable that
  isn't the user's own file), which hold the devices for the programs listed, and the shell's own
  level meter, known by its process and not by what it says. Nothing else is.
- **In the bar**: one entry a program, its marks side by side; more than two programs are counted. An
  outline is a program on a muted microphone. The hover window says who, with what and since when, and
  has one button for each: `mute` (the microphone, for every program), `stop` (the stream), or `quit`
  (pressed twice) for a program that has the device itself, which nothing else ends.
- **With the bar out of sight** (closed, or behind a fullscreen window) the marks sit in the screen's
  corner, on a layer of their own that clicks go through and captures leave out
  (`hecate-shell:senses`). A muted microphone or your own recording alone doesn't bring them up.
- **On the lock screen** they stay in the corner. A click or Alt+M mutes; nothing there unmutes.

## Settings › privacy

`panels/settings/privacy.rs`. "In use now" is the senses window's list with the same buttons.
`m` and `s` act on the line under the cursor, or on an app on that app's own line, and on nothing
else. Enter does what a line offers, which is all a pad has.

The apps are put together from the portal's permission store
(`org.freedesktop.impl.portal.PermissionStore`, the tables in `privacy/grants.rs`), Crossroads'
remembered shares (`moe.haiiro.hecate.ScreenCasts1.Remembered`) and its shortcuts
(`Shortcuts1.List`), and who senses something right now. The store is the truth: "forget" deletes
the entry there (and the token in Crossroads), then reads it all again and says so if the entry
is still held. A remembered share is one entry in `screencast` or `remote-desktop` whose data is
Crossroads' `("hecate", 1, token)`. Every forget asks first, and a held key doesn't answer.
Documents an app was handed through the file chooser are not listed.

The clipboard rows are the `clipboard` settings above. The recent files are
`~/.local/share/recently-used.xbel`; "remember" writes GTK's
`org.gnome.desktop.privacy remember-recent-files` through `dconf` and KDE's
`[RecentDocuments] UseRecent` in `kdeglobals` (through your own links; where they end in the Nix
store it is left alone and the page says so), "keep them for" writes `recent-files-max-age`, which
KDE has no like of.

## Lock screen

`panels/lock/`:

- **Surfaces**: ext-session-lock, one lock surface per output. The core keeps the session
  locked until the lock panel lets go, and the panel does so only on the authenticator's
  success. No IPC call, shortcut, config change or Escape unlocks it.
- **Authentication**: `auth.rs` is the state machine and a backend trait. It knows nothing
  about the UI or PAM. `pam.rs` runs each PAM conversation in a helper process
  (`hecate-shell pam-helper <service> <user>`), with framed pipes, a non-dumpable helper and
  its own libpam FFI. The password service is `$HECATE_SHELL_PAM_SERVICE`, else
  `hecate-shell` when it exists, else `login`.
- **Fingerprint**: a second PAM conversation through fprintd, five tries.
- **Keys**: `view::KeyTrap` takes every key on a lock surface, so the field needs no focus.
  While the session is locked, only the lock panel hears the keyboard.
- **Who**: the picture from `~/.face` and the name from `profile.displayName`.
- **Caps lock**: hecate says when it is on (`CapsLockChanged`), and a line under the password
  warns.
- **Touch**: a finger on the password opens the two-stick keyboard (the kit's
  `pad::keyboard::touch_view`). A mouse click there does nothing.
- **Pad** (`entry.rs`): the first press shows the pad's layout, the D-pad walks the screen, A on
  the password opens the keyboard and Menu submits. The presses come from
  `gamepad::lock_events`, a stream only `panels/lock` may listen to and that carries nothing
  while anything but the lock blocks the pad. No other panel, the shell menu or Steam hears it.
- **Questions**: whatever else PAM asks replaces the password line (`words.rs`). Esc ends the
  conversation. The lock runs as the user and never asks for a new password when the old one
  has expired; the login screen does.
- **Layout** (`arrange.rs`): the parts are measured, and on a small screen or with larger text
  the clock shrinks, then goes, before anything covers the login window.
- **Sleep**: a delay inhibitor locks before suspend, and logind's `Lock` signal locks.
  `Unlock` is ignored on purpose. The inhibitor is let go only while a sleep waits on it.
  The shell's own ways to sleep go through `sleep::suspend`, which locks and waits for hecate
  to confirm it, and stays awake if the lock never comes.
- **Restart**: a file in `$XDG_RUNTIME_DIR/hecate-shell/locked` says the session is locked. A shell
  started while it exists locks again at once, so a crash never unlocks.
- **Power**: reboot and shutdown arm first and then need the password.
- **Secrets**: `secret.rs` zeroizes typed text on drop, and its Debug output is redacted.

## Idle and lock rules

The rules of the portal plan's part 3, in `services/idle/` and `panels/lock/{idle,sleep}.rs`.

- **Activity**: keyboard, pointer, touch and tablet (hecate), and pad input: the gamepad
  service calls hecate's `notify_activity` at most once a second for any button and any axis
  past the dead zone, also while locked (it wakes the screens; the pad stays blocked).
- **What holds idle off** (`holds.rs`): Wayland idle inhibitors, hecate's fullscreen rule and
  keep-awake hold lock, screens off and sleep (hecate applies them). The service adds:
  `org.freedesktop.ScreenSaver.Inhibit`, a logind inhibitor on `idle` (logind's
  `BlockInhibited`, read every 5 s) and a game holding a pad, which hold all three; Game Mode
  and a running capture of another app, which hold lock and screens off but not sleep. A held
  time counts again from the moment the hold ends. Game Mode is only what the quick panel or
  `gameMode` turned on (kept in `$XDG_RUNTIME_DIR/hecate-shell/game-mode` for a shell restart);
  animations turned off in the config don't count.
- **`org.freedesktop.ScreenSaver`** (`/org/freedesktop/ScreenSaver` and `/ScreenSaver`) and
  **`org.gnome.Mutter.IdleMonitor`** (`GetIdletime`) are the idle service's (`screensaver.rs`):
  Steam, SDL games and browsers call them. Only the caller that took a cookie can give it
  back, and its cookies go when it leaves the bus. `SimulateUserActivity` is ignored while
  locked.
- **Lock before sleep**: always, unless `hyprland.idle.lock` is 0 and `lock.beforeSleep` is
  false.
- **While locked**: the screens turn off after `hyprland.idle.lockedScreenOff` seconds (default
  30) without input, through an input-idle notification, so a video or game behind the lock
  doesn't keep them on. A running capture does.
- **Dimming** (`dim.rs`): the screens dim `power.dim` seconds (default 10, 0 = never) before the
  lock or the screens turning off, whichever comes first, and any input takes it back. It is an
  overlay surface on every output, on a connection of its own that lives only while it shows.
  What holds idle off holds it off too.
- **Power button and lid** (`services/login/buttons.rs`): logind handles both (`power.button`
  and `power.lid` are `system`) until Settings › power says otherwise. Then the shell takes a
  block inhibitor on that one switch (`handle-power-key`, `handle-lid-switch`), which ends with
  the shell, so logind has them back if it dies. The button comes from the shell profile's
  `XF86PowerOff` bind (`signal = "power-button"`); without that bind logind keeps the button. On
  the lock screen the button can sleep, but it opens no menu. A closed lid is left alone while
  another monitor is connected, and locks once the last one is unplugged.
- **Session menu**: log out, reboot, shut down and firmware settings ask Crossroads'
  `QueryEnd` first and list the apps keeping the session ("Zen is keeping the session:
  Download in progress"); sleep and hibernate list the apps that asked not to sleep.

## Greeter mode

`hecate-shell greeter` runs the `greeter` panel alone, on its own socket
(`hecate-shell-greeter.sock`). It is hecate-greetd's login screen:

- hecate-greetd's supervisor (`hecate-greetd ui`) starts it inside the greeter's hecate and
  holds greetd's socket. The two talk over a socket pair: JSON lines, the screen's end is fd 3
  (`HECATE_GREETD_FD=3`). `link.rs` has the messages.
- The screen is the lock screen's view with the greeter's parts: users and sessions as chips
  (Tab and Ctrl+S cycle them), no media and no notifications. Power buttons need no password.
- "other…", the last chip, takes a typed name. With `greeter.listUsers` off, every login starts
  there. The screen never says whether a typed name exists.
- An expired password is changed here, when greetd can (hecate-greetd's module patches 0.10.3):
  the screen asks for the new one twice. Esc, or two that differ, opens no session.
- The accessibility list (`access.rs`), bottom left, by Tab, click or tap. The supervisor
  carries it out and keeps it.
- The screens turn off after `greeter.screenOff` seconds (default 300, 0 never). The key, touch
  or press that wakes them does nothing else, and a typed name is gone.
- Enter opens a conversation for the selected user. Greetd's prompts and errors come back
  through the supervisor. A wrong password is shown as a failure.
- Surfaces are the session lock, so the blobs show behind the screen. If hecate refuses the
  lock, and always under `hecate-greetd preview` (inside a session) or without hecate-greetd
  (nobody could log in on it), it is one overlay layer surface on the focused output instead.
- The greeter needs no crash flag and no sleep handling. Those belong to the lock.

The supervisor, the greetd protocol and the package are in the hecate-greetd repository.

## The kit (`crates/haiiro-iced`)

An iced 0.14 component kit for the haiiro look, the iced counterpart of the gpui kit in the
Attic appliance. The parts are listed in its [README](../crates/haiiro-iced/README.md): tokens,
text, frame, buttons and chips, choice and input widgets, sliders, tables, lists, overlays
(modal, toasts, tooltips), the bar and shell pieces, pixel art, free widgets, the blob
background, and `pixelate` (the staggered 16, 8, 4 and 2px cell transition).

Known limits, and the rules they bring:

- Within one layer, images draw after quads. A part that paints an image under shapes needs
  `Deco::layered()`.
- No group opacity: a disabled box dims its own inks.
- Focus rings show for keyboard focus only (set by Tab).
- Fonts come from `$HAIIRO_FONTS_DIR` (set at build time from `haiiro-fonts`), then
  `$XDG_DATA_DIRS/fonts`, then the repository's font folder for development.

## Running and testing

The shell needs a hecate session: it uses hecate's layer-shell, session-lock and event-stream
support. In a development checkout:

```sh
nix develop -c cargo run -p hecate-shell                 # run it in a hecate session
HECATE_SHELL_PANELS=bar,osd,notify nix develop -c cargo run -p hecate-shell
HECATE_SHELL_CONFIG=/tmp/shell.json nix develop -c cargo run -p hecate-shell
```

Tests and checks:

```sh
nix develop -c cargo test -p hecate-shell                 # unit and headless tests
nix develop -c cargo test -p haiiro-iced                  # the kit
nix develop -c cargo clippy --workspace --all-targets -- --deny warnings -A dead_code
nix develop -c cargo fmt --check
nix flake check --no-build                                # clippy, fmt and the test derivation
```

- The real PAM test is opt-in: `HECATE_TEST_PAM='<hecate-shell binary>;<service>;<user>;<right
  password>;<wrong password>'`. Use a throwaway user, never a real credential.
- The render tests use software EGL (set in the test derivation).
- `crates/haiiro-iced/harness/` runs the gallery headless: `shot.sh` starts cage on pixman with
  lavapipe, grabs each page with grim and counts the frames drawn while idle, which must be 0.
- `nix/tests/vm-native-shell.nix` (the check `vm-native-shell`) boots a headless hecate with
  the packaged shell in a VM, as alice, and drives every panel: each is opened, typed into
  where it takes text, checked to be mapped and drawn, and screenshotted. It ends by checking
  the shell's journal for panics and errors. Under TCG it takes about two hours: build
  `.#checks.x86_64-linux.vm-native-shell.driver` and run
  `result/bin/nixos-test-driver --output_directory <dir>`. `HECATE_E2E_STEPS=bar,lock,...`
  runs only some steps.

Session-lock, fprintd and logind paths need a real session to test. Unit tests use fakes.

## Home Manager

Under `wayland.windowManager.hecate.shell` (`nix/hm-module.nix`):

- `enable`: the shell. Installs the package, the fonts, and the theming below.
- `package`, `finalPackage`: the shell package, and the one installed with `extraPackages` on
  its PATH.
- The shell runs as the user service `hecate-shell` on `hecate-session.target`. The old
  `native.enable` option is removed.
- `keybinds`: adds the shell's keybind profile (`nix/shell-binds.nix`) to hecate's config, as
  `shell_binds`. Every bind goes through `hecate-shell msg`.
- `layerRules`: the shell's layer rules (blur behind panels, per-panel slides). See
  `nix/shell-layer-rules.nix`.
- `blobs.resume`: the blob background until the shell switches to wallpaper mode.
- `theming.compositor`: hecate's haiiro frame and splash settings.
- `theming.apps`, `theming.qt`, `theming.folderIcons`: haiiro templates for kitty, foot, GTK
  and Qt, Papirus folders. Fixed colours, not taken from the wallpaper.
- `dotfiles`: which of the shared dotfiles to install (`fuzzel`, `fish`; `fuzzel` by default).

## Not done yet

- Gamepad mode is planned, not built. It is a separate part of the plan.
