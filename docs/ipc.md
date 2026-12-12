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
  `always_on_top`, `omnipresent`, `is_x11`). This is shape compatibility,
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
| `"outputs"`               | name, make/model, mode, scale, transform, position, VRR, focused |
| `"focused_output"`        | output or null                               |
| `"workspaces"`            | id, name, output (per_output mode), active, urgent, window ids |
| `"windows"`               | id, app_id, title, workspace id, output, geometry, state flags, is_x11, pid, `border_tint` (see below) |
| `{"blobs": "status"}` / `{"blobs": {"enable": true}}` | the blob background: whether it is drawn, per output its cell size and blob count. `hecate msg blobs on\|off` sets the override (see [config.md](config.md#haiiro-look)) |
| `"focused_window"`        | window or null                               |
| `"keyboard_layouts"`      | names, current index                         |
| `"layers"`                | layer-shell surfaces: namespace, layer, output, exclusive zone, keyboard mode |
| `"cursor_position"`       | x, y in global logical coords, output under the cursor |
| `"binds"`                 | the resolved bind list (for hotkey cheat sheets) |
| `"config"`                | effective config as JSON                     |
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
| `"protocols"`             | advertised globals and versions |
| `"gaming"`                | per output: VRR, tearing, direct scanout (+ reason when not), explicit sync; per window: content type, tearing request, pointer constraints (`pointer_locked`, `pointer_confined`, the `pointer_lock` rule, `pointer_lock_released`); `release_pointer_lock`, the keys that release a lock |
| `{"frames": {"output": ...}}` | frame timing stats |
| `{"debug": {"overlay": "damage", "enable": true}}` | visual debug overlays |
| `{"log_level": "debug"}`  | runtime log verbosity |
| `{"output": {"name": ..., "mode" \| "scale" \| "transform" \| "position" \| "power": ...}}` | runtime output change, not persisted |
| `"key_stream"`            | switches the connection to a stream of key/button events with the bind string for each (for `hecate msg keys`); none while the session is locked or an exclusive-keyboard layer surface has the keyboard, nor for the release of a key pressed then |
| `"event_stream"`          | switches the connection to an event stream (below) |
| `"input_activity_stream"` | switches the connection to a stream of `InputActivity` events (below) |
| `"hide_pointer"`          | hides the pointer until it next moves 8 px, clicks, scrolls or a touch lands (the shell sends it on entering gamepad mode) |
| `"capture_sessions"`      | who is capturing the screen or a window now (below) |
| `{"stop_capture": {"id": 7}}` | ends that capture: an ext-image-copy-capture session gets `stopped`, a wlr-screencopy client gets no more frames on that manager; an error for an unknown id |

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
`power_on_outputs` (same effect as wlr-output-power), `focus_output
<name>`, `move_cursor <x> <y>`, `release_pointer_lock` (frees the pointer
from the lock or confinement of the window under it until the next click
there; `gaming.release_pointer_lock`, Mod+Escape, does the same).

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
whoever holds it: `{"LockChanged": {"locked": true}}`. It is part of the full
state a stream starts with. A lock whose client died keeps the session
locked, and so `locked` stays true until a new locker unlocks it. Shells hide
what must not show through the lock screen on it.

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

## CLI

`hecate msg ...` wraps all of the above. Full command list, window
identification tools and selectors in [cli.md](cli.md).

## Not in scope

- Running arbitrary code in the compositor, plugins, or a scripting API.
- Emulating Hyprland, Sway/i3 or niri IPC. Shells get a native hecate
  backend instead (the bundled shell's is `hecate-ipc`; Noctalia maybe later).
