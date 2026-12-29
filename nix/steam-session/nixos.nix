# NixOS side of hecate-steam: Steam calls some SteamOS helpers by absolute path
# (/usr/bin/steamos-polkit-helpers/...), so the shims have to be inside Steam's FHS sandbox too.
# Imported by ../nixos-module.nix.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hecate;
in
{
  options.programs.hecate.gaming.steamSession = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = cfg.gaming.enable && config.programs.steam.enable;
      defaultText = lib.literalExpression "programs.hecate.gaming.enable && programs.steam.enable";
      description = ''
        Put hecate-steam's SteamOS helper shims into Steam's FHS environment at
        `/usr/bin/steamos-polkit-helpers/` (`programs.steam.extraPackages`), where Steam's
        SteamOS mode looks for them: the BIOS and dock firmware checks say "nothing to update"
        instead of failing every update check. Desktop Steam never calls them. Also turns on
        gamescope's Vulkan WSI layer (`programs.gamescope.enableWsi`), which the frame limiter
        in Steam's quick access menu needs. The session itself
        is the Home Manager option `wayland.windowManager.hecate.gaming.steamSession.enable`.
      '';
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-steam.override {
        hecate = cfg.package;
      };
      defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate-steam";
      description = "The hecate-steam package whose shims go into Steam's FHS environment.";
    };

    update = lib.mkOption {
      default = null;
      description = ''
        How Steam's own "Check for updates" (Settings › System, in the session) updates this
        system. Steam's sandbox can't become root, so the install is a system unit, which a polkit
        rule must let the user start. It has to leave the running system alone and set the new one
        for the next start: the shell then asks to restart, over Steam. `null`: Steam is told there
        is never an update.
      '';
      type = lib.types.nullOr (
        lib.types.submodule {
          options = {
            check = lib.mkOption {
              type = lib.types.path;
              description = "Program run as the user: exit 0 when there is an update, 7 when there is none.";
            };
            unit = lib.mkOption {
              type = lib.types.strMatching "[A-Za-z0-9_.-]+\\.service";
              description = "The oneshot system unit that installs it.";
            };
            log = lib.mkOption {
              type = lib.types.str;
              default = "";
              description = "File the unit writes Nix's output to, readable by the user, for Steam's progress bar.";
            };
            begins = lib.mkOption {
              type = lib.types.singleLineStr;
              default = "";
              description = "How the log's line that begins the build starts; what Nix fetched before it doesn't count.";
            };
          };
        }
      );
    };
  };

  config = lib.mkIf (cfg.enable && cfg.gaming.steamSession.enable) {
    programs.steam.extraPackages = [ cfg.gaming.steamSession.package.fhsHelpers ];
    # gamescope's Vulkan WSI layer (64- and 32-bit) enforces the frame limit Steam sets in its
    # quick access menu; without it the limit does nothing in the game. The layer only acts
    # inside gamescope. SteamOS and Jovian always have it.
    programs.gamescope.enableWsi = lib.mkDefault true;
    # Read by steamos-update-host.sh.
    environment.etc."hecate/steam-update" = lib.mkIf (cfg.gaming.steamSession.update != null) {
      text = lib.generators.toKeyValue { } cfg.gaming.steamSession.update;
    };
  };
}
