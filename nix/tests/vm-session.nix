{ self, pkgs }:

# XDG autostart in a hecate session, with the units the Home Manager module writes and a
# stand-in shell that is slow to own the tray: entries from /etc/xdg/autostart and from
# ~/.config/autostart run, and they find the tray there when they do.
let
  # Takes the tray's name after a few seconds, as the real shell does once it has started.
  # callPackage, for the `override` the module calls on the shell package.
  shell = pkgs.callPackage (
    {
      extraPackages ? [ ],
    }:
    pkgs.writeShellScriptBin "hecate-shell" ''
      sleep 5
      exec ${pkgs.dbus}/bin/dbus-test-tool black-hole --session --name=org.kde.StatusNotifierWatcher
    ''
  ) { };

  probe = pkgs.writeShellScript "autostart-probe" ''
    if ${pkgs.systemd}/bin/busctl --user status org.kde.StatusNotifierWatcher > /dev/null 2>&1; then
      echo tray > "/tmp/autostart-$1"
    else
      echo no-tray > "/tmp/autostart-$1"
    fi
  '';

  entry = name: ''
    [Desktop Entry]
    Type=Application
    Name=${name}
    Exec=${probe} ${name}
  '';

  turnedOff = pkgs.writeText "noisy-probe.desktop" (entry "noisy" + "Hidden=true\n");

  homeManager = self.inputs.home-manager;
in
pkgs.testers.runNixOSTest {
  name = "hecate-session";

  nodes.machine = {
    imports = [ homeManager.nixosModules.home-manager ];

    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };

    environment.etc."xdg/autostart/system-probe.desktop".text = entry "system";
    environment.etc."xdg/autostart/noisy-probe.desktop".text = entry "noisy";

    home-manager.useGlobalPkgs = true;
    home-manager.users.alice = {
      imports = [ self.homeManagerModules.default ];
      home.stateVersion = "25.11";
      xdg.configFile."autostart/user-probe.desktop".text = entry "user";

      wayland.windowManager.hecate = {
        enable = true;
        # No compositor runs here: only the units are under test.
        package = pkgs.emptyDirectory;
        validate = false;
        shell = {
          enable = true;
          package = shell;
          theming = {
            apps = false;
            qt = false;
            folderIcons = false;
          };
          dotfiles = [ ];
        };
      };
    };
  };

  testScript = ''
    def as_alice(cmd):
        return f"su - alice -c 'XDG_RUNTIME_DIR=/run/user/1000 {cmd}'"

    machine.wait_for_unit("home-manager-alice.service")
    machine.wait_for_unit("user@1000.service")
    # What hecate does at start: the session's variables, then the session target. The reload
    # makes sure the autostart generator has seen Home Manager's files.
    machine.succeed(as_alice("systemctl --user daemon-reload"))
    machine.succeed(as_alice("systemctl --user set-environment WAYLAND_DISPLAY=wayland-test XDG_CURRENT_DESKTOP=hecate"))
    machine.succeed(as_alice("systemctl --user start hecate-session.target"))

    for name in ["system", "user", "noisy"]:
        machine.wait_until_succeeds(f"test -s /tmp/autostart-{name}", timeout=120)
        seen = machine.succeed(f"cat /tmp/autostart-{name}").strip()
        assert seen == "tray", f"the {name} autostart entry ran before the tray was there: {seen}"

    machine.succeed(as_alice("systemctl --user is-active hecate-shell.service"))
    machine.succeed(as_alice("systemctl --user stop graphical-session.target hecate-session.target"))

    # A second login under the same user manager (lingering), with an entry added meanwhile and one
    # of the system's turned off, as Settings › startup apps does it.
    machine.succeed("rm /tmp/autostart-*")
    machine.succeed("install -o alice -m 644 ${turnedOff} /home/alice/.config/autostart/noisy-probe.desktop")
    machine.succeed(as_alice("cp -L .config/autostart/user-probe.desktop .config/autostart/later.desktop"))
    machine.succeed(as_alice("sed -i s/user$/later/ .config/autostart/later.desktop"))
    machine.succeed(as_alice("systemctl --user daemon-reload"))
    machine.succeed(as_alice("systemctl --user start hecate-session.target"))
    for name in ["system", "user", "later"]:
        machine.wait_until_succeeds(f"test -s /tmp/autostart-{name}", timeout=120)
        seen = machine.succeed(f"cat /tmp/autostart-{name}").strip()
        assert seen == "tray", f"second login: the {name} entry ran before the tray was there: {seen}"
    machine.succeed("sleep 5")
    machine.fail("test -e /tmp/autostart-noisy")

    # A login after a compositor crash: nothing stopped the targets, the shell is gone. The
    # commands are the ones hecate runs as it starts.
    machine.succeed("rm /tmp/autostart-*")
    machine.succeed(as_alice("systemctl --user stop hecate-shell.service"))
    machine.succeed(as_alice("systemctl --user daemon-reload"))
    machine.succeed(as_alice("systemctl --user stop xdg-desktop-autostart.target"))
    machine.succeed(as_alice("systemctl --user start hecate-session.target"))
    for name in ["system", "user", "later"]:
        machine.wait_until_succeeds(f"test -s /tmp/autostart-{name}", timeout=120)
        seen = machine.succeed(f"cat /tmp/autostart-{name}").strip()
        assert seen == "tray", f"after a crash: the {name} entry ran before the tray was there: {seen}"
  '';
}
