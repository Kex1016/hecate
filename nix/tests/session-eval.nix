{ self, pkgs }:

# The NixOS module's session wiring, evaluated only (nothing of hecate is built):
# every backend a portals.conf names is installed, with Crossroads on and off, and the shell's
# power profiles have their daemon, without tripping over the other power managers' defaults.
let
  inherit (pkgs) lib;

  dummy = pkgs.emptyDirectory;

  eval =
    extra:
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      system = pkgs.stdenv.hostPlatform.system;
      modules = [
        self.nixosModules.default
        {
          nixpkgs.pkgs = pkgs;
          system.stateVersion = "25.11";
          programs.hecate = {
            enable = true;
            package = dummy;
            shell.enable = true;
            fonts.enable = false;
          };
        }
        extra
      ];
    }).config;

  backends = {
    gtk = "xdg-desktop-portal-gtk";
    wlr = "xdg-desktop-portal-wlr";
    hecate = "hecate-crossroads";
    gnome-keyring = "gnome-keyring";
  };

  # The backends a resources/*.conf sends an interface to, first choice only: the ones after
  # a `;` are fall-backs.
  wanted =
    file:
    lib.unique (
      map (line: lib.head (lib.splitString ";" (lib.elemAt (lib.splitString "=" line) 1))) (
        lib.filter (line: lib.hasInfix "=" line && !lib.hasPrefix "#" line) (
          lib.splitString "\n" (builtins.readFile file)
        )
      )
    );

  installed = config: map lib.getName config.xdg.portal.extraPortals;

  portals =
    name: config: file:
    map (backend: "${name}: ${backend} is named in portals.conf and not installed") (
      lib.filter (backend: !lib.elem backends.${backend} (installed config)) (wanted file)
    );

  plain = eval { };
  crossroads = eval { programs.hecate.crossroads.enable = true; };
  ppd = config: config.services.power-profiles-daemon.enable;

  failures =
    portals "crossroads off" plain ../../resources/hecate-portals.conf
    ++ portals "crossroads on" crossroads ../../resources/hecate-portals-crossroads.conf
    ++ lib.optional (!ppd plain) "shell.enable does not turn on power-profiles-daemon"
    # nixos-hardware's laptop profile turns tlp on when nothing else manages power.
    ++ lib.optional (
      !ppd (
        eval (
          { config, ... }:
          {
            services.tlp.enable = lib.mkDefault (!config.services.power-profiles-daemon.enable);
          }
        )
      )
    ) "the laptop profile's tlp default turns power-profiles-daemon off"
    ++ lib.optional (ppd (eval {
      services.tuned.enable = true;
    })) "power-profiles-daemon is on beside tuned, which serves the same D-Bus name";
in
pkgs.runCommand "hecate-session-eval" { failures = lib.concatLines failures; } ''
  if [ -n "$failures" ]; then
    printf '%s' "$failures"
    exit 1
  fi
  touch $out
''
