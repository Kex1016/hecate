# NixOS VM test for programs.hecate.wisp's privileged helper (crates/hecate-wisp/helper): the bus
# starts it, polkit decides (a rule says yes to alice; bob has no agent, so no), and each verb
# acts on a process bob owns (signal, nice, I/O priority) or a system unit (stop, kill, weights),
# refuses what it must (pid 1, init.scope, signals and ranges it doesn't offer) and answers
# `stale` for a pid that is another process now. The client is Wisp's own call in Python
# (crates/hecate-wisp/helper/src/client.rs).
# `stubApp` swaps the app package for an empty one, so a run on a machine without the GUI stack
# built tests the helper alone; CI runs the real one (desktop entry and icon included).
{
  self,
  pkgs,
  stubApp ? false,
}:
let
  client =
    pkgs.writers.writePython3Bin "wisp-call"
      {
        libraries = [ pkgs.python3Packages.dbus-python ];
        flakeIgnore = [ "E501" ];
      }
      ''
        import sys

        import dbus


        def start_time(pid):
            with open(f"/proc/{pid}/stat") as f:
                rest = f.read().rsplit(")", 1)[1].split()
            return int(rest[19])


        def targets(pid, start):
            pid = int(pid)
            s = start_time(pid) if start is None else start
            return dbus.Array(
                [dbus.Struct((dbus.UInt32(pid), dbus.UInt64(s)), signature="ut")],
                signature="(ut)",
            )


        args = sys.argv[1:]
        start = None
        if "--start" in args:
            i = args.index("--start")
            start = int(args[i + 1])
            args = args[:i] + args[i + 2:]
        verb, rest = args[0], args[1:]
        helper = dbus.Interface(
            dbus.SystemBus().get_object("org.hecate.WispHelper", "/org/hecate/WispHelper"),
            "org.hecate.WispHelper1",
        )
        try:
            if verb == "signal":
                out = helper.Signal(targets(rest[0], start), dbus.Int32(int(rest[1])), timeout=120)
            elif verb == "renice":
                out = helper.Renice(targets(rest[0], start), dbus.Int32(int(rest[1])), timeout=120)
            elif verb == "ioprio":
                out = helper.SetIoPriority(targets(rest[0], start), dbus.UInt32(int(rest[1])), dbus.UInt32(int(rest[2])), timeout=120)
            elif verb == "stop-unit":
                out = helper.StopUnit(rest[0], timeout=120)
            elif verb == "kill-unit":
                out = helper.KillUnit(rest[0], dbus.Int32(int(rest[1])), timeout=120)
            elif verb == "weights":
                out = helper.SetUnitWeights(rest[0], dbus.UInt64(int(rest[1])), dbus.UInt64(int(rest[2])), timeout=120)
            else:
                sys.exit(f"unknown verb {verb}")
        except dbus.DBusException as e:
            print(e.get_dbus_name(), e.get_dbus_message())
            sys.exit(2)
        for o in out or []:
            print(int(o[0]), str(o[1]), str(o[2]))
        print("done")
      '';
in
pkgs.testers.runNixOSTest {
  name = "hecate-wisp-helper";
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate.wisp.enable = true;
      programs.hecate.wisp.package = pkgs.lib.mkIf stubApp (pkgs.runCommand "wisp-stub" { } "mkdir $out");
      users.users.alice.isNormalUser = true;
      users.users.bob.isNormalUser = true;
      security.polkit.extraConfig = ''
        polkit.addRule(function(action, subject) {
          if (action.id.indexOf("org.hecate.wisp.") == 0 && subject.user == "alice") {
            return polkit.Result.YES;
          }
        });
      '';
      environment.systemPackages = [
        client
        pkgs.util-linux
      ];
    };

  testScript = ''
    def call(user, args, ok=True):
        cmd = f"su - {user} -c 'wisp-call {args}'"
        if ok:
            return machine.succeed(cmd)
        status, out = machine.execute(cmd)
        assert status != 0, f"{cmd} should have failed: {out}"
        return out

    def unit(name):
        machine.succeed(f"systemd-run --uid=bob --unit={name} sleep 600")
        machine.wait_until_succeeds(f"systemctl is-active {name}.service")
        return machine.succeed(f"systemctl show -p MainPID --value {name}.service").strip()

    machine.wait_for_unit("multi-user.target")

    with subtest("the desktop entry, icon, helper files and polkit actions are installed"):
        sw = "/run/current-system/sw"
        if not ${if stubApp then "True" else "False"}:
            machine.succeed(f"test -e {sw}/share/applications/hecate-wisp.desktop")
            machine.succeed(f"test -e {sw}/share/icons/hicolor/scalable/apps/hecate-wisp.svg")
        machine.succeed(f"test -e {sw}/share/polkit-1/actions/org.hecate.wisp.policy")
        machine.succeed("systemctl cat hecate-wisp-helper.service")

    bob = unit("bobs-sleep")

    with subtest("alice renices and sets the I/O priority of bob's process"):
        out = call("alice", f"renice {bob} 7")
        assert f"{bob} ok" in out, out
        assert machine.succeed(f"ps -o ni= -p {bob}").strip() == "7"
        out = call("alice", f"ioprio {bob} 3 0")
        assert f"{bob} ok" in out, out
        assert "idle" in machine.succeed(f"ionice -p {bob}")
        out = call("alice", f"renice {bob} -5")
        assert f"{bob} ok" in out, out
        assert machine.succeed(f"ps -o ni= -p {bob}").strip() == "-5"

    with subtest("bob has no say from polkit"):
        out = call("bob", f"signal {bob} 15", ok=False)
        assert "NotAuthorized" in out, out
        machine.succeed(f"kill -0 {bob}")

    with subtest("a pid that is another process now is stale, and nothing happens"):
        out = call("alice", f"signal {bob} 15 --start 1")
        assert f"{bob} stale" in out, out
        machine.succeed(f"kill -0 {bob}")

    with subtest("pid 1 and signals the helper doesn't offer are refused"):
        out = call("alice", "signal 1 15")
        assert "1 refused" in out, out
        out = call("alice", f"signal {bob} 11", ok=False)
        assert "Invalid" in out, out
        out = call("alice", f"renice {bob} 25", ok=False)
        assert "Invalid" in out, out

    with subtest("stop, continue and end bob's process"):
        out = call("alice", f"signal {bob} 19")
        assert f"{bob} ok" in out, out
        machine.wait_until_succeeds(f"grep -q ' T ' /proc/{bob}/stat")
        call("alice", f"signal {bob} 18")
        machine.wait_until_fails(f"grep -q ' T ' /proc/{bob}/stat")
        out = call("alice", f"signal {bob} 15")
        assert f"{bob} ok" in out, out
        machine.wait_until_fails("systemctl is-active bobs-sleep.service")

    with subtest("a system unit: weights, then kill"):
        unit("bobs-weight")
        call("alice", "weights bobs-weight.service 200 300")
        assert machine.succeed("systemctl show -p CPUWeight --value bobs-weight.service").strip() == "200"
        assert machine.succeed("systemctl show -p IOWeight --value bobs-weight.service").strip() == "300"
        out = call("alice", "weights bobs-weight.service 0 0", ok=False)
        assert "Invalid" in out, out
        call("alice", "kill-unit bobs-weight.service 15")
        machine.wait_until_fails("systemctl is-active bobs-weight.service")

    with subtest("a system unit: stop; init.scope and odd names are refused"):
        unit("bobs-stop")
        call("alice", "stop-unit bobs-stop.service")
        machine.wait_until_fails("systemctl is-active bobs-stop.service")
        out = call("alice", "stop-unit init.scope", ok=False)
        assert "Invalid" in out, out
        out = call("alice", "stop-unit ../etc", ok=False)
        assert "Invalid" in out, out
        out = call("bob", "stop-unit bobs-stop.service", ok=False)
        assert "NotAuthorized" in out, out

    with subtest("the helper leaves when idle"):
        machine.wait_until_fails("systemctl is-active hecate-wisp-helper.service", timeout=120)
  '';
}
