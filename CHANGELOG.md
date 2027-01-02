# Changelog

## Unreleased

- Everything is set in Cantrip, a pixel font of our own in place of IBM VGA 8x16: the same 8x16 cell, with a
  bold of the same width, an italic and a bold italic, and every Hungarian and Polish accent. Letters it
  doesn't have (Greek, Cyrillic, Japanese, signs such as ≤) come from Unifont, on the same grid, in bold and
  italic text too.
- The launcher deals tarot cards: the best match large in the middle, with its icon dithered to the haiiro
  palette, and the last five apps when nothing is typed. `←` and `→` go along the cards, `↓` deals an app's
  own actions (that was `→`), Tab goes to files and the web, and the prefixes are small cards along the foot.
- Steam's own "Check for updates" can update the system
  (`programs.hecate.gaming.steamSession.update`): checked and installed for the next restart, without
  a password, with Steam's progress bar. The shell then asks to restart, over Steam, for the pad, the
  keyboard and the mouse (`hecate-shell msg restart ask`).
- Steam in gamescope starts again. The compositor disconnected gamescope when Steam's window set its
  icon, since gamescope frees the picture before the icon.
- An app that dies with its window icon still set, as Hytale does, no longer takes the session with it.
- A game that is too busy to read the mouse for a while is no longer disconnected for it.
- A crash of the compositor is written to the journal with where it happened (`journalctl -t hecate`).
- Lectern, `hecate-lectern`: a PDF viewer with pages, search, notes, marks and forms. It opens PDF files only.
- Satchel enters an archive that another program opens with it, instead of only pointing at it.
- Seance, `hecate-seance`: hecate's own terminal, with its settings in Settings › terminal and in
  `programs.hecate.seance.settings`. It is the default terminal where nothing names
  another; a shell config that still has the old default `kitty -1` opens it too.
- Notices for a nearly full disk, a drive that reports a fault, a crashed program and a network
  that wants a sign-in first (click the notice to open its page). Each can be switched off
  (`health.disk`, `.drives`, `.crashes`, `.portal`; Settings › general).
- The night light can go from sunset to sunrise where the weather city is (`sunset.follow`, off
  by default; needs the weather on).
- An app's window opens where it was last time, at the size it had. `placement.remember = false`
  turns that off. Window rules win over it.
- Apps that support xdg-session-management get their windows back where they were, after a crash
  also on their workspace.
- Settings › startup apps can open the last session's apps again at login. Off by default
  (`startupApps.reopen`).
- The session menu shows your picture and name.
- The updater lists Flatpak apps and device firmware beside the system, each with its own update.
  An app whose new version asks for more, or that another app has replaced, waits for its own yes,
  and so does firmware, which can't be taken back. The question shows everything that is asked for,
  and its yes wakes only once all of it has been on screen. It says when a firmware install can
  lock an encrypted disk, and shows what a device asks you to do while it is written. The bar
  counts all three.
- Scry shows font files (ttf, otf and collections): sample sizes drawn by the file itself, every
  glyph, your own line, three backgrounds and what the font covers. Satchel's preview shows them
  too. Font files are read and drawn in a separate process with limited memory and time, so a
  broken or hostile one can't take Scry or Satchel with it.
- Login screen: a name that isn't on the list can be typed ("other…"), an expired password can be
  changed, the screens turn off after a while, an accessibility list sits in the corner, and the
  users have their pictures. Settings › login screen has the list of users and the time for the
  screens.
- Login and lock screen: a caps lock warning, the on-screen keyboard for a touchscreen or a pad,
  and your picture and name. On small screens and with larger text the clock makes room for the
  password.
- IPC event `CapsLockChanged`.
- Settings has a privacy page: who listens, watches or records right now, with mute and stop; what
  each app was allowed (screen sharing, remote control, the camera, shortcuts, background,
  location and the rest), with forget, which takes it out of the portal's permission store so the
  app has to ask again; and the clipboard history and the list of recent files, with how long
  they are kept and a button to forget them.
- The clipboard history can be told to keep nothing (`clipboard.keep`), to keep what apps mark as
  secret too (`clipboard.skipSecrets` off) and to forget what isn't pinned when the screen locks
  (`clipboard.forgetOnLock`). The defaults are what it did before.
- The shell package no longer brings `pavucontrol`; Settings › sound does its work. A config with
  `apps.volumeMixer = "pavucontrol"` still tries to run it: install it yourself or drop the line.
- Snap layouts: drag a window to the top edge, or press `Mod+S` (`snap_picker`), and pick a zone of
  a layout. A dashed frame shows where a dragged window will land, also at the edges and corners.
  Snapped neighbours resize together when you drag the edge they share. `snapping.layouts`,
  `.edges` and `.resize_together` turn each part off.
- A window dropped at a screen's edge lands on the screen the pointer is on, not the one that
  holds most of the window.
- Window menu: a right click on a window's frame, or `Alt+Space` (`window_menu`), lists what can be
  done with the window and the key for each. Apps that ask for the menu get it too.
- Alt+Tab, the snap picker and the window menu follow the shell's larger text and stronger contrast.
- Window list in the bar (Settings › bar, off by default): an icon for each app with a line for each
  window, pinned apps, unread counts, and a menu with the app's own actions.
- The launcher runs an app's own actions (a new private window, say): `→` lists them under the app,
  and typing an action's name finds it. Terminal apps keep arguments with spaces whole.
- `gesture_binds` gives touchpad swipes and pinches an action; four fingers up open the overview.
  Four-finger swipes no longer reach apps unless that bind is `"none"`.
- `hot_corners` runs an action when the pointer goes into a corner of the screen. Off by default.
- Settings › default apps picks what opens links, mail, folders, archives, text, documents,
  pictures, video and music. Settings › startup apps turns login programs on or off and adds
  installed apps. Satchel and Crossroads now share one `mimeapps.list` reader and writer with
  them.
- Settings has a keyboard page (layouts and variants, a layout per window, Caps Lock, Compose,
  other xkb options, key repeat, num lock), a mouse page that also covers the touchpad, swipes and
  single devices, and a tablet and touchscreen page (screen mapping and calibration).
- Accessibility, all off by default (`[accessibility]`, see `docs/config.md`): a screen zoom that
  follows the pointer, the text cursor and the focus (`Mod+Alt+8`, `Mod+Alt+=`, `Mod+Alt+-`,
  `Mod+Alt` and the wheel), colour filters for three kinds of colour blindness, grey and inverted,
  and sticky, slow, bounce and mouse keys. All of it works on the lock screen. Actions
  `toggle_zoom`, `zoom_in`, `zoom_out`, `zoom_to`; IPC event `AccessibilityChanged`. The shell has
  Settings › accessibility for them, and the bar shows what sticky keys hold down.
- `cursor.hide_after_ms` works; it was read and ignored. `cursor.hide_while_typing` is new.
- `allow_when_locked` and `allow_when_inhibited` work on wheel binds too.
- Settings › notifications: popups, sound, lock screen and mute per app, do not disturb by the
  clock, the corner popups come up in. Popups can take a reply (`Mod+Y`), and the bar says how
  many the quiet holds back.
- The lock screen names the apps that sent something instead of only counting. A config file that
  already has `lock.notifications` keeps it.
- Urgent notifications pop up over a fullscreen window too.
- A window whose screen is unplugged or switched off moves to one that is left, and goes home when
  its screen is back, unless you moved it meanwhile. With `global` workspaces it used to stay where
  no screen shows it; with `per_output` ones minimized windows came up and full-screen ones kept the
  old size.
- Changing `workspaces.scope` keeps every window on its screen and minimized ones minimized. With
  `per_output` workspaces a screen that comes back shows the workspace it showed, and windows sent to
  another screen fit it and keep their spot.
- A window goes back to its half of the screen after full screen if it was snapped, and to its own size
  if it was unmaximized while full screen.
- A notification that updates its progress no longer counts as unread again, and pictures of
  notifications that are gone are deleted.
- Layer rule `no_input_method`: keep input methods away from what is typed into a layer. The shell's
  password dialog uses it.
- Layer rule `no_capture`: leave a layer out of screenshots and shared screens. The shell's share
  and region pickers use it, so the share picker's previews no longer show the picker.
- The lock is confirmed once every monitor shows it, or after a second, and `LockChanged` waits
  for the same, so the shell doesn't sleep the computer with the desktop still up. Nothing being
  dragged crosses it, and no drag starts under it.
- An input method's popup sits below the text cursor, above it near the bottom edge, and stays on
  the screen; in the launcher and other layers too.
- The click that gives a game its pointer lock back no longer reaches the game.
- A menu opened with an old press shows without a grab, one opened by touch gets its grab, and a
  tap or a pen outside closes it. An app you switched away from can't take the keyboard back with
  a menu, and a menu that is refused no longer closes another app's.
- `keyboard.layout_scope = "window"` and an input device's `scroll_factor` do what they say; both
  were read and ignored. `click_method = "none"` no longer means button areas.
- A reload applies a changed `numlock`, keeps the current layout, caps lock and num lock through any
  other keyboard change, and gives a device its default back when a setting is removed.
- Alt+Tab no longer redraws the screens while it waits to appear, and forgets old titles.

- Window rules: `tag` and `is_x11` match the windows they name. Until now a rule with either one
  alone matched every window. `sandbox_engine` takes a glob, as the docs said, and `border.style`
  and `border.label` in a rule do something. `hecate msg pick` shows a window's tag.
- New protocols: pointer-warp, alpha-modifier, xdg-toplevel-icon (drawn in Alt+Tab),
  xdg-toplevel-tag, xdg-dialog (the hint is only stored), xdg-system-bell (the bell marks the
  window urgent), wl_fixes, and wlr-virtual-pointer, which sandboxed clients don't get and which
  does nothing while the session is locked.
- `docs/protocols.md` lists every global by name, with what a sandboxed client sees, and a test
  compares it with the registry. `hecate msg protocols` no longer names dmabuf where it isn't
  offered, and names explicit sync and DRM leases where they are.
- `Mod+T` opens the shell's settings on Ley's VPN page (Tailscale), and closes it there; `s` on a
  tailnet machine's row opens `ssh <its MagicDNS name>` in the terminal.
- A virtual output is no monitor for output profiles: adding one for a stream no longer puts
  another profile in force under the monitors, and `output-profiles save` leaves it out.
- `notify_activity` (the shell's pad) no longer lights the monitors while a virtual output added
  with every monitor off is streaming; the pad may be the stream's own.
- haiiro templates for zellij (`nix/haiiro/zellij/haiiro.kdl`: the themes `haiiro` and
  `haiiro-legacy`) and starship (`nix/haiiro/starship/starship.nix`: the `@ ~/path » ` prompt
  line). The module doesn't install them; see `docs/nix.md`.
- `hecate msg output-virtual add|remove|list` and the `output_virtual` IPC request, with a
  `virtual` object on `Output`: the interface for virtual outputs (outputs with no monitor, for
  streaming). Virtual outputs are drawn on a timerfd clock at the requested rate, listed by
  wlr-output-management (disabling one removes it), and always On for wlr-output-power and
  `power-off-outputs`. A plain wlr-screencopy `copy` on one is queued and answered at the next
  tick, damage or not, so a stream's pace follows the output's clock (up to one frame of
  latency); `captured_ms_ago` reports the last request. See `docs/ipc.md`.
  A virtual output added while every monitor is off takes over all windows (hidden workspaces
  and minimized ones too) and keeps the pointer on itself; removing it puts every window,
  workspace and the pointer back exactly. Added with a monitor on, it is just an extra output.
  Sunshine's absolute mouse moves the pointer on the streamed virtual output, never on a dark
  monitor. Windows go back relative to where their monitor is now (one unplugged and added
  again meanwhile lands elsewhere), wait on another monitor while theirs is gone, and wait for
  the first output added when none is left; a monitor added during a takeover stays off, and
  virtual outputs move right to make room for it. Names a monitor could get (`DP-3`) are
  refused.
- After `power-off-outputs`, only physical input wakes the outputs (a key, button, touch,
  wheel, touchpad gesture or pen coming into proximity, or 10 units of pointer motion within a
  second); uinput devices (Sunshine, ydotool) never do. A physical wake removes the virtual
  outputs added while every monitor was off; one added with a monitor on stays.
- Powered-off outputs no longer answer frame callbacks on every redraw (an animated layer on
  a dark monitor spun as fast as it could); their surfaces get the 1 s fallback, layers and
  lock surfaces included.
- `per_output` workspaces: unplugging the last monitor no longer drops its windows; the next
  output added takes them.
- wlr-screencopy: a damage-tracked copy of one output no longer holds back copies of another
  output queued after it on the same manager.
- hyprland-toplevel-export-v1 is gone. Nothing uses it since the native shell, and it let any
  client copy a window without showing in `capture-sessions`, so the bar's capture mark and
  Lens never saw it. Window captures go through ext-image-copy-capture, which they list.
- A grabbing popup opened beside another client's grabbing popup (not nested in it) now ends
  the old grab instead of killing the client with `not_the_topmost_popup`.
- The shell's bar no longer dies with "Protocol error 2 on object wl_surface" when the pointer
  moves between tray icons or a tray menu opens: a popup waits until the one it replaces is
  gone. The bar's right group (tray, updates, layout...) sits at the right edge again.

- Games' pointer locks: a `pointer_lock = "allow" | "deny"` window rule decides whether a window
  may lock or confine the pointer, and `gaming.release_pointer_lock` (Mod+Escape) frees the
  pointer from an active lock until the next click in that window, even while the game inhibits
  shortcuts. The keys are taken only while a lock is active, so Mod+Escape still opens the
  shell's settings otherwise. Also the `release_pointer_lock` action; `msg gaming` and
  `msg rules` show the rule and a pending release.

- A window overview, `toggle_overview` on `Mod+W`: every window of the workspace in a live
  grid, drawn by the compositor. Arrows, `Return`, a click or typing to filter pick one; an
  `x` or a middle click closes one; a workspace strip on top switches workspaces and takes
  windows dropped on it. `[overview]` (`gap`, `dim`, `strip`), `animations.overview`
  (pixelate in the haiiro look) and an `OverviewChanged` event. See
  `docs/config.md#window-overview`.

- The desktop widgets can be locked to one monitor (Settings → desktop → desktop widgets,
  `background.widgets`); an unplugged choice falls back to the first monitor.
- Desktop widgets have a free style, straight on the background with no window, and it is the
  default. `background.widgets.form` (Settings → desktop → desktop widgets → widget style) picks
  free or windows for all of them; a right-click on one widget's label switches just that one,
  saved under `forms` in `desktop-widgets.json`. See `docs/shell.md` and
  `docs/config.md#desktop-widgets`.
- Docs for the haiiro shell: the look and its config (`docs/config.md#haiiro-look`), the blob
  background's keys and IPC, border tints in the IPC and as a bind (`docs/ipc.md`,
  `docs/keybinds.md`), the optional Claude and Apple services (`docs/shell.md`), the nix outputs
  (`docs/nix.md`), and the new `docs/hecate-mcp.md`.
- Claude and every Apple service (AirPods, iCloud Drive, Cider) are off by default, and
  switching Claude off stops all of it, the hourly brief included. Every `claude -p` the shell
  starts runs isolated from the user's Claude Code setup.
- Fixed haiiro templates for kitty, foot, GTK, Qt and fontconfig's `monospace`
  (`shell.theming.apps`, `nix/haiiro/`); the wallpaper theming dotfiles (matugen,
  kde-material-you-colors, Kvantum, kitty, foot) are gone from `shell.dotfiles`.
- Do-not-disturb holds every toast back except the sessions panel's permission toast.
- iCloud contacts show in the launcher's search.
- `hecate-mcp`, a read-only MCP server for hecate (windows, workspaces, outputs, notifications,
  screenshots), with `windows`, `tint` and `notify` permissions that are off by default.
  Exported as `packages.hecate-mcp`.
- `border_tint` is a window field in `windows` and an action: `hecate msg tint gold`, or bind it.
- Snapping counts the border: a window snapped to an edge or corner keeps its border inside
  the usable area and clear of the other half, and edge resistance lines windows up border to
  border, instead of the border sitting under the bar or on top of the next window.
- Login splash (`splash.enable`, on with the bundled shell): the desktop as it was when the
  session last locked or ended (wallpaper and shell, no windows) covers the screen from the
  first frame until the shell is up, then fades out, instead of a bare screen while it starts.
- The screen no longer goes dark between compositors: no output reset at startup, and the last
  frame left up at exit, so with hecate-greetd a login goes from the login screen straight to
  the session (and back at logout). `splash.save = false` shows the pictures without writing
  any, for the login screen after a logout. The pictures are decoded on threads from startup,
  alongside the GPU and outputs coming up, not on the main thread before the first frame. The
  log (now also in the journal, `journalctl -t hecate`) says, per output, whether the first
  frame flipped onto the mode already on screen or needed a modeset, and why a splash wasn't
  shown.
- A session no longer comes up without its shell after one that ended uncleanly: the shell's
  unit kept restarting against the old, gone display until systemd stopped trying, and then
  refused to start it again. hecate resets failed user units before starting the session.
- Logging out stops the shell: `hecate msg exit` stops `graphical-session.target`, not just
  `hecate-session.target`, so the shell (part of the former) no longer survives the
  compositor and crashes, restarting every second, until systemd gives up. Those restarts
  competed with the login screen and the next session for the CPU and GPU.
- SIGTERM and SIGINT end the session like `hecate msg exit` (snapshots saved, units stopped,
  the last frame left on screen) instead of killing hecate, which dropped its framebuffers
  and left the screen dark: greetd sends SIGTERM to a login screen still up 5 s after a
  login, systemd to the session at shutdown.
- `splash.hold` (on by default): an output whose first frame would only be the splash, the
  picture the previous compositor left on screen, isn't flipped at all while the shell starts.
  The first flip comes with the first real change, the splash fading once the shell is ready
  (at most 5 s later), so a login from hecate-greetd changes nothing on screen until the
  desktop is there. Only onto a state that needs no modeset.

## 1.0.0

The first release: phases 0 to 6 of [docs/PLAN.md](docs/PLAN.md).

### Compositor

- Stacking window management: focus and raise policies, snapping to edges and corners with
  resistance, width and height presets, placement policies, window rules, margins and
  regions, minimize, maximize (both, horizontal, vertical), fullscreen, always on top/bottom,
  omnipresent windows.
- Workspaces per output or global, a fixed number or created as needed, named, with
  back-and-forth.
- Borders with per-corner radii that clip window contents; server-side decorations.
- Animations: windows open, close (from a snapshot) and move; border colour fades;
  workspace switches slide; layer surfaces open and close per layer rule (slide from an
  edge, fade, pop in). Cubic-bézier curves, a global slowdown, per-window opt-out.
- Blur: dual Kawase behind layer surfaces per rule, with `xray` (wallpaper only, cached)
  and `ignore_alpha`; ext-background-effect for windows that ask, clipped to their corners.
- While locked, the keyboard always rests on a lock surface: when the focused monitor drops
  off (a DisplayPort monitor in deep sleep), the keyboard moves to another monitor's lock
  surface instead of going nowhere until it reconnects, and clicking a monitor focuses its
  lock surface. Commits that block for over half a second (a waking monitor's modeset) are
  logged.
- Activation requests (xdg-activation tokens from launchers such as Nautilus or Steam) for a
  window that hasn't mapped yet take effect when it maps, instead of switching the output to
  a workspace that doesn't exist and leaving it blank.
- hyprland-toplevel-export-v1, QuickShell's only way to capture a window: window previews in
  the shell's overview, Alt+Tab switcher and screen sharing picker.
- A `signal` action posts a named event on the IPC event stream; windows in IPC carry
  `focus_serial` (most recently used order). Transparent hold binds now run their
  `on_release` action (it never fired).
- Session lock: layer surfaces whose rule sets `show_when_locked` stay visible under the lock
  screen (never receiving input), which is how the bundled shell shows its blurred wallpaper
  and clock there.
- DRM/KMS with libseat and VT switching and multiple outputs, a winit backend for nesting
  and a headless one for tests.

### Protocols

xdg-shell, xdg-decoration, layer-shell, session-lock, foreign-toplevel (wlr and ext),
ext-workspace, wlr-screencopy, ext-image-copy-capture (outputs and toplevels),
wlr-output-management, wlr-output-power-management, wlr-gamma-control, hyprland-focus-grab,
ext-background-effect, tearing-control, content-type, drm-syncobj, fifo, commit-timing,
drm-lease, pointer constraints and relative pointer, idle notify and inhibit, data control,
fractional scale, text-input and input-method, tablet, pointer gestures, virtual keyboard.

### Gaming

xwayland-satellite started on demand, VRR with fullscreen windows, tearing per window rule
or content type, direct scanout, `hecate msg gaming` and `hecate msg frames`.

### Input

libinput settings per device (`*`, `type:touchpad`, `type:pointer`, `type:touch`,
`type:tablet`, or a device name), touch screens, touchpad gestures with three-finger
workspace swipes, drawing tablets, keyboard layouts per window or global.

### Tools

`hecate msg` with niri-shaped JSON, window identification (`pick`, `identify` with labels,
`rules`, `tree`, `keys`, `watch`), runtime config overrides (`hecate msg set/unset`),
`hecate validate`, `hecate check`, shell completions and a JSON Schema for the config.

### Shell and Nix

- Login screen support for [hecate-greetd](https://github.com/Kex1016/hecate-greetd): the
  lock screen runs on a greetd context with a user and session picker, the shell shares
  its look (config, colours, wallpapers, avatar, monitor layout, keyboard and mouse) with
  the greeter through `hecate-greetd sync`, and Settings → hecate-greetd sets the style
  (as the lock screen, centered shape or blurred), wallpaper and status line.
- The bundled end4-pC shell (illogical-impulse), patched for hecate: compositor backend,
  shortcuts over IPC, keybind cheat sheet from `hecate msg binds`, game mode through
  runtime overrides, a hecate settings page (windows, focus, effects, displays with a
  drag-to-arrange map, mouse, idle, app theming), a wallpaper per monitor, an image picker
  for the Custom Image and Image Card desktop widgets, Boot Windows in the session menu,
  idle lock, screens off and sleep, app colour templates (foot, kitty, your own, with a
  theming editor in the shell), and a
  screen sharing picker with live previews of screens and windows, and an Alt+Tab switcher
  in most recently used order with live window previews. On CakeOS, the update check follows
  upstream CakeOS and updates run in the shell's own updater.
- Flake with the `hecate` and `hecate-shell` packages, a NixOS module (`programs.hecate`,
  with `shell.enable` for the system services the shell needs) and a Home Manager module
  (`wayland.windowManager.hecate`: config as Nix, validated at build time, the shell's
  keybind and layer-rule profiles, its dotfiles and user service).
- Theming from the wallpaper without Plasma: GTK (adw-gtk3 + matugen), Qt (KDE platform
  theme, Darkly, the colour scheme applied through kdeglobals), hecate's border colours, and
  Papirus with folders in the wallpaper's colour.
- Tests: unit and headless integration tests with real Wayland clients, pixel tests on
  Mesa llvmpipe, and NixOS VM tests that boot hecate with a QuickShell bar and with the
  full shell from Home Manager.

### Performance

- Layer rule patterns are compiled once, not for every layer surface on every frame: with the
  bundled shell's rules that took ~9 ms a frame, so dragging stuttered at high refresh rates.
- Direct scanout uses the primary plane (fullscreen windows) and the cursor plane only, sparing
  a test-only atomic commit per element per frame.
- `hecate msg frames` splits render time into building the scene, drawing it and queueing it.
- Interactive resizes send a new size only once the client has drawn the previous one.
- The shell shows its wallpaper and bar as soon as they are built (about 2.7 s instead of
  4.1 s to the bar in a headless test). Upstream hid both until the lock screen confirmed no
  startup lock was due, which never happened once the lock panel loaded after the config, so
  every start waited out a 3 s fallback timer on a bare screen with only the rounded corners.
  Panels now load in the background between frames, the visible ones first, instead of all
  at once on the UI thread.

### Known limitations

- Outputs that only a secondary GPU can drive are skipped.
- Tearing is tracked and reported, but this Smithay version can't do async page flips, so
  frames still wait for vblank.
