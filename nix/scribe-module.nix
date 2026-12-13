# NixOS module: programs.hecate.scribe. Scribe, the text editor, and its save-as-root helper.
# Not gated on programs.hecate.enable: Scribe runs on any Wayland desktop.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hecate.scribe;
in
{
  options.programs.hecate.scribe = {
    enable = lib.mkEnableOption ''
      Scribe, the text editor (`hecate-scribe`), with its save-as-root helper: a D-Bus system
      service that writes a file you can't write once polkit has asked for an admin's password.
      nvim stays the default editor; this only installs Scribe
    '';

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-scribe;
      defaultText = lib.literalExpression "hecate.packages.\${system}.hecate-scribe";
      description = "The Scribe package: the app, its desktop entry and the helper's files.";
    };
  };

  config = lib.mkIf cfg.enable {
    security.polkit.enable = lib.mkDefault true;
    # The app, its desktop entry and icon, and the helper's polkit action.
    environment.systemPackages = [ cfg.package ];
    # The helper: its bus policy and bus-activation file, and the unit those start.
    services.dbus.packages = [ cfg.package ];
    systemd.packages = [ cfg.package ];
  };
}
