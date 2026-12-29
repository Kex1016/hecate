# IPC

Wayland protocols stay the primary interface; anything a protocol covers
(toplevel list, workspaces, outputs config, idle, lock) is done through
the protocol. The socket covers the rest: scripting, shell integration
(the bundled shell talks to it through the typed `hecate-ipc` crate, see
[shell.md](shell.md)) and debugging.

## Transport

- Unix stream socket at `$XDG_RUNTIME_DIR/hecate.$WAYLAND_DISPLAY.$PID.sock`,
  exported as `$HECATE_SOCKET` to children and the systemd/dbus activation
  environment.
- Newline-delimited JSON. One request per line, one reply per line.
  Same model as niri's IPC, which shells already know how to talk to.
- **niri-shaped payloads** for `windows`, `workspaces`, `outputs` and the
  event stream: same field names (`id`, `app_id`, `title`, `workspace_id`,
  `is_focused`, `is_active`, `output`, `idx`, `name`, `logical {x, y,
  width, height, scale, transform}`, `current_mode`, `modes`,
  `layout.window_size`) wherever the concept exists in hecate, so a shell
  that already reads niri's payloads needs little to read hecate's.
  hecate-only fields are added alongside (`geometry`, `stacking`,
  `always_on_top`, `omnipresent`, `is_x11`, `skip_taskbar`). This is shape compatibility,
  not niri IPC emulation: different socket, different binary, no niri
  actions.
- Only the session user can connect (socket mode `0600`, peer cred check).
- Versioned: `{"version": 1}` in the handshake reply; additive changes only
  within a version.

## Requests

| request                   | reply                                        |
| ------------------------- | -------------------------------------------- |
| `"version"`               | compositor version, IPC version              |
| `{"action": <Action>}`    | ok / error. Same `Action` enum and syntax as binds |
| `"outputs"`               | name, make/model, mode, scale, transform, position, VRR, focused; a mirror has `"mirror": {"source", "scaling"}` and no `logical` (see [Mirroring](#mirroring)) |
| `"focused_output"`        | output or null                               |
| `"workspaces"`            | id, name, output (per_output mode), active, urgent, window ids |
| `"windows"`               | id, app_id, title, workspace id, output, geometry, state flags, is_x11, pid, `skip_taskbar` (its rule: a list of windows leaves it out), `border_tint` (see below) |
| `{"blobs": "status"}` / `{"blobs": {"enable": true}}` | the blob background: whether it is drawn, per output its cell size and blob count. `hecate msg blobs on\|off` sets the override (see [config.md](config.md#haiiro-look)) |
| `{"output_virtual": {"add": {"name": "stream", "width": 2560, "height": 1440, "refresh_mhz": 119880}}}` | add a virtual output (an output with no monitor, drawn on a clock at that rate, for streaming), or change the mode of an existing one: the new output, with a `virtual` object (`refresh_mhz`, `took_over`, `captured_ms_ago`, `age_ms`). Names are `[A-Za-z0-9_-]{1,64}` and not a name a monitor could get (`DP-3`, `HDMI-A-1`, `Virtual-1`: a DRM connector type, a dash and a number), sizes 320x200 to 7680x4320, 1 to 480 Hz. Refused when nested (winit), when `outputs.<name>.enable = false`, or when the name belongs to a connected output. A plain wlr-screencopy `copy` on a virtual output waits for the next tick and is answered then even if nothing changed (up to one frame of latency, even pacing); `copy_with_damage` and ext-image-copy-capture still wait for damage. `captured_ms_ago` counts from the last copy request or image-copy frame. Added while every monitor is powered off, it takes over all their windows (`took_over`), and the pointer stays on it; an absolute pointer from a uinput device (Sunshine's `… (Absolute)` mouse) moves on the virtual output that took over, else on the one captured last. Removing it puts every window back on its monitor, relative to where that monitor is now; windows whose monitor is gone wait on another one and go home when it is back, and with no output left at all they wait for the first one added. A monitor added while it holds the windows stays powered off, and virtual outputs move right to make room for it |
| `{"output_virtual": {"remove": {"name": "stream", "if_exists": true}}}` | remove it; an error `no virtual output NAME` unless `if_exists` |
| `{"output_virtual": "list"}` | the virtual outputs only, shaped like `outputs` |
| `"focused_window"`        | window or null                               |
| `"keyboard_layouts"`      | names, current index                         |
| `"layers"`                | layer-shell surfaces: namespace, layer, output, exclusive zone, keyboard mode |
| `"cursor_position"`       | x, y in global logical coords, output under the cursor |
| `"binds"`                 | the resolved bind list (for hotkey cheat sheets) |
| `"bind_layers"` / `{"bind_layers": {"without": "keybinds.toml"}}` | every bind of every layer, the ones a later layer wins over included, for a keybind editor: `mod_key`, `layers` (keyboard) and `mouse`, each bind with its `active`. With `without`, as the files on disk would have them without the include of that name |
| `"chord"`                 | reads the next key combination the person presses (below) |
| `"config"`                | effective config as JSON                     |
| `"config_error"`          | what is wrong with the config files when not all of them are in use: `{"config_error": "left out .../keybinds.toml: ..."}` for an include left out at the start, the error of a reload that failed, or `null` |
| `{"reload": {}}`          | ok / validation errors                       |
| `{"validate": {"path": ...}}` | validation errors without applying       |
| `{"set": {"path": "animations.enable", "value": false}}` | runtime override on top of the config, not persisted; validated against the schema |
| `{"get": {"path": "animations.enable"}}` | effective value (override or config) |
| `{"unset": {"path": ...}}` / `{"unset": "all"}` | drop overrides |
| `{"window": <selector>}`  | full details for one window, including matched rules |
| `{"rules": <selector>}`   | matching window rules in order + effective properties |
| `"tree"`                  | outputs → layers → workspaces → windows → popups, z-ordered |
| `{"pick": "window" \| "layer" \| "output" \| "point" \| "color"}` | enters pick mode (crosshair cursor, `Esc` cancels) and replies with what was clicked |
| `{"identify": {"ms": 1500}}` | flashes each window's border and draws id + app_id on top |
| `"clients"`               | connected clients: pid, executable, security context, bound globals |
| `"protocols"`             | advertised globals, by interface name |
| `"gaming"`                | per output: VRR, tearing, direct scanout (+ reason when not), explicit sync; per window: content type, tearing request, pointer constraints (`pointer_locked`, `pointer_confined`, the `pointer_lock` rule, `pointer_lock_released`); `release_pointer_lock`, the keys that release a lock |
| `{"frames": {"output": ...}}` | frame timing stats |
| `{"debug": {"overlay": "damage", "enable": true}}` | visual debug overlays |
| `{"log_level": "debug"}`  | runtime log verbosity |
| `{"output": {"name": ..., "mode" \| "scale" \| "transform" \| "position" \| "power": ...}}` | runtime output change, not persisted |
| `"key_stream"`            | switches the connection to a stream of key/button events with the bind string for each (for `hecate msg keys`); none while the session is locked or an exclusive-keyboard layer surface has the keyboard, nor for the release of a key pressed then |
| `"event_stream"`          | switches the connection to an event stream (below) |
| `"input_activity_stream"` | switches the connection to a stream of `InputActivity` events (below) |
| `"hide_pointer"`          | hides the pointer until it next moves 8 px, clicks, scrolls or a touch lands (the shell sends it on entering gamepad mode) |
| `"last_session"`          | the windows open when the last session ended, once (below) |
| `"capture_sessions"`      | who is capturing the screen or a window now (below) |
| `{"stop_capture": {"id": 7}}` | ends that capture: an ext-image-copy-capture session gets `stopped`, a wlr-screencopy client gets no more frames on that manager; an error for an unknown id |
| `{"shortcuts": {"register": {"owner": ..., "shortcuts": [{"id": ..., "key": ..., "description": ...}]}}}` | binds shortcuts for this connection (the GlobalShortcuts portal); a result per shortcut, bound or why not. See [Client shortcuts](#client-shortcuts) |
| `{"shortcuts": {"unregister": {"owner": ...}}}` | drops this connection's shortcuts for `owner` (all without it) |
| `{"shortcuts": "list"}`   | every registered shortcut: owner, id, key, description, pid, `shadowed` |
| `{"output_profiles": "status" \| "save" \| {"reset": {"monitors": [...]}} \| "reload"}` | the output state file's per-monitor-set profiles. See [Output profiles](#output-profiles) |
| `{"mirror": {"output": "HDMI-A-1", "source": "DP-1", "scaling": "fit" \| "stretch"}}` | makes `output` show `source`'s picture; without `source` it is a desktop again. See [Mirroring](#mirroring) |
| `{"remote": {"open": {"app": ..., "kind": {"desktop": {...}} \| {"capture": {...}}}}}` | opens this connection's remote session (RemoteDesktop or InputCapture, for Crossroads): `{"session": <id>}`. See [Remote sessions](#remote-sessions) |
| `{"remote": {"eis": {"session": <id>}}}` | on a new connection: `{"ok": {}}`, then the connection is an EI (libei) connection for that session |
| `{"remote": {"input": ...}}`, `{"remote": {"barriers": {"barriers": [...]}}}`, `"enable"`, `"disable"`, `{"release": {...}}` | RemoteDesktop's `Notify*` input (no reply); InputCapture's barriers (`{"failed": [ids]}`), enable, disable and release |
| `{"remote": "list"}`      | every remote session: id, app, kind, live EI connections, barriers, enabled, the active capture |

A `<selector>` is `{"id": 42}`, `{"app_id": "glob"}`, `{"title": "glob"}`,
`{"pid": 1234}`, `"focused"`, or `"pick"`, optionally with `workspace` /
`output` narrowing and `"all": true`. Actions take the same selector.

Window and workspace ids match the ids used in ext-workspace / foreign
toplevel where possible, so a shell can correlate protocol objects with
IPC data (Noctalia's niri backend does the same with niri ids).

Actions the shell needs that aren't window management (all go through
`{"action": ...}` like everything else): `switch_keyboard_layout
next|prev|<index>`, `set_cursor_theme <name> <size>` (re-exports
`XCURSOR_*` and updates the default cursor), `power_off_outputs` /
`power_on_outputs` (same effect as wlr-output-power; after `power_off_outputs`, physical input powers the outputs on again: a key, button, touch or wheel, a touchpad gesture starting (a finger resting counts), a pen coming into proximity, or 10 units of pointer motion within a second from one device (|dx| + |dy| of libinput's unaccelerated deltas, which for a mouse are its raw counts, the units cakeos-remote-root counts too; gamepads, which libinput doesn't handle, count through `notify_activity` below). Devices under `/sys/devices/virtual/input/` (uinput) never wake them, and a device whose path can't be resolved counts as physical. A wake also removes the virtual outputs that were added while every monitor was off, which puts their windows back; one added with a monitor on stays), `focus_output
<name>`, `move_cursor <x> <y>`, `release_pointer_lock` (frees the pointer
from the lock or confinement of the window under it until the next click
there; `gaming.release_pointer_lock`, Mod+Escape, does the same),
`notify_activity` (counts as user activity for input hecate doesn't see,
the shell's pad service sends it at most once a second while a pad is used:
ext-idle-notify's timers start over and outputs `power_off_outputs` turned
off come back on, unless a virtual output added while every monitor was
off is streaming: a pad the shell sees may be the stream's own, so it
never ends the stream; it never unlocks anything).

`{"window": ...}` and `"gaming"` also give each window's `frame_rate`: the
buffers its main surface committed over the last second (a game's frame
rate; gamescope's output rate for gamescope), `null` until it has been
watched for a second. It is read on request only and never part of the
event stream, which would otherwise change every frame.

### Reading a key combination

`"chord"` is for a keybind editor: until it is answered, no bind fires and no
window gets the keys, so any combination can be read, `Mod+3` included. The
reply is `{"chord": {"keys": "Mod+Shift+q"}}`, spelled as a bind, once every key
is up again, `{"chord": "cancelled"}` for `Esc` alone, or `{"chord":
"timed_out"}` after 20 s, or `{"chord": "interrupted"}` (below). Keys held since
before the request don't count, and VT switches keep working.

It hands key presses to a program, so it is narrow: one combination, for one
connection at a time (closing the connection ends it), refused while the session
is locked or another program's surface has the keyboard to itself (a password
prompt), and `interrupted` as soon as either happens or the keyboard moves to
another window. Everyone on the event stream hears of it (`ChordChanged`), and
the shell shows a note while a program other than itself is reading.

### Client shortcuts

A connection registers shortcuts under an `owner` (the portal uses the
session handle) and keeps them while it stays open:

```json
{"shortcuts": {"register": {"owner": "/org/freedesktop/portal/desktop/session/1_42/obs",
  "shortcuts": [{"id": "record", "key": "Ctrl+Alt+P", "description": "Start recording"}]}}}
{"ok": [{"id": "record", "key": "Ctrl+Alt+p", "error": null}]}
```

Registering again for the same owner replaces its list. From then on that
connection, and no other, gets a line when a shortcut goes down and when it
comes up, between its replies (a reply is always `{"ok": ...}` or
`{"error": ...}`; anything else is an event):

```json
{"Shortcut": {"owner": "/org/.../obs", "id": "record", "pressed": true, "time": 81234567}}
```

`time` is the key event's time in milliseconds (CLOCK_MONOTONIC). The
release goes to the same connection whatever the modifiers do in between.
What keeps it from being a key logger:

- a combo needs Ctrl, Alt or Super (`Mod`), unless the key types nothing
  (F1 to F35, `XF86*` media keys, Pause, Scroll_Lock, Print, Cancel);
  `Shift+a` or a bare `a` is refused. Keyboard keys only, never a modifier on
  its own;
- the lock, sleep and power keys (`XF86ScreenSaver`, `XF86Sleep`,
  `XF86Suspend`, `XF86Hibernate`, `XF86PowerOff`, `XF86PowerDown`,
  `XF86Standby`, `XF86LogOff`, `XF86WakeUp`) are kept for the session, with or
  without modifiers, whether or not the config binds them;
- a combo a config, shell or base bind holds, the pointer-lock release
  (`gaming.release_pointer_lock`) or another client's shortcut is refused.
  Binds are matched first, so one added to the config later wins (the
  shortcut shows `"shadowed": true`);
- nothing fires while the session is locked, an exclusive-keyboard layer
  surface (the polkit dialog) has the keyboard, the overview, Alt+Tab or a
  pick has the keys, keybinds are toggled off, or the focused window
  inhibits shortcuts. A shortcut held when the session locks is released
  at once and its key's own release is swallowed;
- the connection hears about its own shortcuts and nothing else; the press
  never reaches the focused window. When it closes, its shortcuts go.

At most 64 per owner and 512 in all. `"binds"` lists them with source
`"client"`. `hecate msg shortcuts` lists them, and `hecate msg shortcuts
listen Ctrl+Alt+P F13` registers some and prints their presses.

### Remote sessions

Crossroads opens one per RemoteDesktop or InputCapture portal session, after the person
allowed it, and the session lives as long as that connection. Its news comes on that
connection only, between the replies:

```json
{"Remote": {"session": 3, "event": {"activated": {"activation_id": 16, "barrier_id": 1, "x": 0.0, "y": 500.0}}}}
{"Remote": {"session": 3, "event": {"deactivated": {"activation_id": 16, "x": 0.0, "y": 500.0}}}}
{"Remote": {"session": 3, "event": "zones_changed"}}
{"Remote": {"session": 2, "event": {"closed": {"reason": "taken back"}}}}
```

The input goes through hecate's EIS server (`reis`): `remote eis` turns a new connection
into an EI connection for the session (read the `{"ok": {}}` byte by byte: what follows its
newline is EI), only for a connection of the same process that opened the session, and
Crossroads hands it to the app (`ConnectToEIS`). A RemoteDesktop session is an EI sender
with the devices granted (keyboard with the current keymap, relative pointer with buttons
and scroll, an absolute pointer and touch with a region per output, `mapping_id` the output
name); an InputCapture session is an EI receiver that gets keyboard and pointer events while
a capture is active.

- **Barriers** sit on the outer edge of the outputs' union, inside one output (the portal's
  rule); setting them disables the session. When the pointer crosses an enabled barrier the
  capture starts: the pointer stays where it crossed, every key and pointer event goes to
  the app, none to the desktop, until `release`, the release chord, the lock or an output
  change.
- **The release chord** is `gaming.release_pointer_lock` (Mod+Escape; Mod+Escape even when
  that is turned off): during a capture it ends the capture, and while a RemoteDesktop
  session is open it ends every one of them (`closed`, reason `taken back`).
- **Locked**: emulated input is dropped and the EI devices are paused; a capture ends and
  barriers don't fire; `open` and `eis` are refused.
- **Consent dialogs** take no emulated presses: a key press while one has the keyboard, and
  a click or touch that lands on one, are dropped (their releases too), so a remote app can't
  answer an ask for the person at the desk. They are the shell layers `hecate-shell:portal`,
  `:share`, `:pairing`, `:devices` (the LUKS passphrase) and `:restart` (after an update) and
  Satchel's chooser window (`hecate-satchel-chooser`); the list is `crates/hecate/src/eis/consent.rs`. Pointer motion
  and scrolling still go through, and so do keys into polkit prompts. What a session still
  holds down when the last RemoteDesktop session ends is let go.
- Remote input counts as activity for idle but never wakes the outputs (virtual input).

`hecate msg remote` lists the sessions.

### Output profiles

`config.toml` is read-only (Home Manager), so what is set at runtime is kept
in the output state file, `$XDG_STATE_HOME/hecate/outputs.toml`
(`output_state` in [config.md](config.md)). It holds one profile per set of
connected monitors (enabled or not), each named `make model serial` from its
EDID, never by connector; two monitors that would read the same get
` @<connector>` added. When a set is connected its profile goes over the
config's `[outputs]`, which are only the defaults, and runtime overrides go
over both: config `<` profile `<` `set` / wlr-output-management.

- `"save"` keeps the outputs as they are (mode, position, scale, transform,
  enabled, plus VRR and focus at startup from the effective config) as the
  profile of the monitors connected now, and drops those monitors'
  `outputs.<connector>` overrides, which it now holds. The settings app
  applies through wlr-output-management, asks "keep these settings?", and
  saves on yes (or `unset`s on no).
- `{"reset": {}}` forgets the profile of the monitors connected now and drops
  their overrides: back to the config's values. `{"reset": {"monitors":
  [...]}}` forgets another set's profile.
- `"status"` (and every other reply) gives the file's `path` (`null` when it
  is off), the `monitors` connected now with their `connectors`, whether a
  profile is `active`, every profile, and an `error` when the file couldn't
  be read or written (invalid entries are skipped and named there).
- `"reload"` reads the file again.

A hotplug that changes the set applies the new set's profile, or the
config's values when it has none. The profile in use is remembered with its
connectors, so the next start lays it over the config before the first
output is lit and the first modeset is already right. `hecate msg
output-profiles [status|save|reset|reload]` wraps these.

### Mirroring

An output can show another output's picture instead of a desktop of its own
(`outputs.<name>.mirror` in [config.md](config.md)). The mirror is a copy of
the source's frame, not a second layout: it holds no workspaces, windows or
layer surfaces, is not a wl_output to clients (no bar, no lock surface: it
shows the source's lock screen), and the pointer never enters it. The picture
is the source as it looks (its rotation applied), scaled to `fit` with black
bars where the shapes differ, or to `stretch` to every edge. A mirror of a
mirror shows the first one's source; a loop is an error. A mirror whose
source goes (unplugged, disabled) is a desktop again until it comes back.
The mirror is powered and gamma-ramped (night light) with its source.

- `{"mirror": {"output": "HDMI-A-1", "source": "DP-1"}}` sets the runtime
  overrides `outputs.HDMI-A-1.mirror = "DP-1"` (and `mirror_scaling` when
  `scaling` is given). Without `source` it sets `mirror = false`, which wins
  over a profile or config that says otherwise; `unset
  outputs.HDMI-A-1.mirror` gives their value back. Errors: an unknown
  output or source, an output mirroring itself, a loop.
- `output_profiles save` keeps it like any other output setting; in the
  state file the source is named by monitor (`make model serial`), so the
  mirror survives a change of ports.
- `"outputs"` and `outputs_changed` list a mirror with `"mirror": {"source":
  "DP-1", "scaling": "fit"}` and `"logical": null`. wlr-output-management
  still lists it as an enabled head.

`hecate msg mirror HDMI-A-1 DP-1 [--stretch|--fit]` and `hecate msg mirror
HDMI-A-1 --off` wrap the request.

### Border tints

`border_tint` on a window is the tint it is drawn in right now, as a name
(`"gold"`, `"love"`, `"foam"`, from `border.tint` in the config) or as
`#rrggbb` for a colour set some other way, and `null` when it has none.
Shells that show what needs attention read it from `windows` and the
event stream instead of keeping their own copy.

A tint is an action too, so the same request sets it:

```json
{"action": {"border_tint": "gold"}, "target": {"id": 42}}
{"action": {"border_tint": {"color": "gold", "ms": 3000}}}
```

The colour is `gold`, `love` or `foam`, any `#rrggbb`, or `none` to clear
it. Leave the target out to tint the focused window. The `ms` form clears
the tint again by itself. A bad name (`"mauve"`) is an error back to the
caller. It can also be bound (`"Super+G" = { border_tint = "gold" }`); a
bad tint in a bind is logged as a warning. `hecate msg tint` wraps the same
request.

## Events

After `"event_stream"`, the server first sends full state
(`workspaces_changed`, `windows_changed`, `outputs_changed`,
`keyboard_layouts_changed`), then incremental events:
`window_opened_or_changed`, `window_closed`, `window_focus_changed`,
`workspace_activated`, `workspace_urgency_changed`, `output_focus_changed`,
`keyboard_layout_switched`, `config_reloaded`.

`OverviewChanged` says the window overview (`toggle_overview`) opened or
closed: `{"OverviewChanged": {"open": true}}`. It has no initial state; the
overview is closed when a stream starts unless one of these says otherwise.

`LockChanged` says the session lock (ext-session-lock) came on or went,
whoever holds it: `{"LockChanged": {"locked": true}}`. `true` comes once the
desktop is off every screen, a frame or two after input is locked, so it is safe
to sleep on. It is part of the full state a stream starts with. A lock whose client died keeps the session
locked, and so `locked` stays true until a new locker unlocks it. Shells hide
what must not show through the lock screen on it.

`ConfigReloaded` says the settings in force may have changed: the config file was
read again (`{"ConfigReloaded": {"failed": false}}`, or `true` when it had errors
and the old settings stay), or a runtime override was set or taken back. Ask
`get` again on it instead of asking on a timer.

`AccessibilityChanged` carries the live screen zoom and the modifiers that sticky keys hold down:
`{"AccessibilityChanged": {"zoomed": true, "zoom_level": 2.0, "modifiers": {"latched": ["ctrl"],
"locked": ["shift"]}, "slow_key_ms": 0}}`. A latched modifier is down for the next key, a locked one until it is
pressed again. The names are `ctrl`, `shift`, `alt`, `super` and `altgr`. A stream starts with it.
While what is typed is private (the lock, a password prompt), both lists are empty.
`slow_key_ms` is how long a key is held before it counts, 0 without slow keys: a dialog that ignores
keys for a moment after it opened waits that much longer.

`CapsLockChanged` says whether Caps Lock is on: `{"CapsLockChanged": {"on": true}}`. A stream starts
with it, and it is told while the session is locked too: the lock and login screens warn with it.
Only the state is sent, never the key.

`ChordChanged` says a `chord` request started or stopped reading the keyboard,
and for whom: `{"ChordChanged": {"waiting": true, "pid": 4242}}`. It is part of
the full state.

### Capture sessions

`CaptureSessionsChanged` lists every live screen or window capture, so the
bar can show a capture dot and Lens can stop one:
`{"CaptureSessionsChanged": {"sessions": [{"id": 7, "protocol":
"ext_image_copy_capture", "target": {"output": {"name": "DP-1"}}, "cursor":
false, "client": {"pid": 4242, "executable": "/nix/store/…/obs", ...}}]}}`.
It is part of the full state. `target` is `{"output": {"name"}}`,
`{"region": {"output"}}` (part of an output), `{"window": {"id"}}`, or
`"gone"`. `cursor` marks a cursor session (the pointer's position and image,
beside a frame session of the same client). An ext-image-copy-capture
session is listed from its start to its end; a wlr-screencopy client, which
copies frame by frame, while it copied a frame in the last two seconds. The
list includes the shell's own captures (its screenshots and previews): filter
them by `client.pid`. `"capture_sessions"` answers with the same list once.

While the session is locked, window captures get no new frames and output
captures show the lock screen, as the output does.

### The last session

`"last_session"` answers `{"last_session": [{"app_id": "org.gnome.Loupe", "sandbox_app_id":
"org.gnome.Loupe"}, …]}`: one entry per window that was open when the last session ended
(`sandbox_app_id` only for Flatpaks), and with them in `"autostart"` the commands of `autostart` in
hecate's config, if there are any: those start by themselves. It is for the shell, which opens those apps again when
Settings › startup says so. hecate opens nothing itself. From the answer until two minutes after
its start, a new window of a listed app goes back to its output, workspace and place, maximized,
snapped or minimized as it was.

It answers once, and only in those two minutes, so a shell that starts anew doesn't open the apps
twice. If a session ends within 30 s of the answer without a logout, the next one gets an empty
list: one of the apps may have brought it down.

### Input activity

The shell can't see input that goes to other clients, so its gamepad mode
learns from hecate when the keyboard, mouse or a touchscreen is used. After
`"input_activity_stream"` the connection gets
`{"InputActivity": {"source": "keyboard" | "pointer" | "touch"}}`, and
nothing else is in it: no key codes, symbols, positions or windows. Key
releases don't count, `keyboard` is not sent while the session is locked or an
exclusive-keyboard layer surface has the keyboard (the same rule as
`key_stream`: its timing would give away what is typed there), at most one event per source is sent per 100 ms, and
pointer motion counts only once it adds up to 8 logical px (a bumped desk
isn't using the mouse). Tablets and touchpad gestures are `pointer`. The
plain `event_stream` never carries these. `hide_pointer` also restarts the
100 ms window, so the first input after entering gamepad mode always gets
through.

`Shortcut` events go only to the connection that registered the shortcut
(see [Client shortcuts](#client-shortcuts)).
`Remote` events go only to the connection that opened the session (see
[Remote sessions](#remote-sessions)).

## CLI

`hecate msg ...` wraps all of the above. Full command list, window
identification tools and selectors in [cli.md](cli.md).

## Not in scope

- Running arbitrary code in the compositor, plugins, or a scripting API.
- Emulating Hyprland, Sway/i3 or niri IPC. Shells get a native hecate
  backend instead (the bundled shell's is `hecate-ipc`; Noctalia maybe later).
