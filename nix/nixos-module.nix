# NixOS module: programs.hecate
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
  # Steam's gamepad UI in gamescope (G9) and Decky Loader for it (programs.hecate.gaming.decky).
  imports = [
    (import ./steam-session/nixos.nix self)
    ./decky/module.nix
    # Scribe and its save-as-root helper (programs.hecate.scribe).
    (import ./scribe-module.nix self)
    # Wisp and its privileged helper (programs.hecate.wisp).
    (import ./wisp-module.nix self)
  ];

  options.programs.hecate = {
    enable = lib.mkEnableOption "the hecate Wayland compositor";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate;
      defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate";
      description = "The hecate package.";
    };

    xwayland.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Install xwayland-satellite so X11 apps (Steam, most games) work.";
    };

    gaming.enable = lib.mkEnableOption "32-bit graphics drivers and gamescope";

    fonts.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Install the haiiro fonts system-wide (IBM VGA 8x16, Jacquard 24, GNU Unifont as the
        glyph fallback) with their fontconfig fallback order, so the login screen and every
        program can use the shell's faces.
      '';
    };

    distroLogo = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = lib.literalExpression "./my-distro-logo.png";
      description = ''
        The logo of the distribution hecate runs on, as a PNG drawn at 1x on a pixel grid (the
        shell scales it by whole multiples only). Installed as /etc/hecate/distro-logo.png: the
        bundled shell shows it at the head of Settings › about, in place of hecate's moon, and
        bottom left on the login screen. Unset, the shell shows only hecate's own mark.
      '';
    };

    satchel = {
      enable = lib.mkEnableOption ''
        Satchel, the file manager, with its admin helper (copy into, rename, delete, chmod and
        chown root's files after a polkit password prompt)
      '';
      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-satchel;
        defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate-satchel";
        description = "The Satchel package.";
      };
      fileManager1 = lib.mkEnableOption ''
        Satchel as the session's org.freedesktop.FileManager1 when no file manager runs ("show
        in folder" in browsers, Steam's "browse local files"). Leave off while another file
        manager that ships its own activation file (Dolphin) is installed: two clash
      '';
    };

    crossroads.enable = lib.mkEnableOption ''
      Crossroads, hecate's xdg-desktop-portal backend (file chooser through Satchel, screen
      cast and screenshots through Lens, settings, shortcuts, remote input). Off, portals stay
      as before: GTK, and wlr for screens'';

    shell.enable = lib.mkEnableOption ''
      the system services the bundled shell relies on (lock screen PAM, geoclue, upower,
      power-profiles-daemon, NetworkManager, i2c for ddcutil, ydotool, bluetooth). Turn the
      shell itself on with the
      Home Manager option `wayland.windowManager.hecate.shell.enable`
    '';
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        environment.systemPackages = [
          cfg.package
        ]
        ++ lib.optional cfg.xwayland.enable pkgs.xwayland-satellite;

        services.displayManager.sessionPackages = [ cfg.package ];
        systemd.packages = [ cfg.package ];

        hardware.graphics.enable = lib.mkDefault true;
        hardware.graphics.enable32Bit = lib.mkIf cfg.gaming.enable (lib.mkDefault true);
        programs.gamescope.enable = lib.mkIf cfg.gaming.enable (lib.mkDefault true);

        security.polkit.enable = lib.mkDefault true;
        programs.dconf.enable = lib.mkDefault true;
        services.graphical-desktop.enable = lib.mkDefault true;

        xdg.portal = {
          enable = lib.mkDefault true;
          extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
          # the package's own file is not at the portal path (nix/package.nix): this picks one
          configPackages = [
            (pkgs.runCommand "hecate-portals" { } ''
              install -Dm644 ${cfg.package}/share/hecate/hecate-portals-${
                if cfg.crossroads.enable then "crossroads" else "gtk"
              }.conf \
                $out/share/xdg-desktop-portal/hecate-portals.conf
            '')
          ];
        };
      }

      (lib.mkIf cfg.crossroads.enable {
        xdg.portal = {
          # Crossroads (resources/hecate-portals-crossroads.conf says what it answers)
          extraPortals = [ self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-crossroads ];
        };
      })

      (lib.mkIf (!cfg.crossroads.enable) {
        # hecate-portals.conf then sends screen casts and screenshots to wlr.
        xdg.portal.extraPortals = [ pkgs.xdg-desktop-portal-wlr ];
      })

      (lib.mkIf cfg.satchel.enable {
        environment.systemPackages = [ cfg.satchel.package ];
        # the helper's system bus service and policy, its unit, and (through the system
        # profile) its polkit actions
        services.dbus.packages = [
          cfg.satchel.package
        ]
        ++ lib.optional cfg.satchel.fileManager1 (
          pkgs.runCommand "hecate-satchel-filemanager1" { } ''
            mkdir -p $out/share/dbus-1/services
            ln -s ${cfg.satchel.package}/share/hecate-satchel/dbus-1/services/org.freedesktop.FileManager1.service \
              $out/share/dbus-1/services/
          ''
        );
        systemd.packages = [ cfg.satchel.package ];
      })

      (lib.mkIf (cfg.distroLogo != null) {
        environment.etc."hecate/distro-logo.png".source = cfg.distroLogo;
      })

      (lib.mkIf cfg.fonts.enable {
        fonts.packages = [ self.packages.${pkgs.stdenv.hostPlatform.system}.haiiro-fonts ];
        fonts.fontconfig.confPackages = [ self.packages.${pkgs.stdenv.hostPlatform.system}.haiiro-fonts ];
      })

      (lib.mkIf cfg.shell.enable {
        # The lock screen (hecate-shell's `lock` panel): passwords here, fingerprints in
        # a conversation of their own below, so no fingerprint step blocks the password prompt.
        security.pam.services.hecate-shell.fprintAuth = false;
        security.pam.services.hecate-shell-fingerprint = lib.mkIf config.services.fprintd.enable {
          text = ''
            auth sufficient ${config.services.fprintd.package}/lib/security/pam_fprintd.so
            auth required pam_deny.so
          '';
        };
        services.geoclue2.enable = lib.mkDefault true;
        services.upower.enable = lib.mkDefault true;
        # The bar's and widgets' power profiles, on as GNOME and Plasma have it. A fixed
        # default: reading tlp's switch here loops with nixos-hardware's laptop profile,
        # which reads this one. With tlp turned on by hand, turn this off (NixOS says so).
        services.power-profiles-daemon.enable = lib.mkDefault true;
        networking.networkmanager.enable = lib.mkDefault true;
        hardware.i2c.enable = lib.mkDefault true;
        hardware.bluetooth.enable = lib.mkDefault true;
        programs.ydotool.enable = lib.mkDefault true;
        services.gnome.gnome-keyring.enable = lib.mkDefault true;
        # A changed password has to reach the keyring too, or the next login finds it locked.
        # NixOS lets pam_unix end the stack (`sufficient`), before the keyring's turn; `requisite`
        # goes on only once the password is really changed. Where passwords live somewhere else
        # (LDAP, sssd, Kerberos, Kanidm) pam_unix fails for those users, so there NixOS' order stays.
        security.pam.services.passwd = {
          enableGnomeKeyring = lib.mkDefault true;
          rules.password.unix.control = lib.mkIf (
            !(
              config.users.ldap.enable
              || config.services.sssd.enable
              || config.security.pam.krb5.enable
              || config.services.kanidm.unix.enable
            )
          ) (lib.mkOverride 90 "requisite");
        };
      })
    ]
  );
}
