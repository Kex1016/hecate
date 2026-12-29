# NixOS / flakes

First-class target: install, run and fully configure hecate **and the
bundled shell** on NixOS from this repo's flake, with config written as plain
Nix attrsets.

## flake.nix outputs

```
packages.<system>.default        hecate (compositor + `msg` CLI)
packages.<system>.hecate-shell   the shell (`hecate-shell`), wrapped with the tools it runs and its fonts
packages.<system>.hecate-shell-native   the native shell binary on its own
packages.<system>.hecate-ocr     the screen translator's OCR (`hecate-ocr`, PaddleOCR on ONNX Runtime)
packages.<system>.hecate-ocr-models   the PaddleOCR models it reads with (fixed-output fetches)
packages.<system>.hecate-memento   Memento, the screen recorder the shell runs (GStreamer, VA-API or x264)
packages.<system>.hecate-lens    Lens, the capture library and CLI
packages.<system>.hecate-crossroads   Crossroads, the portal service
packages.<system>.hecate-satchel, hecate-scribe, hecate-scry, hecate-wisp   the apps: Satchel (files), Scribe (editor), Scry (viewer), Wisp (processes)
packages.<system>.hecate-wisp-helper   Wisp's helper
packages.<system>.hecate-lectern, hecate-lectern-helper   Lectern, the PDF viewer, and its helper
packages.<system>.hecate-seance   Seance, the terminal (`hecate-seance`), on libghostty-vt
packages.<system>.hecate-deps, hecate-shell-deps, hecate-ocr-deps, hecate-workspace-deps
                                 crane's dependency builds: compositor, native shell, OCR, whole workspace
overlays.default                 pkgs.hecate, pkgs.hecate-shell
nixosModules.default             programs.hecate
homeManagerModules.default       wayland.windowManager.hecate
devShells.<system>.default       rust toolchain, rust-analyzer, deps, wayland-info, foot, xwayland-satellite
checks.<system>.*                hecate, hecate-shell, hecate-shell-native, hecate-ocr, clippy, fmt, test, shell-claude-bridge,
                                 hm (Home Manager build with the shell, config validated), keybind-docs, vm,
                                 vm-native-shell, vm-gamepad, vm-steam, vm-session, vm-decky, vm-passwd,
                                 vm-scribe-helper, vm-wisp-helper, vm-portal-services, vm-desktop-gaps
formatter.<system>               nixfmt
```

Systems: `x86_64-linux`, `aarch64-linux`.

Inputs: `nixpkgs` (unstable), `crane` (incremental Rust builds, cached deps) and
`home-manager` (only for the `hm` check; it follows `nixpkgs`). The shell is the
`hecate-shell` crate in this workspace (see [shell.md](shell.md)). No flake-utils; a small
`forAllSystems` helper is enough.

## Package

- `nativeBuildInputs`: `pkg-config`, `makeWrapper`.
- `buildInputs`: `libinput`, `libxkbcommon`, `libgbm`, `libdrm`, `udev`,
  `seatd` (libseat), `wayland`, `pixman`, `libdisplay-info`.
- Wrapped with `--prefix PATH : ${xwayland-satellite}/bin` (satellite
  itself brings `xwayland`). EGL/GBM drivers come from
  `/run/opengl-driver` via `hardware.graphics`.
- Installs `share/wayland-sessions/hecate.desktop`,
  `share/xdg-desktop-portal/hecate-portals.conf`, `share/systemd/user/hecate-session.target`
  and the config's JSON Schema at `share/hecate/config.schema.json`;
  `passthru.providedSessions = [ "hecate" ]`.
- Installs shell completions (bash, zsh, fish) generated at build time (`hecate completions`).
- `meta.mainProgram = "hecate"`, `meta.license = lib.licenses.gpl3Plus`.

## NixOS module: `programs.hecate`

```nix
{
  imports = [ inputs.hecate.nixosModules.default ];
  programs.hecate.enable = true;
}
```

Does:

- `environment.systemPackages = [ cfg.package ]`
- `services.displayManager.sessionPackages = [ cfg.package ]`
- `hardware.graphics.enable = true`
- `security.polkit.enable = true`, `programs.dconf.enable = true`
- `xdg.portal`: enable, `extraPortals = [ hecate-crossroads xdg-desktop-portal-gtk ]`,
  `configPackages = [ cfg.package ]`. The shipped `hecate-portals.conf`:
  `default=hecate;gtk` (Crossroads first: Settings, Inhibit, Notification, AppChooser, Access,
  GlobalShortcuts, Background, Wallpaper, `ScreenCast` and `Screenshot` through Lens, and
  `RemoteDesktop`, `InputCapture` and `Clipboard` through hecate's EIS server),
  `Secret=gnome-keyring`, `Print` and `Email` from GTK.
  (`xdg-desktop-portal-gnome` won't work: it needs Mutter's D-Bus
  screencast API, which niri emulates and we don't.)
- Optional `programs.hecate.shell.enable`: system-side needs of the
  bundled shell (PAM service for its lock screen, geoclue2, i2c for ddcutil,
  upower, NetworkManager, ydotool, fonts). Pairs with the HM option.
- Optional `programs.hecate.gaming.enable`: `hardware.graphics.enable32Bit`,
  `programs.gamescope.enable`. Kept small; you already configure Steam and
  gamemode in `generic/system/gaming.nix`.
- Optional `programs.hecate.gaming.steamSession.update`: what Steam's "Check for updates" in
  `hecate-steam` runs. `check` (a program: exit 0 update, 7 none), `unit` (a oneshot system unit that
  installs it for the next start, never into the running system; allow the user to start it with a
  polkit rule), `log` and `begins` for the progress bar. Unset, Steam finds no updates.

## Home Manager module: `wayland.windowManager.hecate`

```nix
{
  wayland.windowManager.hecate = {
    enable = true;
    settings = { /* plain attrset, see config.md */ };
    systemd.enable = true;
  };
}
```

Options:

- `settings`: type `(pkgs.formats.toml { }).type`, i.e. any attrset that
  serialises to TOML. Merges across modules like any NixOS attrset, so a
  host module can override or add binds from a shared module.
- `extraConfigFiles`: list of paths added to `include`.
- `package`: used for validation and `systemd` paths.
- `systemd.enable` (default true): creates `hecate-session.target`
  (`BindsTo=graphical-session.target`, `Wants=graphical-session-pre.target`)
  so shells and daemons run as user services (the bundled shell does this
  automatically, see below).
- `systemd.variables`: env vars imported into the activation environment
  at startup (default: `WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP
  XDG_SESSION_TYPE HECATE_SOCKET NIXOS_OZONE_WL`).

Does:

- Writes `xdg.configFile."hecate/config.toml"` with `pkgs.formats.toml`.
- Validates it at build time: the generated file is passed through
  `hecate validate`, so a typo fails `home-manager switch` / `nixos-rebuild`
  instead of breaking login.

### Typing

v1 uses the freeform TOML type plus build-time validation (cheap, always in
sync with the compositor). After v1, generate fully typed Nix options with
descriptions from the JSON Schema, like niri-flake's typed `settings`,
so `nixos-option` and editor completion work in Nix too.

### Seance

`nix/seance-module.nix` is the Home Manager module `programs.hecate.seance`: it installs Seance and writes
`~/.config/hecate-seance/defaults.toml` from `programs.hecate.seance.settings`. The file the shell's
Settings › terminal writes wins over it. The keys are in [config.md](config.md#seances-own-settings).

## Haiiro fonts and hecate-mcp

- `packages.<system>.haiiro-fonts` (from `nix/fonts.nix`): IBM VGA 8x16,
  Jacquard 24 and GNU Unifont, with their fontconfig fallback order.
  `programs.hecate.fonts.enable` (NixOS) installs them system-wide. The Home
  Manager module adds them to the shell's font fallbacks.
- `packages.<system>.hecate-mcp`: the MCP server alone, with `grim` and
  `notify-send` on its `PATH`. See [hecate-mcp.md](hecate-mcp.md).
- `packages.<system>.hecate-ocr` (from `nix/ocr.nix`): `hecate-ocr [--lang <iso>] [--text]
  <image|->`, the screen translator's and region tool's OCR. It links nixpkgs' `onnxruntime`
  (the `ort` crate with `ORT_LIB_LOCATION`, nothing downloaded at build time) and has the
  models' directory (`hecate-ocr-models`, `nix/ocr-models.nix`: PP-OCRv6 small, and the
  PP-OCRv5 Korean, Cyrillic, Arabic, Thai and Devanagari recognizers, about 74 MB) baked in;
  `HECATE_OCR_MODELS` overrides it at run time.
- `wayland.windowManager.hecate.shell.blobs.resume` (default
  `/run/hecate-greetd/blobs.json`): where the blob background carries on
  from at startup. `null` leaves it out.
- `wayland.windowManager.hecate.shell.theming.compositor`: the haiiro look
  for the compositor's frame and animations ([config.md](config.md#haiiro-look)).

## Bundled shell

`wayland.windowManager.hecate.shell`:

```nix
{
  wayland.windowManager.hecate.shell = {
    enable = true;                 # default false
    package = pkgs.hecate-shell;   # from the overlay
    keybinds = true;               # add the end-4 profile as `shell_binds` (keybinds.md)
    layerRules = true;             # blur and per-panel animations for the shell's layers;
                                   # your settings.layer_rules come after and win
    dotfiles = [ "fuzzel" ];       # default; also fish
    extraPackages = [ ];           # more tools on the shell's PATH (hecate itself is always there)
    theming = {
      compositor = true;           # the haiiro frame, motion and blobs (config.md#haiiro-look)
      apps = true;                 # haiiro templates for kitty, foot, GTK and monospace
      qt = true;                   # Qt apps: KDE platform theme + Darkly, the Haiiro colour scheme
      folderIcons = true;          # Papirus-Dark as the KDE icon theme
    };
  };
}
```

### Fixed haiiro templates

Nothing is coloured from the wallpaper. Programs the shell does not draw get fixed haiiro
templates from `nix/haiiro/` (Rosé Pine colours, IBM VGA 8x16 at 16px with Unifont behind it,
square corners):

- **kitty, foot** (`theming.apps`): `~/.config/kitty/haiiro.conf` and
  `~/.config/foot/haiiro.ini`, included from their main config. With Home Manager's
  `programs.kitty`/`programs.foot` on, the include is added to what they write (first, so your
  settings win); otherwise a `kitty.conf`/`foot.ini` with just the include (foot's also
  includes `/etc/xdg/foot/foot.ini`) is written once if there is none. An existing file of
  yours is left alone: add `include haiiro.conf` (kitty) or
  `include=~/.config/foot/haiiro.ini` (foot) to it.
- **GTK** (`theming.apps`): `~/.config/gtk-{3,4}.0/gtk.css` set libadwaita's named colours
  (adw-gtk3-dark reads the same for GTK 3) and square corners. The GTK theme, dark style and
  the haiiro fonts go into dconf once, while those keys are unset. Don't enable Home Manager's
  `gtk` module with it: both write `gtk.css`.
- **monospace** (`theming.apps`): `~/.config/fontconfig/conf.d/50-haiiro-mono.conf` puts IBM
  VGA 8x16, Unifont and Unifont Upper first.
- **Qt** (`theming.qt`): `QT_QPA_PLATFORMTHEME=kde` (plasma-integration, through Home
  Manager's `qt` module) with the Darkly style and `~/.local/share/color-schemes/Haiiro.colors`.
  `~/.config/kdeglobals` is seeded once (writable) from `nix/haiiro/kdeglobals`, or again if it
  still names the old MaterialYouDark scheme (kept as `kdeglobals.material-bak`). The shell's
  settings change its icons and fonts, never its colours.
- **Icons** (`theming.folderIcons`): Papirus-Dark, installed and named in the seeded
  `kdeglobals`.
- **Zen Browser** (not installed by the module): `nix/haiiro/zen/` has `userChrome.css`,
  `userContent.css`, `prefs.nix` (the prefs both stylesheets rely on) and `motion.cfg.js`.
  Wire them yourself, e.g. with the Zen flake's Home Manager module:

  ```nix
  programs.zen-browser = {
    extraPrefsFiles = [ "${hecate}/nix/haiiro/zen/motion.cfg.js" ];
    profiles.default = {
      userChrome = builtins.readFile "${hecate}/nix/haiiro/zen/userChrome.css";
      userContent = builtins.readFile "${hecate}/nix/haiiro/zen/userContent.css";
      settings = import "${hecate}/nix/haiiro/zen/prefs.nix";
    };
  };
  ```

  `motion.cfg.js` cuts Zen's own animations (workspace, glance, folder and Motion springs)
  without `ui.prefersReducedMotion`, so web pages keep their real setting.

- **Vesktop** (not installed by the module): `nix/haiiro/vesktop/` has `haiiro.theme.css`, a
  Vencord theme, and `shiki.nix`, the Rosé Pine theme URL for the ShikiCodeblocks plugin. Wire
  them with Home Manager's `programs.vesktop`:

  ```nix
  programs.vesktop.vencord = {
    themes.haiiro = builtins.readFile "${hecate}/nix/haiiro/vesktop/haiiro.theme.css";
    settings = {
      enabledThemes = [ "haiiro.css" ];
      plugins.ShikiCodeblocks.theme = import "${hecate}/nix/haiiro/vesktop/shiki.nix";
    };
  };
  ```

  The theme cuts Discord's CSS animations and its JavaScript springs itself, so Discord's own
  Reduce Motion setting can stay off. It names the VGA faces through `local()` (the 2x cut is its
  bold), so the haiiro fonts must be installed.

- **zellij and starship** (not installed by the module): `nix/haiiro/zellij/haiiro.kdl` defines
  the themes `haiiro` (zellij 0.42+) and `haiiro-legacy` (older zellij), and
  `nix/haiiro/starship/starship.nix` is a plain attrset of starship settings for the haiiro prompt
  line, `@ ~/path » `. Wire them with Home Manager:

  ```nix
  xdg.configFile."zellij/themes/haiiro.kdl".source = "${hecate}/nix/haiiro/zellij/haiiro.kdl";
  programs.zellij.settings = {
    theme = "haiiro"; # "haiiro-legacy" before zellij 0.42
    simplified_ui = true; # the powerline arrows are not in IBM VGA or Unifont
    ui.pane_frames.rounded_corners = false;
  };
  programs.starship.settings = import "${hecate}/nix/haiiro/starship/starship.nix";
  ```

  Both use literal Rosé Pine hex colours, so the terminal must support truecolor (kitty and foot
  do). Don't wrap the starship attrset in `mkDefault`: another plain definition would then drop
  all of it.

- **Cider** (not installed by the module): `nix/haiiro/cider/` has `theme.yml` and `main.css` (the whole
  theme, fonts inlined), `settings.json` (the Cider settings it needs) and a README with the steps.
  Cider is a Flatpak, and its sandbox cannot follow a symlink into `/nix/store`, so the two theme
  files must be real copies in `~/.var/app/sh.cider.Cider/config/sh.cider.genten/themes/haiiro/`
  (an activation step or a manual copy, not `home.file`). Enable "Main Stylesheet" once under
  Settings, Extensions, Haiiro; Cider keeps that across restarts.

On the NixOS side, `programs.hecate.shell.enable = true` turns on what the shell needs from
the system (see below).

What `hecate-shell` is (`nix/shell-package.nix`):

- `bin/hecate-shell`: the native shell (`crates/hecate-shell`, built by
  `nix/shell-native.nix` from its own crane dependency build, so the compositor never waits
  for iced and wgpu), wrapped with the commands it runs on its `PATH` and
  `HAIIRO_FONTS_DIR`. `hecate-shell msg <target> <function>` calls it.
- `share/hecate-shell/scripts`: the scripts it runs (`crates/hecate-shell/scripts`), also
  `passthru.scripts`.
- Runtime `PATH` (see `nix/shell-package.nix` for the list as it is): coreutils and the usual
  text tools, jq, curl, libnotify, libsecret, xdg-user-dirs, Python, dconf, pulseaudio,
  pipewire (`pw-metadata`), ddcutil, grim, swappy, hecate-ocr, hecate-memento, wl-clipboard,
  fd, translate-shell, libqalculate, upower, wtype, ydotool, NetworkManager, wlsunset, cava,
  icloudpd and rclone, plus `hecate` itself for `hecate msg` (the HM module adds it).
- Sounds: `HECATE_SHELL_SOUNDS` is the freedesktop sound theme's `stereo` directory, for alarms
  and notifications.
- Fonts: the shell loads its own copies of the haiiro faces; `haiiro-fonts` goes into
  `home.packages` (and system-wide with the NixOS module's `fonts.enable`) for every other
  program.
- Themes: adw-gtk3 and Breeze; Darkly, plasma-integration and Papirus with `shell.theming`
  (above).

What the HM module does with it:

- `systemd.user.services.hecate-shell` (`ExecStart=hecate-shell`),
  `WantedBy=hecate-session.target`, `PartOf=graphical-session.target` (so it stops when hecate
  exits), restarted on failure. One process draws every panel.
- Adds the shell keybind profile to the generated hecate config (your own
  `settings.binds` still win).
- Includes `~/.config/hecate/shell.toml` and then `keybinds.toml`, so the
  shell's settings UI can write compositor tweaks and binds without touching
  the Nix-made file. `extraConfigFiles` come after both and win over them.
  The binds are kept in a file of their own because an older hecate can't read
  a `"none"` bind: after a rollback it doesn't include that file, so the rest
  of the config still loads.
- Installs the dotfiles above into `~/.config` and the haiiro templates
  (see Fixed haiiro templates).
- Leaves mutable shell state alone: `~/.config/illogical-impulse/`
  (`config.json`, written by the settings UI), `~/.local/state/quickshell`,
  `~/.cache/quickshell`. The directory names are the old shell's, kept so settings and state
  carry over.
- Needs from the NixOS side: PAM entries for the lock screen
  (`security.pam.services.hecate-shell`, and `hecate-shell-fingerprint` with fprintd),
  `services.geoclue2`, `hardware.i2c` for
  ddcutil, `services.upower`, `networking.networkmanager`, `hardware.bluetooth`,
  ydotool and gnome-keyring. The NixOS module's `programs.hecate.shell.enable` turns
  these on (as defaults you can override).

### Login screen

[hecate-greetd](https://github.com/Kex1016/hecate-greetd) is a greetd greeter that runs this
shell's lock screen inside hecate, with the wallpaper, colours, widgets, monitor layout and
keyboard layout of whoever logs in. Its flake has the NixOS module
(`services.hecate-greetd.enable`); the shell shares your look with it on its own (it runs
`hecate-greetd sync` whenever that's installed) and has its settings under Settings →
hecate-greetd.

## Other shells

- Plain QuickShell configs: `pkgs.quickshell` or its flake, started from
  `autostart` or as a user service bound to `graphical-session.target`.
- Noctalia: same; works through protocols (see PLAN.md section 6).

## VM test (checks)

`nixosTest` with virtio-gpu: log in a user, start hecate on the DRM backend
(or the headless backend if virtio-gpu proves flaky in CI), wait for the
socket, run `wayland-info` and assert the expected globals are present,
`hecate msg outputs`, start an X11 client to exercise satellite, start
`hecate-shell`, check its bar's layer surface exists (`hecate msg -j
layers`), take a screenshot with `grim`.

`vm-native-shell` (`nix/tests/vm-native-shell.nix`) is the shell's own end-to-end test: the
packaged shell on a headless hecate in a VM, every panel opened, driven and screenshotted. See
[shell.md](shell.md#running-and-testing).
