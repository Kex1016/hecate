# Configuration

Status: proposal. Names and defaults are up for review.

## Files

Search order, first match wins:

1. `--config <path>` / `$HECATE_CONFIG`
2. `$XDG_CONFIG_HOME/hecate/config.toml`
3. `$XDG_CONFIG_HOME/hecate/config.json`
4. built-in defaults (`hecate --print-default-config` prints them as TOML)

No separate autostart, shutdown, environment or theme files: those are keys
in the config.

## Format

- **TOML**, or **JSON** with the identical shape. Both deserialise through
  serde into one typed `Config` struct. Pure data, no scripting.
- Unknown keys are an error (catches typos); missing keys take defaults.
  Validation also checks semantic errors: bad key names, unknown actions,
  colours, conflicting binds, impossible radii.
- `include = ["binds.toml", "rules.toml"]` merges other files (relative to
  the including file), later wins. Tables merge, arrays replace. Missing
  included files are skipped with a warning, so `shell.toml` can be listed
  before the shell has ever written it. A bind is replaced whole, and by its
  keys: `"mod+q"` and `"Mod+Q"` in two files are the same bind. `Super+Q` and
  `Mod+Q` are not, so write `Mod`.
- An included file with an error in it is left out when hecate starts, and
  the rest of the config still loads: one bad bind doesn't cost you the
  others. hecate runs `error_command` then too, the shell shows a notification
  as it starts, and `hecate msg config-error` prints the error. At that point
  no notification service may be up yet, so an `error_command` that calls
  `notify-send` can be lost.
- `hecate validate <file>` validates without starting. The Nix modules run
  it at build time.
- `hecate schema` prints a JSON Schema (via `schemars`). Point taplo / Even
  Better TOML at it for completion and inline docs.
- Reload: on file change (inotify), `SIGHUP`, or `hecate msg reload`. A
  failed load keeps the running config, logs the error and runs
  `error_command` if set.

## Example: config.toml

This is roughly your niri setup translated, with the bundled shell instead of Noctalia.

```toml
# top-level keys must come before the first [table]
include = ["shell.toml", "keybinds.toml"]   # optional; written by the bundled shell's settings UI, so the Nix-made file stays read-only
autostart = [            # the bundled shell starts as a user service, not from here
  ["sh", "-c", "QT_STYLE_OVERRIDE=Fusion QT_QPA_PLATFORM=xcb synology-drive autostart"],
]

[border]
width = 0                 # your niri look: no visible border...
clip_content = true       # ...but clipped rounded corners
keep_on_maximize = false

# a number for all corners, or a table per corner
[border.radius]
top_left = 15
top_right = 15
bottom_right = 15
bottom_left = 15

[border.color]
active = "#89b4fa"
inactive = "#45475a"
urgent = "#f38ba8"

[general]
decorations = "server"    # "server" (ask clients to drop CSD) | "client"
gaps = 0
error_command = ["notify-send", "hecate", "config error: {error}"]

[outputs."DP-1"]
mode = "2560x1080@200.007"
position = [3000, 180]
adaptive_sync = "fullscreen"   # "off" | "on" | "fullscreen"
focus_at_startup = true

[outputs."DP-2"]
mode = "1920x1080@60"
position = [1920, 0]
transform = "90"

[outputs."HDMI-A-1"]
mode = "1920x1080@60"
position = [0, 0]
# mirror = "DP-1"              # show DP-1's picture instead of a desktop of its own (false: don't)
# mirror_scaling = "fit"       # "fit" (whole, black bars) | "stretch"
# enable = false               # off; the last connected monitor stays on whatever this says

[output_state]
enable = true                  # profiles per set of connected monitors, kept at runtime (the settings
                               # app's displays page, `hecate msg output-profiles save`) and laid over
                               # [outputs], which are then only the defaults; see ipc.md#output-profiles
# path = "~/.local/state/hecate/outputs.toml"   # default $XDG_STATE_HOME/hecate/outputs.toml

[gaming]
allow_tearing = "fullscreen"   # "never" | "fullscreen" | "always"
direct_scanout = true          # fullscreen windows go straight to the display (primary plane) and the cursor uses the cursor plane; overlay planes are never used
fullscreen_inhibits_idle = true
release_pointer_lock = "Mod+Escape"   # frees the pointer from a game's mouse-look (an active
                               # pointer lock or confinement) until you click in that window again;
                               # taken only while a lock is active, so the same keys keep their bind
                               # (the shell's settings) the rest of the time; "" turns it off
                               # (the pointer lock only: the same keys also take the keyboard
                               # and pointer back from a remote program, and that stays Mod+Escape
                               # when this is "")

[splash]
enable = false                 # login splash: the desktop as it was, until the shell runs `splash_done`
# dir = "/var/lib/hecate-greetd/users/me/splash"   # where the pictures go (default $XDG_STATE_HOME/hecate/snapshots)
save = true                    # save them at lock and exit; false only shows them (hecate-greetd's login screen)
hold = true                    # no first frame while it would only be the splash already on screen: the first flip waits for the shell (at most 5 s)

[xwayland]
enable = true
path = "xwayland-satellite"    # spawned on first X11 connection

[workspaces]
scope = "per_output"           # "global" (labwc) | "per_output" (niri/Hyprland)
kind = "fixed"                 # "fixed" | "auto" (niri-style, one empty at the end)
count = 9                      # fixed only, 1..=32
# names = ["web", "code", "chat"]   # optional, fixed only, length <= count
# min = 1                      # auto only: kept even when empty
auto_back_and_forth = true

[focus]
follow_mouse = false
raise_on_focus = true
steal = "smart"                # "never" | "smart" (needs xdg-activation token) | "always"

[placement]
policy = "center"              # "center" | "cursor" | "cascade" | "automatic"
remember = true                # an app's window opens where it was last time; see "Window places"

[sizing]
width_presets = [0.3333, 0.5, 0.6667]
height_presets = [0.5, 1.0]

[snapping]                     # see "Snap layouts"
layouts = true                 # the picker, at the top edge and on Mod+S (snap_picker)
edges = true                   # dropped at an edge: that half; in a corner: that quarter
resize_together = true         # snapped neighbours share the edge you drag
range = { inner = 10, outer = 10 }
corner_range = 50
top_maximize = true            # with layouts off: the top edge maximizes (false: the top half)

[blur]                         # used by layer_rules and ext-background-effect
enable = true
passes = 3
radius = 6
noise = 0.02

[animations]                   # see animations.md for every key and the curve list
enable = true
window_open = { style = "popin", from = 0.8, ms = 300, curve = "emphasized_decel" }
workspace_switch = { style = "slide", ms = 700, curve = "menu_decel" }

[overview]                     # the window overview, Mod+W (toggle_overview)
gap = 24                       # between windows, and around the grid, in logical pixels
dim = 0.35                     # opacity of windows the typed filter leaves out
strip = true                   # the workspace strip above the grid

[keyboard]
layout = "us"                  # "us,de" for two; switch_keyboard_layout goes through them
layout_scope = "global"        # "window": each window keeps its own layout. A new one starts on
                               # the first; the launcher and the lock screen share one of theirs
repeat_rate = 25
repeat_delay = 600
numlock = true                 # set at login and when this line changes, not on every reload

[input."*"]                    # what no section sets is the device's own default
accel_profile = "flat"
scroll_factor = 1.0            # 2.0 scrolls twice as far

[input."type:touchpad"]
tap = true
natural_scroll = true
disable_while_typing = true

[input."type:touch"]           # also "type:tablet", "type:pointer", or a device name
map_to_output = "eDP-1"        # absolute devices: which output they cover

[gestures]
workspace_swipe_fingers = 3    # horizontal swipes switch workspaces (0: off)
workspace_swipe_distance = 200
workspace_swipe_invert = false
swipe_distance = 120           # how far a swipe in [gesture_binds] goes before it acts

[gesture_binds]                # see "Gestures and hot corners"
"swipe:4:up" = "toggle_overview"   # the default; "none" takes it away
"pinch:3:in" = "toggle_show_desktop"

[hot_corners]                  # top_left, top_right, bottom_left, bottom_right; all off
top_left = "toggle_overview"

[environment]
NIXOS_OZONE_WL = "1"
QT_QPA_PLATFORM = "wayland"

# binds: key combo -> action. Bare string for argument-less actions,
# inline table for actions with arguments.
[binds]
"Mod+Q" = "close"
"Mod+M" = "none"          # takes the key away from the layer below (base or shell)
"Mod+Return" = { spawn = ["kitty"] }
"Mod+B" = { spawn = ["zen-beta"] }
"Mod+Backspace" = { spawn = ["loginctl", "lock-session"] }
"Mod+D" = "toggle_maximize"
"Mod+F" = "toggle_fullscreen"
"Mod+R" = "cycle_width_preset"
"Mod+Left" = { focus_direction = "left" }
"Mod+Ctrl+Left" = { snap_to_edge = "left" }
"Mod+1" = { workspace = 1 }
"Mod+Shift+1" = { move_to_workspace = 1 }
"XF86AudioRaiseVolume" = { spawn = ["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "2%+", "-l", "1.5"], allow_when_locked = true }
"Mod+Shift+Escape" = { action = "toggle_keybinds", allow_when_inhibited = true }
# press/release pair (hold Super for workspace numbers) and a modifier-only tap
"Super_L" = { on_press = { spawn = ["hecate-shell", "msg", "shortcut", "press", "workspaceNumber"] }, on_release = { spawn = ["hecate-shell", "msg", "shortcut", "release", "workspaceNumber"] }, transparent = true }
"Super" = { tap = { spawn = ["hecate-shell", "msg", "shortcut", "trigger", "searchToggle"] } }

[mouse_binds]
"Mod+BTN_LEFT" = { action = "move", context = "window" }
"Mod+BTN_RIGHT" = { action = "resize", context = "window" }

# layer rules (the shell profile adds its own, nix/shell-layer-rules.nix; these are a sample)
[[layer_rules]]
match = { namespace = "^hecate-shell:.*" }
blur = true                    # blur what's behind the surface (dual Kawase, see [blur])
blur_popups = true
ignore_alpha = 0.79            # only behind pixels more opaque than this (else the whole rect)
xray = true                    # blur only the wallpaper (background/bottom layers), not windows;
                               # cheaper, and cached until the wallpaper changes

[[layer_rules]]
match = { namespace = "^hecate-shell:background$" }
blur = false
show_when_locked = true        # keep drawing it under the lock screen (no input reaches it);
                               # the shell's lock is its wallpaper layer seen through the lock.
                               # Drawn only where the lock screen has drawn: before that, and
                               # with no lock screen, the lock shows the blobs or black

[[layer_rules]]
match = { namespace = "^hecate-shell:polkit$" }
no_input_method = true         # what is typed here never goes through an input method: for
                               # password prompts

[[layer_rules]]
match = { namespace = "^hecate-shell:share$" }
no_capture = true              # leave it out of screenshots and shared screens (its own live
                               # previews would show the picker). Still in the picture of a
                               # virtual output, whose capture is its only screen

[[layer_rules]]
match = { namespace = "^hecate-shell:bar$" }
animation = "slide"

[[window_rules]]
match = { app_id = "zen-beta", title = "Picture-in-Picture" }
always_on_top = true
omnipresent = true

[[window_rules]]
match = { app_id = "steam_app_*" }
border = { width = 0, radius = 0 }
tearing = true

[[window_rules]]
match = { app_id = "gamescope" }
pointer_lock = "allow"         # "allow" (default) | "deny": may the window lock or confine the
                               # pointer; with "deny" it only gets relative motion and the pointer
                               # stays free. `hecate msg rules` and `msg gaming` show it

[[window_rules]]
match = { app_id = "kitty" }
border = { radius = { top_left = 15, top_right = 15, bottom_right = 4, bottom_left = 4 } }
```

## Window places

An app's window opens where it was last time and at the size it had, on the output in use. What
counts is where you left it: a window you never moved or resized opens by `policy`, like one that
hecate hasn't seen. An app's second window opens there too, one step (`cascade_offset`) aside; if
its title when it opened was another one, it has a place of its own. Dialogs open over their
window. On a smaller screen a window keeps its spot, and shrinks if it must. Window rules win.

`remember = false` opens every window by `policy`. Apps that ask for their windows back by name
(xdg-session-management) still get them.

This is kept in `$XDG_STATE_HOME/hecate/windows.json`, readable by you alone, with the windows that
were open last (Settings › startup can open those apps again at login). Window titles are not in
it, only a hash that tells an app's windows apart. Delete the file while logged out to forget it
all.

## Snap layouts

Drag a window to the top edge and the picker comes out under the bar: each
tile is a way to cut the screen, and a window dropped on a zone takes that
place. A dashed frame shows where the window will land. `Esc`, or moving
away, puts the picker back. The left and right edges give that half and the
corners that quarter (`snapping.edges`). `Mod+S` (`snap_picker`) brings the
same picker out for the focused window, with keys
([keybinds.md](keybinds.md#snap-picker)). On a screen 21:9 or wider the
layouts are cut for its shape. Other windows stay as they are; dragging a
snapped window off gives it back the size it had. The picker is as large as the
shell's text size says; where that leaves no room for every layout's name or
key hint, it shows the picked layout's name and the hints that fit.

Drag an edge that snapped windows share and all of them follow
(`snapping.resize_together`). It stops where one of them would get smaller
than its app allows. `general.gaps` is the space between snapped windows, and
to the screen's edges and the bar.

## Window menu

A right click on a window's frame, or `Alt+Space` (`window_menu`), lists what
can be done with it: maximise, fullscreen, the snap layouts, moving it to
another workspace or screen, on top, on every workspace, close. Its keys are in
[keybinds.md](keybinds.md#window-menu). A `mouse_binds` entry for the right
button on the frame wins over the menu. It is as large as the shell's text size
says.

## Gestures and hot corners

`gesture_binds` gives touchpad gestures an action: `"swipe:<fingers>:<up|down|left|right>"`
with 3 to 5 fingers, `"pinch:<fingers>:<in|out>"` with 2 to 5. Any action a
key can have works, and `"none"` takes a default away. A gesture acts once,
as soon as it has gone far enough. A finger count with a bind for that kind
of gesture is hecate's; everything else goes to the app, so four-finger
swipes reach apps again with `"swipe:4:up" = "none"`. Horizontal swipes with
`workspace_swipe_fingers` keep switching workspaces.

`hot_corners` runs an action when the pointer goes into a corner of the
screen, once per visit. Nothing happens while a button is held, while an app
holds the pointer, over a fullscreen window, in a corner where another
screen goes on, or while a prompt or the region tool has the keyboard to
itself.

Neither gestures nor corners do anything while the session is locked. With
keybinds off (`toggle_keybinds`) the app gets every gesture, the workspace
swipe too, and corners do nothing. An app that asks for the shortcuts gets
only the keys: gestures and corners go on, like mouse binds.

## Haiiro look

With the bundled shell, `theming.compositor` (on by default) sets the
haiiro look over the defaults. Every value is yours to override under
`settings`.

- **Frame**: `border.width = 5`, `style = "double"`, `radius = 0`, a
  `#1f1d2e` background, active `#31748f`, inactive `#403d52`, urgent
  `#eb6f92`, label `#e0def4`, on a `#191724` ground. Blur is off.
- **Tints**: `border.tint` names the colours `border_tint` uses (see
  [ipc.md](ipc.md#border-tints)). `gold` `#f6c177` needs you, `love`
  `#eb6f92` is critical or failed, `foam` `#9ccfd8` is done.
- **Motion**: windows and layers pixelate in and out in four steps
  (`animations.window_open`, `layer_open` and their closes), and so does the
  window overview (`animations.overview`); window moves, border colour
  changes and workspace switches are cuts (`style = "none"`).
- **Splash**: `splash.handover = "cut"`, so the login screen hands over
  without a fade.

### Blob background

`background.blobs` is the moving background that stands in for
`general.background_color` (and the black behind a lock screen). A shell
that shows a wallpaper turns it off at runtime with `hecate msg blobs off`,
and `hecate msg blobs on` turns it back. Keys:

| key | meaning |
| --- | ------- |
| `enable` | draw it |
| `still` | one frame that doesn't move (reduced motion) |
| `cell` | a cell's side in logical pixels |
| `density` | cells per blob |
| `count_min`, `count_max` | blobs per output (64 at most) |
| `radius_max` | biggest a blob may get before two pass through each other |
| `speed_min`, `speed_max` | cells per second |
| `fps` | how often it moves, at most |
| `ground`, `halo`, `core` | the three tones: ground, dithered halo, core |
| `save` | file to write the simulations to at exit |
| `resume` | file to carry on from at startup |

The Home Manager module sets `resume` to
`/run/hecate-greetd/blobs.json` (`wayland.windowManager.hecate.shell.blobs.resume`),
the file hecate-greetd writes when you log in, so the first blob frame of
the session follows the login screen's last one. A missing file just starts
the blobs afresh.

## Accessibility

Everything here is off by default, and no hidden key turns any of it on. It works on the lock
screen too, except that the lock and password prompts let go of every modifier sticky keys hold. A
slow key only counts in the window it was pressed in, and its bar names the key only if it types
nothing.

```toml
[accessibility.zoom]
enable = false
level = 2.0                    # 1.5 to 8; the zoom's keys start from it
follow = "pointer_and_typing"  # or "pointer". The view moves when the pointer nears its edge,
                               # and goes to the text cursor and to a window that gets the focus

[accessibility.color_filter]
kind = "none"                  # "protanopia", "deuteranopia", "tritanopia" (move the colours that
                               # look alike apart), "grey", "inverted"
strength = 1.0                 # 0 to 1

[accessibility.sticky_keys]
enable = false                 # a modifier pressed and let go stays down for the next key;
                               # pressed twice it stays until pressed again

[accessibility.slow_keys]
enable = false                 # a key counts once held for delay_ms (2000 at most)
delay_ms = 300

[accessibility.bounce_keys]
enable = false                 # the same key again within delay_ms is dropped. Modifiers aren't
delay_ms = 300                 # while sticky keys are on: twice is how one locks

[accessibility.mouse_keys]
enable = false                 # the number pad moves the pointer while Num Lock is off
speed = "normal"               # "slow", "fast"
```

The zoom's keys (`toggle_zoom`, `zoom_in`, `zoom_out` and `zoom_to`, see
[keybinds.md](keybinds.md#screen-zoom)) change what is on screen, not the file: a reload leaves
them alone unless `zoom` itself changed. Screenshots and shared monitors show the whole screen in
its true colours. A virtual output's stream shows the zoom and the filter, as its own screen does.

With mouse keys, 1 to 9 around the 5 move the pointer, faster the longer they are held. `5`
clicks and `+` double-clicks. `0` holds the button down for a drag and `.` lets it go. `/`, `*`
and `-` pick the left, middle and right button.

The pointer hides with `cursor.hide_after_ms` (unused for that long) and
`cursor.hide_while_typing = true`, and shows again when it moves.

## Desktop widgets

The desktop widgets are shell settings, set in Settings → desktop → desktop
widgets; they are not `config.toml` keys. The keys live in the shell's config:

| key | values | default | meaning |
| --- | ------ | ------- | ------- |
| `background.widgets.form` | `"free"`, `"window"` | `"free"` | the style of every widget: straight on the background, or each in its own window (the "widget style" row, `free` / `windows`) |
| `background.widgets.screens` | `"all"`, `"one"` | `"all"` | which monitors the widgets are on |
| `background.widgets.monitor` | output name | `""` | the monitor when `screens` is `"one"`; empty, or not plugged in, means the first monitor |

One widget can differ from the style. Right-clicking its label
(see [shell.md](shell.md)) saves that widget's form under the
`forms` key of the widget state file, `desktop-widgets.json`, in the shell's
state directory (`~/.local/state/quickshell/user/`), next to `pos` (positions)
and `enabled`:

```json
{ "forms": { "sheet": "window", "sky": "free" } }
```

Keys are the widget catalogue's keys (`clock`, `vgaClock`, `sheet`, `sky`,
`countdown`, `todo`, `repos`, ...). Only widgets that differ from the style
appear in `forms`; choosing the style the desktop already uses removes the
entry. The shell writes this file; changes to `background.widgets.form` apply
live, and saved positions apply in either style.

## Alt+Tab switcher

`alt_tab_next` and `alt_tab_prev` (`Alt+Tab` and `Alt+Shift+Tab` in the base
binds) open a switcher drawn by the compositor on the focused output: a
`hecate: ~/windows` window with one card per window, every workspace and
output, minimized ones too, most recently used first, each with a live
preview. The first `alt_tab_next` selects the window used before the
focused one, `alt_tab_prev` the least recently used one; pressing either
again moves on, and so do `Tab`, `Shift+Tab` and the arrow keys. The switcher
is as large as the shell's text size says.

- Releasing the modifiers held when it opened switches to the selected
  window (it is shown, unminimized and raised, its workspace too); so do
  `Return`, `alt_tab_commit` and a click on a card. `Esc` and
  `alt_tab_cancel` close it and leave focus alone.
- A quick tap switches without showing it: it appears only after 120 ms.
- Opened from IPC or a bind without modifiers, it stays until `Return`,
  `Esc` or a click.
- The keyboard stays with the focused window; only the keys above are kept
  from it while the switcher is open. Nothing opens while the session is
  locked, over the overview, or while a layer surface has the keyboard to
  itself, and each of those closes it.
- It opens and closes with `animations.layer_open` and `layer_close`, like
  the shell's panels: `pixelate` and `fade` are drawn, any other style is a
  cut. Its colours are the frame's: `border.color.active` for its lines,
  `border.background` for its surface, `border.label.color` for text.

## Window overview

`toggle_overview` (`Mod+W` in the base binds) lays every window of each
output's active workspace out in a grid, live, drawn by the compositor
itself. Minimized windows are left out, and so are popups. Every output
shows its own grid; the bar and other top layers stay on top, even over a
fullscreen window. Nothing opens while the session is locked, and locking
closes it at once. A layer surface that takes the keyboard to itself (a
polkit prompt, the launcher) does the same: the overview closes for it and
does not open over it, so nothing typed there lands in the filter.

- **Pick**: arrow keys move the selection (gold frame) within the focused
  output, `Return` focuses it, `Esc` or `Mod+W` closes and gives the focus
  back. Hovering a window selects it; a click focuses it. A picked window
  comes to the front (also with `focus.raise_on_focus = false`) and ends
  `toggle_show_desktop`. Every window has a frame here, maximized,
  fullscreen and border-hidden ones too; with `border.width = 0` the
  selected one gets a thin gold line instead.
- **Close a window**: the love `x` on the selected window's top line, or a
  middle click on any window.
- **Filter**: typing filters by app name, app id and title (case does not
  matter); the filter shows as `> text_` above the grid, and windows it
  leaves out are dimmed to `overview.dim`. `BackSpace` deletes a
  character, `Ctrl+U` clears it. Keys with `Ctrl`, `Alt` or `Mod` type
  nothing.
- **Workspace strip** (`overview.strip`): one live thumbnail per workspace
  of the output, the active one in gold. Click one to switch to it (the
  overview stays open), or use `Page_Up` / `Page_Down`. Drag a window onto
  a thumbnail to move it there (the target turns foam);
  `Shift+Page_Up` / `Shift+Page_Down` move the selected window to the
  previous or next workspace.

Binds that work on a lock screen (`allow_when_locked`, such as the shell's
`Mod+L`), binds to `toggle_overview` (whichever key you give it) and
`workspace` binds (`Mod+1`…) still work while the overview is open; every
other key goes to it. Touch and pen taps pick a window like a click; a
finger that was down before it opened stays with its window.
Opening and closing are announced on the event stream as `OverviewChanged`
([ipc.md](ipc.md#events)). How it moves in and out is
`animations.overview` ([animations.md](animations.md)).

## Same thing from Nix (Home Manager)

```nix
wayland.windowManager.hecate = {
  shell.enable = true;   # the bundled shell, and its keybind profile
  settings = {
    border = {
      width = 0;
      clip_content = true;
      radius = 15;
    };
    workspaces = {
      scope = "per_output";
      kind = "fixed";
      count = 9;
      auto_back_and_forth = true;
    };
    xwayland.enable = true;
    binds = {
      "Mod+Q" = "close";
      "Mod+Return".spawn = [ "kitty" ];
      "Mod+B".spawn = [ "zen-beta" ];
    } // lib.listToAttrs (lib.concatMap (n: [
      { name = "Mod+${toString n}";       value.workspace = n; }
      { name = "Mod+Shift+${toString n}"; value.move_to_workspace = n; }
    ]) (lib.range 1 9));
    window_rules = [
      { match = { app_id = "zen-beta"; title = "Picture-in-Picture"; }; always_on_top = true; }
    ];
  };
};
```

Your existing niri `binds { suffixes; prefixes; substitutions; }` helper
works unchanged once action names are mapped, because binds have the same
`"Combo".action-ish` shape.

## Seance's own settings

Seance, the terminal (`hecate-seance`), reads its own file, not this one:
`$XDG_CONFIG_HOME/hecate-seance/config.toml`. Settings › terminal in the shell writes it, and
`programs.hecate.seance.settings` in Home Manager writes `defaults.toml` beside it, which the file wins
over. A file that doesn't parse, or a key with a bad value, keeps the default and logs a warning.

```toml
text_size = 16               # or 32, or 48
cursor = "block"             # or "bar", or "line"
tab_line = "two"             # or "always", or "never"
status_line = "needed"       # or "always"
new_tab = "same"             # or "home"
command_marks = true
suggestions = "typing"       # or "asked", or "never"
suggestion_details = true
suggestion_enter = "chosen"  # or "run"
scrollback = 10000           # lines kept for each tab, up to 1000000
toast = true
toast_after = 10             # seconds
read_clipboard = "ask"       # or "never"
write_clipboard = "yes"      # or "ask", or "never"
notifications = "away"       # or "never"
pictures = true
bell = "mark"                # or "sound", or "nothing"
paste_lines = "run"          # or "ask", or "paste"
one_process = true           # all windows in one process; false: each in its own
```

The three `suggestion` keys are for the list of suggestions while a nushell command is typed
([shell.md](shell.md#suggestions)):

- `suggestions`: `"typing"` opens the list as you type, `"asked"` only with Tab or Ctrl+Space, and `"never"`
  leaves nushell its own menu. `"never"` is for new tabs: a tab that is already open has given that menu up,
  so it acts as with `"asked"`.
- `suggestion_details`: whether the details beside the list are open at first. Ctrl+Space shows or folds them.
- `suggestion_enter`: with `"chosen"`, Enter takes the row once you moved in the list, and runs the line as
  typed before that. With `"run"` it always runs the line.

## Notes

- **`"none"`** as a bind's value means the key does nothing in hecate and goes
  to the focused window. Use it to switch off a bind of the base or shell
  layer, spelled with `Mod` as they are: `"Super+Q" = "none"` doesn't switch
  off `Mod+Q`. `[mouse_binds]` has no `"none"`, and hecate refuses it there.
- **Binds**: value is either an action string, a single-key table
  (`{ workspace = 3 }`), or a table with `action` plus flags. Instead of
  `action`, a table can give `on_press` and/or `on_release` (separate
  actions for hold-style binds), or `tap` for a modifier-only bind that
  fires on release only if no other key was pressed meanwhile.
  `transparent = true` lets the key event continue to other binds and the
  client. Flags (from
  labwc): `layout_dependent`, `on_release`, `allow_when_locked`, plus
  `allow_when_inhibited` for the escape bind and `repeat` (default true for
  non-spawn actions).
- `spawn` takes an argv list (no shell); `spawn_sh` runs through `sh -c`,
  like niri's `spawn-sh`. A command started while the session is locked has
  `HECATE_LOCKED=1` in its environment, so a bind with `allow_when_locked` can do less there:
  `wpctl set-mute @DEFAULT_AUDIO_SOURCE@ ${HECATE_LOCKED:-toggle}` only mutes under the lock.
- `signal = "name"` posts `{"Signal":{"name":"name"}}` on the IPC event stream, for a shell
  that listens there: cheaper than spawning a process per key press (the bundled shell's
  Alt+Tab switcher uses it).
- **Login splash** (`splash.enable`, on with the Home Manager module's `shell.enable`): when
  the session locks or ends, each output's desktop is saved to
  `$XDG_STATE_HOME/hecate/snapshots/<output>.png` (or `splash.dir`; hecate-greetd's login
  screen shows them from `/var/lib/hecate-greetd/users/<user>/splash`): the wallpaper and the shell's layers below
  overlays, never windows, overlays or the cursor. The next session draws it over everything
  from its first frame, so there's no bare screen while the shell starts, and fades it out
  when something runs the `splash_done` action (the bundled shell does once its wallpaper and
  bar are up), or after 20 s. A picture whose size doesn't match the output (another mode or
  scale) isn't shown. `splash.save = false` shows the pictures without ever writing any:
  hecate-greetd's login screen starts from the desktop of the session that just ended, and
  has nothing of its own to leave behind. With `splash.hold` (the default), an output whose
  first frame would only be the splash isn't flipped at all while the shell starts: the
  previous compositor left that same picture on screen, so the first flip comes with the first
  real change, the fade once the shell is ready (or after 5 s, whichever is first). Only onto
  a state that needs no modeset; a mode change can't wait. The log says
  `holding the first frame on <output>` when it does. `hold = false` flips straight away.
- **Handing the screen over**: on a TTY, hecate starts without first turning every output off
  (the previous compositor's last frame stays until hecate's first frame replaces it; with the
  same mode there's no modeset either), and at exit it leaves its last frame up (`CLOSEFB`,
  Linux 6.8+) instead of switching outputs off. An output that fails to start on the state it
  found gets a device reset and a retry; outputs left on that hecate doesn't drive are turned
  off. With nothing else holding the GPU, the kernel restores the console when hecate exits,
  as before; hecate-greetd keeps the GPU open between the login screen and the session, so
  a login goes from the login screen's last frame straight to the session's splash.
- A `transparent` bind with `on_release` (e.g. `"Alt_L" = { on_release = ..., transparent =
  true }`) runs the release action and still passes both the press and the release on to the
  focused window.
- `radius` accepts a number (all corners) or a table with the four named
  corners. Missing corners in a table default to 0.
- Colours accept `#rrggbb` and `#rrggbbaa`.
- **Workspaces**: `scope` and `kind` are independent. `count` and `min`
  are capped at 32 (validation error above that). Switching `kind` or
  `scope` on reload migrates windows to the nearest workspace by index.
- Output `mode` accepts `WxH`, `WxH@Hz` (closest match) or exact decimals.
- **Mirroring** (`mirror = "<output>"`): the output shows that output's picture, scaled to fit
  (`mirror_scaling = "fit"`, black bars) or stretched, and is not part of the layout (no
  workspaces, windows, bar or wl_output). `mirror = false` says it mirrors nothing, over a
  profile that says otherwise. An output can't mirror itself and mirrors can't loop (validation
  errors). Details in [ipc.md](ipc.md#mirroring).
- **Output profiles** (`output_state`): `[outputs]` here are defaults. What the settings app's
  displays page keeps is written to `$XDG_STATE_HOME/hecate/outputs.toml` as a profile for the
  set of monitors connected then (by make, model and serial, not connector) and laid over
  `[outputs]` whenever that set is connected; "reset to defaults" forgets it. Runtime
  overrides (`hecate msg set`, wlr-output-management) go over both. Details in
  [ipc.md](ipc.md#output-profiles).
- Tip: `hecate msg pick --rule` (or `--rule --nix`) prints a rule for a
  window you click, ready to paste. See [cli.md](cli.md).
- Window rule matching uses globs on `app_id`, `title`, `sandbox_engine`,
  `tag` (xdg-toplevel-tag), plus `is_x11` (via satellite). All given fields
  must match; rules apply in order, later wins.
- The full action list lives in `action.rs` and is derived from labwc's
  (see [labwc-survey.md](labwc-survey.md#actions)) plus niri-inspired
  additions (`focus_direction`, `cycle_width_preset`, `center`, ...).
