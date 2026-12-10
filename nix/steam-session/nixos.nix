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
  };

  config = lib.mkIf (cfg.enable && cfg.gaming.steamSession.enable) {
    programs.steam.extraPackages = [ cfg.gaming.steamSession.package.fhsHelpers ];
    # gamescope's Vulkan WSI layer (64- and 32-bit) enforces the frame limit Steam sets in its
    # quick access menu; without it the limit does nothing in the game. The layer only acts
    # inside gamescope. SteamOS and Jovian always have it.
    programs.gamescope.enableWsi = lib.mkDefault true;
  };
}
