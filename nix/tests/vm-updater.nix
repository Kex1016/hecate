# NixOS VM test for the updater's start script (crates/hecate-shell/scripts/updater/start.sh): an
# update that switches restarts the shell in its middle, and goes on to its end. Home Manager
# starts the stand-in for the shell, as it starts the real one, and the switch is a real one to a
# system whose stand-in is another, so that it is stopped and started.
{ self, pkgs }:
let
  scripts = "${../../crates/hecate-shell/scripts}";
  # What panels/updater/apply.rs runs, sudo's password included.
  standIn =
    tag:
    pkgs.writeShellScript "shell-stand-in-${tag}" ''
      echo "${tag} up"
      while [ ! -e /tmp/go-${tag} ]; do sleep 0.2; done
      echo ash | /run/wrappers/bin/sudo -S -k -p "" env "PATH=/run/current-system/sw/bin" \
        bash ${scripts}/updater/start.sh /run/hecate-update ${updater} switch run-1 2>&1
      echo "started: $?" > /tmp/started
      sleep infinity
    '';
  updater = pkgs.writeShellScript "update-cakeos" ''
    echo "==> Rebuilding the system ($*)"
    /run/current-system/specialisation/next/bin/switch-to-configuration test || exit
    echo "==> Rebuild completed"
    echo recorded > /var/log/recorded
  '';
  service = tag: {
    Service.ExecStart = "${standIn tag}";
    Install.WantedBy = [ "default.target" ];
  };
in
import ./vm-test.nix pkgs {
  name = "hecate-updater";

  nodes.machine =
    { lib, ... }:
    {
      imports = [ self.inputs.home-manager.nixosModules.home-manager ];
      virtualisation.cores = 2;
      system.switch.enable = true;
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        password = "ash";
        extraGroups = [ "wheel" ];
        linger = true;
      };
      # an account beside hers, with the same main group
      users.users.bob.isNormalUser = true;
      home-manager.useGlobalPkgs = true;
      home-manager.users.alice = {
        home.stateVersion = "25.11";
        systemd.user.services.hecate-shell = service "first";
      };
      specialisation.next.configuration = {
        environment.etc."next".text = "";
        home-manager.users.alice.systemd.user.services.hecate-shell = lib.mkForce (service "second");
      };
    };

  testScript = ''
    def shell_says(words):
        machine.wait_until_succeeds(f"journalctl _UID=1000 -o cat | grep -qx '{words}'", timeout=300)


    machine.wait_for_unit("multi-user.target")
    shell_says("first up")
    machine.fail("test -e /etc/next")
    machine.succeed("touch /tmp/go-first")
    machine.wait_until_succeeds("grep -qx 'started: 0' /tmp/started", timeout=120)
    print(machine.succeed("systemctl status hecate-update.service --no-pager"))

    with subtest("The switch restarts the shell"):
        shell_says("second up")

    with subtest("The update goes on to its end"):
        machine.wait_until_succeeds("test -e /run/hecate-update/exit", timeout=300)
        said = machine.succeed("cat /run/hecate-update/log")
        print(said)
        machine.succeed("test \"$(cat /run/hecate-update/exit)\" = 0")
        machine.succeed("test -e /etc/next && test -e /var/log/recorded")
        assert "(apply --mode switch)" in said and "==> Rebuild completed" in said, said

    with subtest("Who started it can read how it went, and nobody else"):
        machine.succeed("su alice -s /bin/sh -c 'cat /run/hecate-update/log /run/hecate-update/run'")
        machine.fail("su bob -s /bin/sh -c 'cat /run/hecate-update/log'")
        machine.fail("su nobody -s /bin/sh -c 'cat /run/hecate-update/log'")
        machine.succeed("grep -qx 'run-1 1000 switch' /run/hecate-update/run")
  '';
}
