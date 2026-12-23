<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/hecate-lockup-dark.svg">
    <img alt="hecate" src="assets/logo/hecate-lockup-light.svg" width="366">
  </picture>
</h1>

A stacking Wayland compositor written in Rust on Smithay, in the spirit of
[labwc](https://github.com/labwc/labwc) without the Openbox baggage, plus a
bundled desktop shell (`crates/hecate-shell`, native Rust on iced, descended from
[end4-pC](https://github.com/pctrade/end4-pC) and
[illogical-impulse](https://github.com/end-4/dots-hyprland)) and a Nix flake that
installs both.

Focus: a native shell, gaming (native, Wine, Proton), and NixOS flakes with
config written in pure Nix. Window decorations are just a border with
configurable width and per-corner radii.

## What's in it

- **Stacking window management**: snap layouts, a window menu, edge resistance, size presets,
  placement policies, window rules, margins and regions, workspaces per output
  or global, fixed or automatic.
- **Borders and effects**: per-corner rounded borders with content clipping,
  blur behind panels (layer rules, `xray`, `ignore_alpha`) and behind windows
  that ask for it (ext-background-effect), animations for windows, layers,
  workspace switches and border colours.
- **Shell support**: layer-shell, session lock, foreign-toplevel (wlr and ext),
  ext-workspace, screencopy and image-copy-capture, output management and
  power, gamma control, Hyprland's focus grab. Any layer-shell shell works (QuickShell too), not only the bundled one.
- **Gaming**: xwayland-satellite on demand, VRR with fullscreen, tearing
  control, drm-syncobj, fifo and commit-timing, DRM leasing for VR headsets,
  `hecate msg gaming` and `hecate msg frames`.
- **Input**: libinput settings per device, touch screens, touchpad gestures
  (workspace swipes, binds for swipes and pinches), hot corners, drawing tablets, input methods.
- **Tooling**: `hecate msg` IPC with JSON output, window identification
  (`pick`, `identify`, `rules`, `tree`), runtime overrides
  (`hecate msg set animations.enable false`), `hecate validate`, a JSON Schema
  for the config.

## Quick start (NixOS)

```nix
# flake.nix
{
  inputs.hecate.url = "github:Kex1016/hecate";

  outputs = { nixpkgs, home-manager, hecate, ... }: {
    nixosConfigurations.box = nixpkgs.lib.nixosSystem {
      modules = [
        hecate.nixosModules.default
        { programs.hecate = { enable = true; shell.enable = true; gaming.enable = true; }; }

        home-manager.nixosModules.home-manager
        {
          home-manager.users.you = {
            imports = [ hecate.homeManagerModules.default ];
            wayland.windowManager.hecate = {
              enable = true;
              shell.enable = true;
              settings = {
                border = { width = 2; radius = 12; };
                binds."Mod+T".spawn = [ "kitty" ];
              };
            };
          };
        }
      ];
    };
  };
}
```

Pick "hecate" in your display manager. Without Nix: `cargo build --release`
and put `resources/hecate.desktop` in `/usr/share/wayland-sessions`.

## Docs

- [config.md](docs/config.md): every config option
- [keybinds.md](docs/keybinds.md): the default and shell keybinds
- [nix.md](docs/nix.md): the flake, NixOS and Home Manager modules
- [shell.md](docs/shell.md): the bundled shell and what's patched in it
- [cli.md](docs/cli.md) and [ipc.md](docs/ipc.md): `hecate msg` and the IPC protocol
- [hecate-mcp.md](docs/hecate-mcp.md): the MCP server that lets Claude Code see and, with permission, act on the desktop
- [animations.md](docs/animations.md), [protocols.md](docs/protocols.md)
- [PLAN.md](docs/PLAN.md) and [decisions.md](docs/decisions.md): how it came to be

## License

GPL-3.0-or-later. Code adapted from [niri](https://github.com/YaLTeR/niri)
(same license) is marked at the top of each file. The dotfiles in `nix/dotfiles/` come
from dots-hyprland (GPL-3.0) and keep its license and credits.
