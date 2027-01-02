# Home Manager module: wayland.windowManager.hecate
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.wayland.windowManager.hecate;
  shellCfg = cfg.shell;
  toml = pkgs.formats.toml { };
  shellBinds = lib.optionalAttrs (shellCfg.enable && shellCfg.keybinds) (
    import ./shell-binds.nix { shell = shellCfg.finalPackage; }
  );
  haiiro = shellCfg.enable && shellCfg.theming.compositor;
  # The haiiro look for what the compositor draws (Rosé Pine): no blur, square windows in
  # a 5px double frame (2px line, 1px gap, 2px line) with their name in a notch, and
  # nothing that slides or fades. Things pixelate in and out in four steps, workspace
  # switches, programmatic moves and border colour changes are cuts, and the login splash
  # hands over with one. `settings` overrides any of it.
  pixelate = {
    style = "pixelate";
    ms = 500;
    curve = "stepped";
    cell = 16;
    fade = false;
  };
  haiiroSettings = {
    general.background_color = "#191724";
    blur.enable = false;
    border = {
      width = 5;
      style = "double";
      radius = 0;
      background = "#1f1d2e";
      color = {
        active = "#31748f";
        inactive = "#403d52";
        urgent = "#eb6f92";
      };
      label = {
        enable = true;
        color = "#e0def4";
      };
      tint = {
        gold = "#f6c177";
        love = "#eb6f92";
        foam = "#9ccfd8";
      };
    };
    animations = {
      window_open = pixelate;
      window_close = pixelate;
      layer_open = pixelate;
      layer_close = pixelate;
      window_move.style = "none";
      border.style = "none";
      workspace_switch.style = "none";
      # The window overview (Mod+W) cuts to its grid and sharpens it.
      overview = pixelate;
    };
    splash.handover = "cut";
    # The live blob background is the desktop until you pick wallpaper mode (the shell
    # switches it over IPC). Set here too so the first frames, before the shell is up, are
    # blobs and not the bare ground colour; `resume` carries on from the login screen's.
    background.blobs = {
      enable = true;
    }
    // lib.optionalAttrs (shellCfg.blobs.resume != null) { inherit (shellCfg.blobs) resume; };
  };
  # With that look a panel appears the way everything does: the shell's per-panel slides,
  # fades and pop-ins are left out (a rule that says "none" still means it).
  shellLayerRule =
    rule:
    if haiiro && (rule.animation or "none") != "none" then removeAttrs rule [ "animation" ] else rule;
  # Shell layer rules first: later rules win, so yours override them.
  layerRules =
    lib.optionals (shellCfg.enable && shellCfg.layerRules) (
      # A rule that was only an animation has nothing left to say.
      lib.filter (rule: removeAttrs rule [ "match" ] != { }) (
        map shellLayerRule (import ./shell-layer-rules.nix)
      )
    )
    ++ (cfg.settings.layer_rules or [ ]);
  steamSession = cfg.gaming.steamSession.enable;
  # Steam's big-screen UI in gamescope (nix/steam-session): a plain fullscreen window, no frame,
  # no open animation, tearing allowed. First, so `settings.window_rules` can override it.
  windowRules =
    lib.optional steamSession {
      match.app_id = "gamescope";
      fullscreen = true;
      border = {
        width = 0;
        radius = 0;
      };
      no_animations = true;
      tearing = true;
    }
    ++ (cfg.settings.window_rules or [ ]);
  # Included in this order, later wins: what the shell's settings page writes (shell.toml, and
  # keybinds.toml for the binds), then yours. The binds have a file of their own so that an
  # older hecate, which doesn't know "none", never reads it after a rollback. The colours are
  # haiiro's and fixed, so nothing is generated from the wallpaper.
  includes =
    lib.optionals shellCfg.enable [
      "${config.xdg.configHome}/hecate/shell.toml"
      "${config.xdg.configHome}/hecate/keybinds.toml"
    ]
    ++ map toString cfg.extraConfigFiles;
  configFile = toml.generate "hecate-config.toml" (
    lib.recursiveUpdate (
      lib.optionalAttrs haiiro haiiroSettings
      // lib.optionalAttrs (shellBinds != { }) { shell_binds = shellBinds; }
      // lib.optionalAttrs (cfg.systemd.variables != [ ]) { session_variables = cfg.systemd.variables; }
      # The shell tells hecate when it's up, which ends the login splash.
      // lib.optionalAttrs shellCfg.enable {
        splash = lib.optionalAttrs haiiro haiiroSettings.splash // {
          enable = true;
        };
      }
    ) cfg.settings
    // lib.optionalAttrs (layerRules != [ ]) { layer_rules = layerRules; }
    // lib.optionalAttrs (windowRules != [ ]) { window_rules = windowRules; }
    // lib.optionalAttrs (includes != [ ]) { include = includes; }
  );
  dots = ./dotfiles;
  validated = pkgs.runCommand "hecate-config-validated.toml" { } ''
    ${lib.getExe cfg.package} validate ${configFile}
    cp ${configFile} $out
  '';
in
{
  imports = [
    # Seance, the terminal, and its settings (programs.hecate.seance).
    (import ./seance-module.nix self)
    (lib.mkRemovedOptionModule [ "wayland" "windowManager" "hecate" "shell" "theming" "borders" ] ''
      The shell no longer colours borders from the wallpaper (matugen is gone): haiiro's frame
      colours are fixed, and `settings.border.color` overrides them.
    '')
    (lib.mkRemovedOptionModule [ "wayland" "windowManager" "hecate" "shell" "native" "enable" ] ''
      The native shell is the only shell now (the QML shell, Quickshell and `nativeShell.panels`
      are gone), so there is nothing to switch. Remove the option; to run no shell, turn
      `shell.enable` off.
    '')
  ];

  options.wayland.windowManager.hecate = {
    enable = lib.mkEnableOption "the hecate Wayland compositor";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate;
      defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate";
      description = "The hecate package (used for validation; install it with the NixOS module).";
    };

    settings = lib.mkOption {
      type = toml.type;
      default = { };
      example = lib.literalExpression ''
        {
          border.color.active = "#9ccfd8";
          workspaces = { scope = "per_output"; kind = "fixed"; count = 9; };
          binds."Mod+Return".spawn = [ "kitty" ];
        }
      '';
      description = ''
        hecate configuration as a Nix attrset, written to `~/.config/hecate/config.toml`.
        See docs/config.md for every option. The file is validated at build time.
      '';
    };

    extraConfigFiles = lib.mkOption {
      type = lib.types.listOf (lib.types.either lib.types.path lib.types.str);
      default = [ ];
      description = "Extra config files merged via `include` (later wins). Missing files are skipped.";
    };

    validate = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Run `hecate validate` on the generated config at build time.";
    };

    systemd.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Provide hecate-session.target, bound to graphical-session.target.";
    };

    systemd.variables = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "XDG_VTNR" ];
      description = ''
        Extra environment variables imported into the systemd and D-Bus activation environment
        when hecate starts (WAYLAND_DISPLAY, DISPLAY, XDG_CURRENT_DESKTOP and the like always
        are). Same as the option other Home Manager window manager modules have.
      '';
    };

    gaming.steamSession = {
      enable = lib.mkEnableOption ''
        `hecate-steam`: Steam's big-screen UI fullscreen in gamescope on the output you are on,
        started from the launcher ("Steam (gamescope)") or `hecate-steam --run <appid>`. It
        needs `programs.hecate.gaming.enable` and Steam (`programs.steam.enable`) on the system.

        It adds a window rule for every gamescope window, since gamescope can't be given another
        app id: a game you start in gamescope yourself opens fullscreen without a frame too. A
        rule of your own for `gamescope` in `settings.window_rules` overrides it
      '';

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-steam.override {
          hecate = cfg.package;
        };
        defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate-steam";
        description = "The hecate-steam package.";
      };
    };

    shell = {
      enable = lib.mkEnableOption "the bundled desktop shell (hecate-shell: bar, launcher, panels, lock screen, desktop widgets)";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-shell;
        defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate-shell";
        description = "The shell package.";
      };

      extraPackages = lib.mkOption {
        type = lib.types.listOf lib.types.package;
        default = [ ];
        description = "More commands on the shell's PATH (hecate itself is always there).";
      };

      finalPackage = lib.mkOption {
        type = lib.types.package;
        readOnly = true;
        default = shellCfg.package.override {
          extraPackages = [ cfg.package ] ++ shellCfg.extraPackages;
        };
        defaultText = lib.literalExpression "shell.package with hecate and extraPackages on PATH";
        description = "The shell package actually installed.";
      };

      portalServices.enable = lib.mkEnableOption ''
        the shell's panels for the portal services: Crossroads' dialogs (access, open with,
        shortcuts), the Bluetooth pairing agent, removable drives (auto-mount toast and LUKS
        prompt), the pad's on-screen keyboard and Wisp's Game Mode overlay. Pair it with
        `programs.hecate.crossroads.enable`. Off, those panels stay out of the run (Reliquary,
        Lens and Memento replace what cliphist, wf-recorder and the capture list did, so they
        always run)'';

      keybinds = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Add the shell's keybind profile (docs/keybinds.md) as `shell_binds`.";
      };

      layerRules = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Add the shell's layer rules (blur behind panels, per-panel animations) before
          `settings.layer_rules`, which can override them. With `theming.compositor` the
          per-panel animations are left out: panels pixelate like everything else.
        '';
      };

      theming = {
        compositor = lib.mkOption {
          type = lib.types.bool;
          default = true;
          description = ''
            Give what the compositor draws the haiiro look: blur off, square windows in a
            5px double pine frame with "app: title" in a notch on its top edge, windows and
            layers and the window overview that pixelate in and out in four steps, and cuts for workspace switches,
            border colour changes and the login splash. These are defaults under
            `settings`, which overrides any of them. The shell's per-panel slide, fade and
            pop-in layer rules are left out with it.
          '';
        };

        qt = lib.mkOption {
          type = lib.types.bool;
          default = true;
          description = ''
            Theme Qt apps the way Plasma does: the KDE platform theme
            (`QT_QPA_PLATFORMTHEME=kde`) with the Darkly style and the haiiro colour scheme
            (`~/.local/share/color-schemes/Haiiro.colors`). `~/.config/kdeglobals` is seeded once
            (writable) from nix/haiiro/kdeglobals if it doesn't exist, or still names the old
            MaterialYouDark scheme (the old file is kept as `kdeglobals.material-bak`); the
            shell's settings change its icons and fonts, never its colours.
          '';
        };

        apps = lib.mkOption {
          type = lib.types.bool;
          default = true;
          description = ''
            The fixed haiiro templates for programs the shell does not draw (nix/haiiro/):
            kitty and foot (`~/.config/kitty/haiiro.conf`, `~/.config/foot/haiiro.ini`, included
            from their config: added to `programs.kitty`/`programs.foot` when those are on,
            otherwise written into a new kitty.conf/foot.ini once), GTK 3 and 4
            (`gtk.css` with adw-gtk3-dark, and the GTK theme, dark style and haiiro fonts in
            dconf, set once while unset) and fontconfig's `monospace` (the haiiro mono stack
            first). Leave Home Manager's `gtk` module off with it: both write gtk.css.
          '';
        };

        folderIcons = lib.mkOption {
          type = lib.types.bool;
          default = true;
          description = ''
            Use Papirus-Dark as the KDE icon theme (seeded into `kdeglobals`) and install
            Papirus. The shell no longer recolours its folders from the wallpaper.
          '';
        };
      };

      blobs.resume = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = "/run/hecate-greetd/blobs.json";
        description = ''
          File the blob background carries on from at startup, so the desktop's first blob
          frame follows the login screen's last one. hecate-greetd writes it when you log in;
          a missing file just starts the blobs afresh. `null` leaves it out.
        '';
      };

      dotfiles = lib.mkOption {
        type = lib.types.listOf (
          lib.types.enum [
            "fuzzel"
            "fish"
          ]
        );
        default = [ "fuzzel" ];
        description = ''
          dotfiles (nix/dotfiles) to install into `~/.config`: fuzzel (in haiiro colours) and
          fish. kitty, foot, GTK and Qt
          get the haiiro templates instead (`theming.apps`, `theming.qt`).
        '';
      };
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        xdg.configFile."hecate/config.toml".source = if cfg.validate then validated else configFile;

        systemd.user.targets.hecate-session = lib.mkIf cfg.systemd.enable {
          Unit = {
            Description = "hecate compositor session";
            BindsTo = [ "graphical-session.target" ];
            # XDG autostart: systemd turns the entries into units, and the autostart target
            # is what starts them.
            Wants = [
              "graphical-session-pre.target"
              "xdg-desktop-autostart.target"
            ];
            Before = [ "xdg-desktop-autostart.target" ];
            After = [ "graphical-session-pre.target" ];
          };
        };
      }

      (lib.mkIf steamSession {
        home.packages = [ cfg.gaming.steamSession.package ];
      })

      (lib.mkIf shellCfg.enable {
        home.packages = [
          shellCfg.finalPackage
        ]
        ++ (with pkgs; [
          # adw-gtk3 is the GTK 3 theme the haiiro gtk.css recolours; Breeze fills icons the
          # icon theme lacks in KDE apps.
          adw-gtk3
          kdePackages.breeze-icons
        ])
        # The haiiro faces for every other program, with their fallback order (the shell
        # loads its own copies).
        ++ [ self.packages.${pkgs.stdenv.hostPlatform.system}.haiiro-fonts ]
        ++ lib.optional shellCfg.theming.folderIcons pkgs.papirus-icon-theme
        ++ lib.optionals shellCfg.theming.qt [
          pkgs.darkly
          pkgs.kdePackages.qqc2-desktop-style
        ];
        fonts.fontconfig.enable = true;

        xdg.configFile =
          lib.genAttrs' shellCfg.dotfiles (
            name:
            lib.nameValuePair name {
              source = "${dots}/${name}";
              recursive = true;
            }
          )
          // {
            # Ordering only, for every app-*.service: the autostart units are those, and have
            # no other name in common (see hecate-tray-wait below).
            "systemd/user/app-.service.d/10-hecate-tray.conf".text = ''
              [Unit]
              After=hecate-tray-wait.service
            '';
          };

        # The shell: one process draws every panel and answers `hecate-shell msg`. It reads
        # ~/.config/illogical-impulse/config.json.
        systemd.user.services.hecate-shell = {
          Unit = {
            Description = "hecate desktop shell";
            PartOf = [ "graphical-session.target" ];
            After = [ "graphical-session.target" ];
            ConditionEnvironment = "WAYLAND_DISPLAY";
          };
          Service = {
            ExecStart = "${shellCfg.finalPackage}/bin/hecate-shell";
            Environment = lib.optional (
              !shellCfg.portalServices.enable
            ) "HECATE_SHELL_PANELS_OFF=portal,pairing,devices,osk,wisp";
            Restart = "on-failure";
            RestartSec = 1;
          };
          Install.WantedBy = [ "hecate-session.target" ];
        };

        # Autostarted apps that have a tray icon look for the tray as they start, so they wait
        # until the shell owns it (15 s at most: with the tray switched off, nothing will).
        systemd.user.services.hecate-tray-wait = {
          Unit = {
            Description = "Wait for the tray before autostarted apps";
            PartOf = [ "graphical-session.target" ];
            After = [ "hecate-shell.service" ];
          };
          Service = {
            # No RemainAfterExit: it has to wait again at every start of the session, also
            # after a crash that left the session's targets up.
            Type = "oneshot";
            ExecStart = "-${lib.getExe' pkgs.glib "gdbus"} wait --session --timeout 15 org.kde.StatusNotifierWatcher";
          };
          Install.WantedBy = [ "hecate-session.target" ];
        };
      })

      (lib.mkIf (shellCfg.enable && shellCfg.theming.qt) {
        # plasma-integration's platform theme reads kdeglobals and reloads on the shell's
        # D-Bus signal, as on Plasma.
        qt = {
          enable = true;
          platformTheme.name = lib.mkDefault "kde";
        };

        xdg.dataFile."color-schemes/Haiiro.colors".source = ./haiiro/Haiiro.colors;

        # The shell's settings write icons and fonts into kdeglobals, so it can't be a store
        # symlink. Seeded from nix/haiiro/kdeglobals when missing, or when it is still the
        # illogical-impulse Material seed of older versions.
        home.activation.hecateKdeglobals = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
          kdeglobals="${config.xdg.configHome}/kdeglobals"
          if [ -e "$kdeglobals" ] && grep -q '^ColorScheme=MaterialYouDark$' "$kdeglobals"; then
            run mv "$kdeglobals" "$kdeglobals.material-bak"
          fi
          if [ ! -e "$kdeglobals" ] && [[ ! -v DRY_RUN ]]; then
            mkdir -p "${config.xdg.configHome}"
            sed -e 's/@ICON_THEME@/${
              if shellCfg.theming.folderIcons then "Papirus-Dark" else "breeze-dark"
            }/' ${./haiiro/kdeglobals} > "$kdeglobals"
            chmod u+w "$kdeglobals"
          fi
          # A kdeglobals seeded before Cantrip still names the old face: switched once.
          ${builtins.readFile ./haiiro/cantrip-switch.sh}
          cantrip_kdeglobals "${config.xdg.stateHome}/hecate/cantrip-kdeglobals" "$kdeglobals"
        '';
      })

      (lib.mkIf (shellCfg.enable && shellCfg.theming.apps) (
        let
          dconf = lib.getExe pkgs.dconf;
          dbusRun = "${pkgs.dbus}/bin/dbus-run-session --dbus-daemon=${pkgs.dbus}/bin/dbus-daemon";
          font = "Cantrip 12";
          # Set once while unset, so a choice made in the shell's settings later stays.
          gsettings = {
            "/org/gnome/desktop/interface/gtk-theme" = "'adw-gtk3-dark'";
            "/org/gnome/desktop/interface/color-scheme" = "'prefer-dark'";
            "/org/gnome/desktop/interface/font-name" = "'${font}'";
            "/org/gnome/desktop/interface/document-font-name" = "'${font}'";
            "/org/gnome/desktop/interface/monospace-font-name" = "'${font}'";
          };
          kittyInclude = "include haiiro.conf";
          footInclude = "~/.config/foot/haiiro.ini";
        in
        {
          xdg.configFile = {
            "kitty/haiiro.conf".source = ./haiiro/kitty.conf;
            "foot/haiiro.ini".source = ./haiiro/foot.ini;
            "gtk-3.0/gtk.css".source = ./haiiro/gtk3.css;
            "gtk-4.0/gtk.css".source = ./haiiro/gtk4.css;
            "fontconfig/conf.d/50-haiiro-mono.conf".source = ./haiiro/50-haiiro-mono.conf;
          };

          # With Home Manager's kitty/foot modules on, the include goes into what they write
          # (first, so their settings win); without them, into a new config file below.
          programs.kitty.extraConfig = lib.mkIf config.programs.kitty.enable (lib.mkBefore kittyInclude);
          programs.foot.settings.main.include = lib.mkIf config.programs.foot.enable footInclude;

          home.activation.hecateAppTemplates = lib.hm.dag.entryAfter [ "linkGeneration" ] (
            lib.optionalString (!config.programs.kitty.enable) ''
              kitty="${config.xdg.configHome}/kitty/kitty.conf"
              if [ ! -e "$kitty" ] && [ ! -L "$kitty" ] && [[ ! -v DRY_RUN ]]; then
                mkdir -p "$(dirname "$kitty")"
                printf '%s\n' "# Seeded once by hecate's Home Manager module; yours to edit." "${kittyInclude}" > "$kitty"
              fi
            ''
            + lib.optionalString (!config.programs.foot.enable) ''
              foot="${config.xdg.configHome}/foot/foot.ini"
              if [ ! -e "$foot" ] && [ ! -L "$foot" ] && [[ ! -v DRY_RUN ]]; then
                mkdir -p "$(dirname "$foot")"
                {
                  echo "# Seeded once by hecate's Home Manager module; yours to edit."
                  [ ! -e /etc/xdg/foot/foot.ini ] || echo "include=/etc/xdg/foot/foot.ini"
                  echo "include=${footInclude}"
                } > "$foot"
              fi
            ''
            + ''
              hecate_dconf() {
                if [ -n "''${DBUS_SESSION_BUS_ADDRESS:-}" ]; then ${dconf} "$@"; else ${dbusRun} ${dconf} "$@"; fi
              }
            ''
            + lib.concatStrings (
              lib.mapAttrsToList (key: value: ''
                if [ -z "$(${dconf} read ${key} 2>/dev/null)" ]; then
                  run hecate_dconf write ${key} ${lib.escapeShellArg value} || true
                fi
              '') gsettings
            )
            + ''
              ${builtins.readFile ./haiiro/cantrip-switch.sh}
              dconf_read() { ${dconf} read "$1"; }
              cantrip_dconf "${config.xdg.stateHome}/hecate/cantrip-dconf" \
                /org/gnome/desktop/interface/{font-name,document-font-name,monospace-font-name}
            ''
          );
        }
      ))
    ]
  );
}
