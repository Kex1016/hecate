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

    allowedUsers = lib.mkOption {
      type = lib.types.nullOr (lib.types.listOf lib.types.str);
      default = null;
      example = [ "alice" ];
      description = ''
        Who may connect to Decky's port (127.0.0.1:1337) and Steam's CEF debugging port
        (127.0.0.1:8080), besides root: the account that runs Steam. Anyone who reaches Decky's
        port can install a root plugin without a click (its `/auth/token` answers anyone), so
        this is what keeps other local users and services from becoming root through it. An
        nftables table of its own (`inet hecate-decky`) rejects every other user's connection,
        whichever firewall the system uses. `null`: no restriction (as on a Deck).
      '';
    };

    cefDebugging = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Create `~/.local/share/Steam/.cef-enable-remote-debugging` at login (a user tmpfiles
        rule), so Steam opens the debugging port Decky talks to. Only for `allowedUsers`: another
        account's Steam would open the same port, and its Decky menu runs plugins as `user`. For
        every user while `allowedUsers` is `null`. Steam reads the file when it starts, and an
        account that got it before keeps it until it is deleted. Off: create the file yourself, or turn on "Allow remote CEF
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

        systemd.user.tmpfiles = lib.mkIf cfg.cefDebugging (
          let
            rules = [ "f %h/.local/share/Steam/.cef-enable-remote-debugging 0644 - - -" ];
          in
          if cfg.allowedUsers == null then
            { inherit rules; }
          else
            {
              users = lib.genAttrs cfg.allowedUsers (_: {
                inherit rules;
              });
            }
        );

        systemd.services.decky-loader = {
          description = "Decky Loader (Steam UI plugin loader)";
          wantedBy = [ "multi-user.target" ];
          after = [
            "network.target"
          ]
          ++ lib.optional (cfg.allowedUsers != null) "decky-loader-access.service";
          # Wants=, not Requires=/Requisite=: those pass a firewall restart (which restarts the
          # restriction) on to Decky. Starting without the restriction is refused below instead.
          wants = lib.optional (cfg.allowedUsers != null) "decky-loader-access.service";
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
            # Not recursive: Decky keeps root plugins, every plugin.json and plugins/ itself
            # root-owned (it chowns plugins/ to root at start) so the plugin user can't edit code
            # that runs as root; it chowns what it installs itself.
            chown ${lib.escapeShellArg "${cfg.user}:"} ${lib.escapeShellArg cfg.stateDir}
          '';

          serviceConfig = {
            # Never runs without the port restriction in place.
            ExecStartPre = lib.optional (
              cfg.allowedUsers != null
            ) "${pkgs.nftables}/bin/nft list table inet hecate-decky";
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

        # Only root and allowedUsers may open a connection to Decky's or Steam's debugging port.
        # A table of its own, loaded by its own unit, so it works with either firewall and
        # names resolve at load time (uids may be assigned at activation).
        systemd.services.decky-loader-access = lib.mkIf (cfg.allowedUsers != null) (
          let
            users = lib.concatStringsSep ", " ([ "root" ] ++ cfg.allowedUsers);
            rules = pkgs.writeText "hecate-decky.nft" ''
              table inet hecate-decky {
                chain output {
                  type filter hook output priority filter; policy accept;
                  oifname "lo" tcp dport { 1337, 8080 } ct state new meta skuid != { ${users} } counter reject with tcp reset
                }
              }
            '';
          in
          {
            description = "Who may reach Decky's and Steam's debugging ports";
            wantedBy = [ "multi-user.target" ];
            before = [ "decky-loader.service" ];
            # nftables.service with flushRuleset drops this table on start, restart and on the
            # reload a rebuild does: load it again after each (partOf for restarts, the
            # propagated reload for reloads).
            partOf = lib.optional config.networking.nftables.enable "nftables.service";
            unitConfig.ReloadPropagatedFrom = lib.optional config.networking.nftables.enable "nftables.service";
            after = [
              "nftables.service"
              "firewall.service"
            ];
            serviceConfig = {
              Type = "oneshot";
              RemainAfterExit = true;
              ExecStartPre = "-${pkgs.nftables}/bin/nft delete table inet hecate-decky";
              ExecStart = "${pkgs.nftables}/bin/nft -f ${rules}";
              ExecStop = "${pkgs.nftables}/bin/nft delete table inet hecate-decky";
              ExecReload = [
                "-${pkgs.nftables}/bin/nft delete table inet hecate-decky"
                "${pkgs.nftables}/bin/nft -f ${rules}"
              ];
            };
          }
        );

        systemd.tmpfiles.settings.decky-loader.${cfg.stateDir}.d = {
          user = cfg.user;
          group = config.users.users.${cfg.user}.group;
          mode = "0755";
        };
      }
    ]
  );
}
