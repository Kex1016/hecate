# NixOS VM test for programs.hecate.scribe's save-as-root helper (crates/hecate-scribe/src/helper):
# the bus starts it, polkit decides (a rule says yes to alice; bob has no agent, so no), and the
# write keeps owner and mode, refuses links, the Nix store, folders a user owns and a file that
# changed since it was read. The client is a few lines of Python making Scribe's one call.
{ self, pkgs }:
let
  # `save <path> <text> [--ino N] [--size N]`: what Scribe's client does (crates/hecate-scribe/
  # src/helper/client.rs): the text in a memfd, the file as it was read when it exists.
  client =
    pkgs.writers.writePython3Bin "scribe-save"
      {
        libraries = [ pkgs.python3Packages.dbus-python ];
        flakeIgnore = [ "E501" ];
      }
      ''
        import os
        import sys

        import dbus

        path, text = sys.argv[1], sys.argv[2]
        exists, dev, ino, size, mtime = False, 0, 0, 0, 0
        try:
            st = os.lstat(path)
            exists, dev, ino, size, mtime = True, st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns
        except FileNotFoundError:
            pass
        if "--ino" in sys.argv:
            ino = int(sys.argv[sys.argv.index("--ino") + 1])
        if "--size" in sys.argv:
            size = int(sys.argv[sys.argv.index("--size") + 1])
        seen = dbus.Struct(
            (
                dbus.UInt64(dev),
                dbus.UInt64(ino),
                dbus.UInt64(size),
                dbus.Int64(mtime // 10**9),
                dbus.Int64(mtime % 10**9),
            ),
            signature="tttxx",
        )
        fd = os.memfd_create("scribe")
        os.write(fd, text.encode())
        bus = dbus.SystemBus()
        helper = dbus.Interface(
            bus.get_object("org.hecate.ScribeHelper", "/org/hecate/ScribeHelper"),
            "org.hecate.ScribeHelper1",
        )
        try:
            got = helper.Save(path, dbus.types.UnixFd(fd), exists, seen, timeout=120)
            print("saved", int(got[0]), int(got[1]))
        except dbus.DBusException as e:
            print(e.get_dbus_name(), e.get_dbus_message())
            sys.exit(2)
      '';
in
pkgs.testers.runNixOSTest {
  name = "hecate-scribe-helper";
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate.scribe.enable = true;
      users.users.alice.isNormalUser = true;
      users.users.bob.isNormalUser = true;
      security.polkit.extraConfig = ''
        polkit.addRule(function(action, subject) {
          if (action.id == "org.hecate.scribe.save" && subject.user == "alice") {
            return polkit.Result.YES;
          }
        });
      '';
      environment.systemPackages = [ client ];
    };

  testScript = ''
    def save(user, args, ok=True):
        cmd = f"su - {user} -c 'scribe-save {args}'"
        if ok:
            return machine.succeed(cmd)
        status, out = machine.execute(cmd)
        assert status != 0, f"{cmd} should have failed: {out}"
        return out

    machine.wait_for_unit("multi-user.target")
    machine.succeed("printf 'old\\n' > /etc/scribe-test.conf && chown root:wheel /etc/scribe-test.conf && chmod 0640 /etc/scribe-test.conf")

    with subtest("the desktop entry, icon and helper files are installed"):
        machine.succeed("test -e /run/current-system/sw/share/applications/moe.haiiro.scribe.desktop")
        machine.succeed("test -e /run/current-system/sw/share/icons/hicolor/scalable/apps/moe.haiiro.scribe.svg")
        machine.succeed("test -e /run/current-system/sw/share/polkit-1/actions/org.hecate.scribe.policy")
        machine.succeed("systemctl cat hecate-scribe-helper.service")

    with subtest("alice saves a root file: new text, owner and mode kept"):
        out = save("alice", "/etc/scribe-test.conf new-text")
        assert out.startswith("saved"), out
        machine.succeed("grep -qx new-text /etc/scribe-test.conf")
        assert machine.succeed("stat -c '%U:%G %a' /etc/scribe-test.conf").strip() == "root:wheel 640"
        machine.succeed("systemctl is-active hecate-scribe-helper.service")

    with subtest("bob has no say from polkit"):
        out = save("bob", "/etc/scribe-test.conf bob", ok=False)
        assert "NotAuthorized" in out, out
        machine.succeed("grep -qx new-text /etc/scribe-test.conf")

    with subtest("a file that changed since it was read is stale"):
        out = save("alice", "/etc/scribe-test.conf late --ino 1", ok=False)
        assert "Stale" in out, out
        # The same inode, written to in place: it was shorter when the editor read it.
        out = save("alice", "/etc/scribe-test.conf late --size 4", ok=False)
        assert "Stale" in out, out

    with subtest("a new file is root's, 0644"):
        save("alice", "/etc/scribe-new.conf fresh")
        assert machine.succeed("stat -c '%U %a' /etc/scribe-new.conf").strip() == "root 644"

    with subtest("links, the Nix store and user-owned folders are refused"):
        machine.succeed("ln -s /etc/scribe-test.conf /etc/scribe-link.conf")
        out = save("alice", "/etc/scribe-link.conf via-link", ok=False)
        assert "Refused" in out, out
        store = machine.succeed("readlink -f /run/current-system/sw/bin/scribe-save").strip()
        out = save("alice", f"{store} nope", ok=False)
        assert "Refused" in out, out
        machine.succeed("mkdir -p /srv/bobs && touch /srv/bobs/root.conf && chown bob /srv/bobs")
        out = save("alice", "/srv/bobs/root.conf nope", ok=False)
        assert "Refused" in out, out
        out = save("alice", "/etc/../etc/scribe-test.conf nope", ok=False)
        assert "Invalid" in out, out
        machine.succeed("grep -qx new-text /etc/scribe-test.conf")

    with subtest("the helper leaves when idle"):
        machine.wait_until_fails("systemctl is-active hecate-scribe-helper.service", timeout=90)
  '';
}
