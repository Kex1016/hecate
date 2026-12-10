# Decky Loader as a NixOS service: programs.hecate.gaming.decky.
#
# Decky injects its menu into Steam's UI through Steam's CEF remote debugging port
# (localhost:8080), which Steam opens only when ~/.local/share/Steam/.cef-enable-remote-debugging
# exists when it starts. The loader runs as root (upstream needs it, see
# SteamDeckHomebrew/decky-loader#446) and drops to `user` for plugins that don't ask for root.
# Plugins and their settings live in `stateDir`. Its own installer and updater don't work on
# NixOS (they write units into /etc and download a binary), so updates come with the package.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hecate.gaming.decky;

  package = cfg.package.overridePythonAttrs (old: {
    dependencies = old.dependencies ++ cfg.extraPythonPackages old.passthru.python.pkgs;
  });
in
{
  options.programs.hecate.gaming.decky = {
    enable = lib.mkEnableOption ''
      Decky Loader, the plugin loader for Steam's gamepad UI (Steam in gamescope). It runs as a
      root service, its plugins can run as root, and the CEF debugging port it needs lets any
      local program drive Steam's UI'';

    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.decky-loader";
      description = "The Decky Loader package (Jovian-NixOS's, pinned in hecate's nix/decky/).";
    };

    user = lib.mkOption {
      type = lib.types.str;
      default = "decky";
      description = ''
        The user plugins run as unless they ask for root. The default is a system user of its
        own, with `stateDir` as its home. Set it to the account that runs Steam for plugins
        that write into that user's files.
      '';
    };

    stateDir = lib.mkOption {
      type = lib.types.path;
      default = "/var/lib/decky-loader";
      description = "Where Decky keeps plugins (`plugins/`), their settings, data and logs.";
    };

    cefDebugging = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Create `~/.local/share/Steam/.cef-enable-remote-debugging` for every user at login
        (a user tmpfiles rule), so Steam opens the debugging port Decky talks to. Steam reads
        it when it starts. Off: create the file yourself, or turn on "Allow remote CEF
        debugging" in Steam's developer settings.
      '';
    };

    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
      example = lib.literalExpression "[ pkgs.curl pkgs.unzip ]";
      description = "Extra packages on the service's PATH (for plugins with backends).";
    };

    extraPythonPackages = lib.mkOption {
      type = lib.types.functionTo (lib.types.listOf lib.types.package);
      default = _: [ ];
      defaultText = lib.literalExpression "ps: [ ]";
      example = lib.literalExpression "ps: [ ps.hid ]";
      description = "Extra Python packages on the loader's PYTHONPATH (for plugins' Python backends).";
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      (lib.mkIf (cfg.user == "decky") {
        users.users.decky = {
          group = "decky";
          home = cfg.stateDir;
          isSystemUser = true;
        };
        users.groups.decky = { };
      })
      {
        environment.systemPackages = [ package ];

        systemd.user.tmpfiles.rules = lib.mkIf cfg.cefDebugging [
          "f %h/.local/share/Steam/.cef-enable-remote-debugging 0644 - - -"
        ];

        systemd.services.decky-loader = {
          description = "Decky Loader (Steam UI plugin loader)";
          wantedBy = [ "multi-user.target" ];
          after = [ "network.target" ];
          # Decky's own "restart" and "shut down" buttons call `systemctl ... plugin_loader`.
          aliases = [ "plugin_loader.service" ];

          environment = {
            UNPRIVILEGED_USER = cfg.user;
            UNPRIVILEGED_PATH = cfg.stateDir;
            PRIVILEGED_PATH = cfg.stateDir;
            PLUGIN_PATH = "${cfg.stateDir}/plugins";
            LOG_LEVEL = "INFO";
            # Its updater would overwrite /etc/systemd/system/plugin_loader.service.
            KEEP_SYSTEMD_SERVICE = "1";
            # The workaround attaches gdb to steamwebhelper to close its socket: not here.
            USE_CEF_CLOSE_WORKAROUND = "0";
          };

          # Decky also asks a bare `python3` for the system's sys.path, with an empty
          # environment, which finds none on NixOS: harmless, plugins get the loader's own
          # Python and extraPythonPackages.
          path = cfg.extraPackages;

          preStart = ''
            mkdir -p ${lib.escapeShellArg "${cfg.stateDir}/plugins"}
            chown -R ${lib.escapeShellArg "${cfg.user}:"} ${lib.escapeShellArg cfg.stateDir}
          '';

          serviceConfig = {
            ExecStart = lib.getExe package;
            WorkingDirectory = cfg.stateDir;
            Restart = "on-failure";
            RestartSec = 2;
            # SIGTERM to the loader, which stops its plugins; whatever is left is killed after
            # the timeout (upstream's `process` would leave plugin processes behind).
            KillMode = "mixed";
            TimeoutStopSec = 45;
          };
        };

        systemd.tmpfiles.settings.decky-loader.${cfg.stateDir}.d = {
          user = cfg.user;
          group = config.users.users.${cfg.user}.group;
          mode = "0755";
        };
      }
    ]
  );
}
