# NixOS VM test for a password change in Settings › you (panels/settings/user/passwd.rs): the login
# keyring learns the new password with it, so the next login opens it and the calendars and iCloud
# find their secrets, and a change that fails leaves the keyring alone. `passwd` is started as the
# page starts it: from outside the login's own terminal, through pipes, with an environment of its
# own.
{ self, pkgs }:
let
  # Only the module's PAM and keyring settings are under test: no compositor is built.
  compositor =
    pkgs.runCommand "hecate-stand-in"
      {
        passthru.providedSessions = [ "hecate" ];
      }
      ''
        mkdir -p $out/share/wayland-sessions $out/share/hecate
        printf '[Desktop Entry]\nType=Application\nName=hecate\nExec=true\n' \
          > $out/share/wayland-sessions/hecate.desktop
        printf '[preferred]\ndefault=gtk\n' > $out/share/hecate/hecate-portals-gtk.conf
      '';
in
import ./vm-test.nix pkgs {
  name = "hecate-passwd";

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate = {
        enable = true;
        package = compositor;
        shell.enable = true;
        fonts.enable = false;
      };
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        initialPassword = "ash-and-lanterns";
      };
      environment.systemPackages = [ pkgs.libsecret ];
    };

  testScript = ''
    OLD, NEW, FAILED = "ash-and-lanterns", "moth-and-candle", "salt-and-thistle"
    KEYRING = "/home/alice/.local/share/keyrings/login.keyring"


    def log_in(password):
        # The keys come from a virtio keyboard the guest sets up late in the boot: a name typed
        # while it appears is lost in part, and login reports an unknown user.
        machine.wait_until_succeeds("grep -q 'QEMU Virtio Keyboard' /proc/bus/input/devices")
        # The framebuffer console appears late too, and the console is set up again when it does:
        # keys typed meanwhile are lost, and login refuses the password.
        machine.wait_until_succeeds("test -e /sys/class/graphics/fb0")
        machine.succeed("udevadm settle")
        machine.wait_until_fails("systemctl list-jobs --no-legend | grep -q vconsole")
        machine.wait_until_tty_matches("1", "login: ")
        machine.send_chars("alice\n")
        machine.wait_until_tty_matches("1", "Password: ")
        machine.send_chars(password + "\n")
        machine.wait_until_succeeds("pgrep -u alice -t tty1 bash")


    def log_out():
        machine.succeed("loginctl terminate-user alice")
        machine.wait_until_fails("pgrep -u alice")
        machine.succeed("systemctl restart getty@tty1.service")


    def as_alice(cmd):
        env = "XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus"
        return machine.execute(f"runuser -u alice -- env {env} timeout 30 {cmd}")


    def change(old, new):
        answers = f"(echo {old}; sleep 3; echo {new}; sleep 3; echo {new})"
        run = "runuser -u alice -- env -i LC_ALL=C XDG_RUNTIME_DIR=/run/user/1000 /run/wrappers/bin/passwd"
        status, out = machine.execute(f"{answers} | {run} 2>&1")
        print(out)
        return status == 0


    def the_secret_is_there():
        status, out = as_alice("secret-tool lookup what calendar")
        assert (status, out.strip()) == (0, "tea"), f"the keyring stayed locked: {status} {out}"


    machine.wait_for_unit("multi-user.target")

    with subtest("the first login makes the keyring, and a secret goes in"):
        log_in(OLD)
        status, out = as_alice("sh -c 'printf tea | secret-tool store --label=test what calendar'")
        assert status == 0, out
        machine.succeed(f"test -e {KEYRING}")

    with subtest("the page's password change goes through"):
        assert change(OLD, NEW), "passwd refused the change"

    with subtest("the next login opens the keyring with the new password"):
        log_out()
        log_in(NEW)
        the_secret_is_there()

    with subtest("a change that can't be written leaves the keyring alone"):
        machine.succeed("chattr +i /etc/shadow")
        assert not change(NEW, FAILED), "passwd changed a password it could not write"
        machine.succeed("chattr -i /etc/shadow")
        log_out()
        log_in(NEW)
        the_secret_is_there()
  '';
}
