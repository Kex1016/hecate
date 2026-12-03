# IPC

Wayland protocols stay the primary interface; anything a protocol covers
(toplevel list, workspaces, outputs config, idle, lock) is done through
the protocol. The socket covers the rest: scripting, shell integration
(the bundled end4-pC shell's `HecateBackend`, see [shell.md](shell.md)) and
debugging.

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
  `layout.window_size`) wherever the concept exists in hecate. end4-pC's
  `NiriBackend.qml` parses exactly these, so its hecate backend is a near
  copy. hecate-only fields are added alongside (`geometry`, `stacking`,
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
| `{"output_virtual": {"add": {"name": "stream", "width": 2560, "height": 1440, "refresh_mhz": 119880}}}` | add a virtual output (an output with no monitor, drawn on a clock at that rate, for streaming), or change the mode of an existing one: the new output, with a `virtual` object (`refresh_mhz`, `took_over`, `captured_ms_ago`, `age_ms`). Names are `[A-Za-z0-9_-]{1,64}` and not a name a monitor could get (`DP-3`, `HDMI-A-1`, `Virtual-1`: a DRM connector type, a dash and a number), sizes 320x200 to 7680x4320, 1 to 480 Hz. Refused when nested (winit), when `outputs.<name>.enable = false`, or when the name belongs to a connected output. A plain wlr-screencopy `copy` on a virtual output waits for the next tick and is answered then even if nothing changed (up to one frame of latency, even pacing); `copy_with_damage` and ext-image-copy-capture still wait for damage. `captured_ms_ago` counts from the last copy request or image-copy frame. Added while every monitor is powered off, it takes over all their windows (`took_over`), and the pointer stays on it; an absolute pointer from a uinput device (Sunshine's `… (Absolute)` mouse) moves on the virtual output that took over, else on the one captured last. Removing it puts every window back on its monitor, relative to where that monitor is now; windows whose monitor is gone wait on another one and go home when it is back, and with no output left at all they wait for the first one added. A monitor added while it holds the windows stays powered off, and virtual outputs move right to make room for it |
| `{"output_virtual": {"remove": {"name": "stream", "if_exists": true}}}` | remove it; an error `no virtual output NAME` unless `if_exists` |
| `{"output_virtual": "list"}` | the virtual outputs only, shaped like `outputs` |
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
| `"gaming"`                | per output: VRR, tearing, direct scanout (+ reason when not), explicit sync; per window: content type, tearing request, pointer constraints |
| `{"frames": {"output": ...}}` | frame timing stats |
| `{"debug": {"overlay": "damage", "enable": true}}` | visual debug overlays |
| `{"log_level": "debug"}`  | runtime log verbosity |
| `{"output": {"name": ..., "mode" \| "scale" \| "transform" \| "position" \| "power": ...}}` | runtime output change, not persisted |
| `"key_stream"`            | switches the connection to a stream of key/button events with the bind string for each (for `hecate msg keys`) |
| `"event_stream"`          | switches the connection to an event stream (below) |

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
`power_on_outputs` (same effect as wlr-output-power; after `power_off_outputs`, physical input powers the outputs on again: a key, button, touch or wheel, a touchpad gesture starting (a finger resting counts), a pen coming into proximity, or 10 units of pointer motion within a second from one device (|dx| + |dy| of libinput's unaccelerated deltas, which for a mouse are its raw counts, the units cakeos-remote-root counts too; gamepads, which libinput doesn't handle, are the one source only that watcher sees). Devices under `/sys/devices/virtual/input/` (uinput) never wake them, and a device whose path can't be resolved counts as physical. A wake also removes the virtual outputs that were added while every monitor was off, which puts their windows back; one added with a monitor on stays), `focus_output
<name>`, `move_cursor <x> <y>`.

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

## CLI

`hecate msg ...` wraps all of the above. Full command list, window
identification tools and selectors in [cli.md](cli.md).

## Not in scope

- Running arbitrary code in the compositor, plugins, or a scripting API.
- Emulating Hyprland, Sway/i3 or niri IPC. Shells get a native hecate
  backend instead (bundled end4-pC first, Noctalia maybe later).
