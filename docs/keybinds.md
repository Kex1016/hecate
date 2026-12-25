# Keybinds

Three layers, later wins:

1. **base**: compositor defaults, built from labwc's defaults and your niri
   binds. Shipped in the binary.
2. **shell**: end-4's illogical-impulse binds, translated from
   `dots-hyprland/dots/.config/hypr/hyprland/keybinds.lua`. Added by the
   Home Manager module when `shell.enable = true`.
3. **personal**: your own `settings.binds`.

`Mod` = `Super` on a real session, `Alt` when running nested (like niri).

## base

niri is a scrolling tiler, so column actions are translated to their
nearest stacking equivalent or dropped.

### Windows

| bind                         | action                         | origin |
| ---------------------------- | ------------------------------ | ------ |
| `Mod+Q`                      | `close`                        | niri, end-4 |
| `Mod+W`                      | `toggle_overview`              | GNOME, macOS Exposé |
| `Alt+F4`                     | `close`                        | labwc |
| `Mod+Left/Down/Up/Right`     | `focus_direction <dir>` (stops at the output edge) | niri `focus-column-left` ... |
| `Mod+J/K/L/M`                | `focus_direction <dir>`        | niri. **Dropped in the shell profile**, see conflicts |
| `Mod+Ctrl+Left` / `Right`    | `snap_to_edge left/right`      | niri `move-column-*` → snap half (labwc `Super+Left`) |
| `Mod+S`                      | `snap_picker` (the snap layouts, see below) | Windows' `Win+Z` |
| `Mod+Ctrl+Up`                | `toggle_maximize`              | labwc `Super+Up` |
| `Mod+Ctrl+Down`              | `unsnap` (restore size)        | labwc `Super+Down` |
| `Mod+Shift+Left/Down/Up/Right` | `focus_output <dir>`         | niri `focus-monitor-*` |
| `Mod+Shift+Ctrl+Left/Down/Up/Right` | `move_to_output <dir>`  | niri `move-window-to-monitor-*` |
| `Mod+F`                      | `toggle_maximize`              | niri `maximize-column`. **Shell profile changes it**, see conflicts |
| `Mod+Shift+F`                | `toggle_fullscreen`            | niri |
| `Mod+Ctrl+F`                 | `toggle_maximize horizontal`   | niri `expand-column-to-available-width` |
| `Mod+C`                      | `center`                       | niri `center-column` |
| `Mod+R`                      | `cycle_width_preset`           | niri `switch-preset-column-width` |
| `Mod+Semicolon`              | `cycle_height_preset`          | niri `switch-preset-window-height` (moved off `Mod+Shift+R`, see conflicts) |
| `Mod+Apostrophe`             | `reset_size`                   | niri `reset-window-height` (moved off `Mod+Ctrl+R`) |
| `Mod+KP_5` / `Mod+KP_6`      | `resize_relative width -10%/+10%` | niri `set-column-width` |
| `Mod+Shift+KP_5` / `KP_6`    | `resize_relative height -10%/+10%` | niri `set-window-height` |
| `Mod+P`                      | `toggle_omnipresent`           | end-4 "pin" (Hyprland pin = visible on all workspaces) |
| `Mod+Alt+Space`              | `toggle_always_on_top`         | end-4's float toggle slot; no floating/tiling split here |
| `Mod+Shift+Alt+Q`            | `kill`                         | end-4 |
| `Alt+Tab` / `Alt+Shift+Tab`  | `alt_tab_next` / `alt_tab_prev` (the switcher, see config.md) | labwc, GNOME |
| `Alt+Space`                  | `window_menu` (what the window can do, see below) | Windows, KDE |
| `Mod+Shift+Escape`           | `toggle_keybinds` (works while a game inhibits shortcuts) | labwc `ToggleKeybinds` |

### Workspaces

| bind                         | action                         | origin |
| ---------------------------- | ------------------------------ | ------ |
| `Mod+1..9`, `Mod+0` (=10)    | `workspace <n>`                | niri, end-4 |
| `Mod+Shift+1..9`, `Mod+Shift+0` | `move_to_workspace <n>`     | niri `move-window-to-workspace` |
| `Mod+U` / `Mod+Page_Down` / `Mod+WheelScrollDown` | `workspace next` | niri |
| `Mod+I` / `Mod+Page_Up` / `Mod+WheelScrollUp`     | `workspace prev` | niri. `Mod+I` clashes with end-4, see conflicts |
| `Mod+Ctrl+U` / `Mod+Ctrl+Page_Down` | `move_to_workspace next` | niri |
| `Mod+Ctrl+I` / `Mod+Ctrl+Page_Up`   | `move_to_workspace prev` | niri |
| `Mod+Shift+U` / `Mod+Shift+I` | `move_workspace_to_output next/prev` (`per_output` scope only) | niri `move-workspace-down/up` |

### Session and system

| bind                         | action                         | origin |
| ---------------------------- | ------------------------------ | ------ |
| `Mod+Return`                 | `spawn $TERMINAL` (fallback `hecate-seance`, `foot`, `kitty`, `alacritty`) | all three |
| `Mod+Shift+E`                | `exit`                         | niri default |
| `Mod+Ctrl+Alt+R`             | `reload`                       | new; `Mod+Shift+C` is end-4's colour picker |
| `Mod+Shift+L`                | `systemctl suspend`            | end-4 |
| `XF86Audio*`                 | `wpctl` / `playerctl`; the microphone key only mutes while locked | labwc, end-4 |
| `XF86MonBrightness*`         | `brightnessctl`                | labwc, end-4 |

### Screen zoom

These work on the lock and login screens too, and in a program that takes over the shortcuts.
Without a plain `=` key on your layout, bind `zoom_in` to another one.

| bind                         | action                         | origin |
| ---------------------------- | ------------------------------ | ------ |
| `Mod+Alt+8`                  | `toggle_zoom`                  | macOS, GNOME |
| `Mod+Alt+Equal` / `Mod+Alt+WheelScrollUp` | `zoom_in`         | macOS, GNOME |
| `Mod+Alt+Minus` / `Mod+Alt+WheelScrollDown` | `zoom_out`      | macOS, GNOME |

### Mouse

| bind                         | context  | action      | origin |
| ---------------------------- | -------- | ----------- | ------ |
| `Mod+BTN_LEFT` drag          | window   | `move`      | labwc, end-4 |
| `Mod+BTN_MIDDLE` drag        | window   | `move`      | end-4 |
| `Mod+BTN_RIGHT` drag         | window   | `resize`    | labwc, end-4 |
| `BTN_LEFT` drag              | border   | `resize`    | labwc |
| `BTN_LEFT` click             | window   | focus + raise | labwc |

## shell (end-4 illogical-impulse)

The profile comes from end-4's binds, which were Hyprland `global` shortcuts
(`quickshell:<name>`). On hecate each is a spawn of
`hecate-shell msg shortcut trigger|press|release <name>` through the shell's `shortcut`
IPC target ([shell.md](shell.md)); `hecate-shell msg shortcut list` prints every name.
Written below as `shell:<name>`. The profile lives in `nix/shell-binds.nix`
and lands in the config as `shell_binds` (between the base binds and yours),
so `hecate msg binds` shows each bind's layer.

| bind                         | action                                  |
| ---------------------------- | --------------------------------------- |
| `Super_L`, `Super_R` (hold)  | press/release `shell:workspaceNumber` (shows workspace numbers) |
| `Mod+V`                      | `shell:overviewClipboardToggle`         |
| `Alt+Tab` / `Alt+Shift+Tab`  | shell Alt+Tab switcher: `signal` `alt-tab-next` / `alt-tab-prev` |
| `XF86PowerOff`               | Settings › power (`signal` `power-button`); logind handles the button until it is changed there |
| `Alt_L`, `Alt_R` (release)   | `signal` `alt-tab-commit`: switch to the selected window (transparent) |
| `Alt+Escape`                 | `signal` `alt-tab-cancel`: close the switcher |
| `Mod+Period`                 | `shell:overviewEmojiToggle`             |
| `Mod+A`                      | `shell:searchToggle` (launcher)         |
| `Mod+Slash` / `Mod+Shift+Slash` | `shell:claudeAskToggle` / `claudeSessionsToggle` (Claude ask panel / sessions panel) |
| `Mod+F1`                     | `shell:keysToggle` (the cheat sheet: every bind, searchable) |
| `Mod+N`                      | `shell:sidebarRightToggle` (notifications, quick settings) |
| `Mod+Y`                      | `shell:notificationReply` (the reply line of the popup under the pointer, else of the newest that takes one) |
| `Mod+M`                      | `shell:mediaControlsToggle`             |
| `Mod+J`                      | `shell:barToggle`                       |
| `Ctrl+Alt+Delete`            | `shell:sessionToggle`                   |
| `Mod+Ctrl+T` / `Mod+Ctrl+Alt+T` | `shell:wallpaperSelectorToggle` / `wallpaperSelectorRandom` |
| `Mod+Escape`                 | `shell:settingsToggle` (the settings dashboard); while a game locks the pointer, hecate takes it first to release the lock (`gaming.release_pointer_lock`); while a remote program has the keyboard and pointer (RemoteDesktop, InputCapture), it takes them back |
| `Mod+T`                      | `shell:tailscaleToggle` (Ley's VPN page: Tailscale machines, exit node, `s` ssh) |
| `Mod+L`                      | lock (`hecate-shell msg lock activate`; works while locked) |
| `Mod+F` / `Mod+D`            | `toggle_fullscreen` / `toggle_maximize` (see conflicts) |
| `Mod+Shift+S`, `Print`       | `shell:regionScreenshot`                |
| `Mod+Print`                  | `shell:padCapture` (whole screen: a GameSir pad's Capture arrives as Super+Print) |
| `Mod+Shift+A`                | `shell:regionSearch` (Google Lens)      |
| `Mod+Shift+X`                | `shell:regionOcr`                       |
| `Mod+Shift+T`                | `shell:regionTranslate`                 |
| `Mod+Ctrl+Shift+T`           | `shell:screenTranslate`                 |
| `Mod+Shift+Q`                | `shell:regionAsk` (ask Claude about a region) |
| `Mod+Shift+R`, `Mod+Alt+R`   | `shell:regionRecord`                    |
| `Mod+Shift+C`                | `shell:regionPick` (colour picker)      |
| `Mod+Ctrl+R`                 | restart the shell (`systemctl --user restart hecate-shell`) |
| `Mod+Shift+N` / `B` / `P` / `M` | media next / previous / play-pause / mute |
| `Mod+Alt+M`                  | mic mute                                |
| `XF86AudioRaiseVolume` / `XF86AudioLowerVolume` | volume by the step in Settings › sound; `wpctl` does it when the shell doesn't answer |

end-4's app launchers (`Mod+E`, `Mod+X`, `Mod+I`, ...)
are left out of the shell profile; apps are personal.

Not bound, because the shell has no such shortcut: `Mod+Tab` (the workspace
overview is off on hecate for now), `Mod+Ctrl+Shift+D` and `Mod+Ctrl+P`.

Settings › keybinds changes any of these without touching Nix (see
[shell.md](shell.md#config)).

## overview

While the overview (`Mod+W`) is open it takes the keyboard; only binds with
`allow_when_locked`, binds to `toggle_overview` or `workspace`, and VT
switches still fire. A layer surface with the keyboard to itself (a polkit
prompt, the launcher) closes it. Touch and pen taps pick a window like a
click. See
[config.md](config.md#window-overview).

| key                          | does                           |
| ---------------------------- | ------------------------------ |
| arrows                       | move the selection             |
| `Return`                     | focus the selected window      |
| `Esc` / `Mod+W`              | close, focus back where it was |
| typing / `BackSpace` / `Ctrl+U` | filter by app and title / delete a character / clear |
| `Page_Up` / `Page_Down`      | previous / next workspace (stays open) |
| `Shift+Page_Up` / `Shift+Page_Down` | move the selected window to the previous / next workspace |
| left click / middle click    | focus a window / close it      |
| drag onto the strip          | move the window to that workspace |

## snap picker

While the picker (`Mod+S`) is out it takes the keyboard and the pointer. A layer
surface with the keyboard to itself, the lock and the overview close it. Binds
with `allow_when_locked` (locking, volume, brightness, media) work meanwhile;
other binds don't. See [config.md](config.md#snap-layouts).

| key                          | does                           |
| ---------------------------- | ------------------------------ |
| `Left` / `Right`             | previous / next layout         |
| `1` to `4`                   | put the window in that zone of the layout |
| `Tab` / `Shift+Tab`          | next / previous zone           |
| `Return`                     | put the window in the picked zone |
| `Esc` / `Mod+S`              | close, the window stays where it is |
| click or tap a zone / outside | put the window there / close   |

## window menu

A right click on a window's frame, `Alt+Space`, or an app that asks for it. Each
row names the key that does the same without the menu. Keys without a modifier
are the menu's while it is out; binds with one still work and close it, volume
and commands leave it. The lock, the overview, the snap picker and a layer
surface with the keyboard to itself close it.

| key                          | does                           |
| ---------------------------- | ------------------------------ |
| `Up` / `Down`, `Tab`, wheel  | move                           |
| `Home` / `End`               | first / last row               |
| `Return` / `Space`           | do it                          |
| `Right` / `Left`             | open / leave the list beside it (workspaces, screens) |
| a letter                     | the next row that starts with it |
| `1` to `9`                   | in the workspace list: that workspace |
| `Esc` / `Alt+Space`          | back out of the list beside it (`Esc`), close |
| click or tap a row / outside | do it / close                  |

## Conflicts

Between base (labwc + niri), the shell profile and your niri personal binds.
Resolution in the last column, **agreed in round 3**.

| bind | niri / base | end-4 shell | your niri personal | decision |
| ---- | ----------- | ----------- | ------------------ | -------- |
| `Mod+J/K/L/M` | focus left/down/up/right | bar / OSK / lock / media | | **shell**; directional focus stays on the arrow keys |
| `Mod+Shift+J/K/L/M` | niri: focus output (base: arrows only, plus `Shift+L` suspend) | `Shift+L` suspend, `Shift+M` mute | | base keeps `Shift+L` suspend (same as end-4); **shell** adds `Shift+M` mute |
| `Mod+F` | maximize | fullscreen (`Mod+D` = maximize) | | **shell**: `F` fullscreen, `D` maximize. `Mod+Shift+F` stays fullscreen too |
| `Mod+D` | | maximize | launcher | **shell** (launcher is `Mod+A` now) |
| `Mod+G` / `Mod+Shift+G` | always-on-top / omnipresent | widget overlay | | **shell**; those moved to `Mod+Alt+Space` / `Mod+P` |
| `Mod+Shift+R` | height preset | region record | | **shell**; height preset moved to `Mod+Semicolon` |
| `Mod+Ctrl+R` | reset size | restart shell | | **shell**; reset moved to `Mod+Apostrophe` |
| `Mod+Shift+C` | (was reload) | colour picker | | **shell**; reload moved to `Mod+Ctrl+Alt+R` |
| `Mod+A` | (niri overview, dropped) | launcher | | **shell** |
| `Mod+N` | | right sidebar | notification history | **shell** (same intent) |
| `Mod+V` | | clipboard | clipboard | **shell** (same intent) |
| `Mod+S` | snap picker | Hyprland scratchpad | `hyprcap` screenshot | **personal** still wins over the snap picker; `Mod+Shift+S` and `Print` take the same screenshot |
| `Mod+B` | | left sidebar (alias) | browser | **personal** (drop the alias, `Mod+A` remains) |
| `Mod+X` | | text editor | session menu | **personal**: `shell:sessionToggle` |
| `Mod+T` | | terminal | file manager | **shell** (Tailscale, Ley's VPN page); a personal bind still wins |
| `Mod+E` | | file manager | editor (codium) | **personal** |
| `Mod+I` | workspace prev | settings app | | **base** (`Mod+I` workspace prev); settings via `Mod+Escape` |
| `Mod+C` | center window | VS Code | | **base** (your editor is on `Mod+E`) |
| `Mod+Backspace` | | | lock | **personal**, alongside `Mod+L` |

## Your personal binds (example, not defaults)

| bind | action |
| ---- | ------ |
| `Mod+Return` | `spawn kitty` |
| `Mod+B` / `Mod+E` | `zen-beta` / `codium` |
| `Mod+S` | `shell:regionScreenshot` |
| `Mod+X` | `shell:sessionToggle` |
| `Mod+Backspace` | `loginctl lock-session` |

The Noctalia binds from your niri config (`noctalia-shell ipc call ...`)
are replaced by their end-4 equivalents above.

A bind can also tint a window's border, which is an action like any other:

```toml
[binds]
"Mod+G" = { border_tint = "gold" }
```

See [ipc.md](ipc.md#border-tints) for the colours and the timed form.
