# NixOS module: programs.hecate.wisp. Wisp, the process monitor, and its privileged helper.
# Not gated on programs.hecate.enable: Wisp runs on any Wayland desktop.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hecate.wisp;
  system = pkgs.stdenv.hostPlatform.system;
in
{
  options.programs.hecate.wisp = {
    enable = lib.mkEnableOption ''
      Wisp, the process monitor (`hecate-wisp`), with its privileged helper: a D-Bus system
      service that signals and renices processes of other users (and root's), and stops system
      services, once polkit has asked for an admin's password. Without the helper Wisp still
      acts on your own processes
    '';

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.hecate-wisp;
      defaultText = lib.literalExpression "hecate.packages.\${system}.hecate-wisp";
      description = "The Wisp package: the app, its desktop entry and icon.";
    };

    helperPackage = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.hecate-wisp-helper;
      defaultText = lib.literalExpression "hecate.packages.\${system}.hecate-wisp-helper";
      description = "The helper package: the service and its bus, systemd and polkit files.";
    };
  };

  config = lib.mkIf cfg.enable {
    security.polkit.enable = lib.mkDefault true;
    # The app with its desktop entry and icon, and the helper's polkit actions.
    environment.systemPackages = [
      cfg.package
      cfg.helperPackage
    ];
    # The helper: its bus policy and bus-activation file, and the unit those start.
    services.dbus.packages = [ cfg.helperPackage ];
    systemd.packages = [ cfg.helperPackage ];
  };
}
