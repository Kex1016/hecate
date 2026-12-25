# `pkgs.testers.runNixOSTest` for every VM test here, with one more check at the end: no program
# crashed. A test that is done with a program doesn't notice when it crashes as it closes, but the
# logs do. Two of them, since neither has it all:
#
# - The kernel logs the faults it finds itself, of any program. One that is ended with `kill -SEGV`
#   is not in there and passes.
# - systemd-coredump logs every way to crash, so also abort() (glibc on broken memory, a stack
#   overflow in Rust) and SIGBUS. Only hecate's programs count there: a test may crash another one
#   on purpose, and a machine that sleeps gets systemd's watchdog to abort services.
pkgs: test:
let
  crashCheck = ''

    # --- added by vm-test.nix ---
    import json as vm_json

    for vm_checked in machines:
        # a big program's core takes a while, and is logged only then
        vm_checked.wait_until_fails("pgrep -x systemd-coredum", timeout=300)
        vm_checked.succeed("journalctl --sync")
        vm_kernel_log = vm_checked.succeed("journalctl --no-pager -o short-monotonic _TRANSPORT=kernel")
        vm_crashes = [
            line
            for line in vm_kernel_log.splitlines()
            if any(said in line for said in ("segfault at", "general protection fault", "trap invalid opcode"))
        ]
        vm_cores = vm_checked.succeed(
            "journalctl --no-pager -o json --output-fields=COREDUMP_EXE,COREDUMP_SIGNAL_NAME,COREDUMP_PID "
            "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1"
        )
        for vm_core in map(vm_json.loads, vm_cores.splitlines()):
            if "hecate" in str(vm_core.get("COREDUMP_EXE")):
                vm_crashes.append(" ".join(str(value) for key, value in vm_core.items() if key.startswith("COREDUMP_")))
        assert not vm_crashes, "a program crashed:\n" + "\n".join(vm_crashes)
  '';
in
pkgs.testers.runNixOSTest (
  test
  // {
    testScript =
      if builtins.isFunction test.testScript then
        # with the names it takes: the module system passes only those
        pkgs.lib.setFunctionArgs (args: test.testScript args + crashCheck) (
          builtins.functionArgs test.testScript
        )
      else
        test.testScript + crashCheck;
  }
)
