# `pkgs.testers.runNixOSTest` for every VM test here, with one more check at the end: no program
# crashed. A test that is done with a program doesn't notice when it crashes as it closes, but the
# kernel logs it. A program the test ends with `kill -SEGV` is not logged there and passes.
pkgs: test:
let
  crashCheck = ''

    # --- added by vm-test.nix ---
    for vm_checked in machines:
        vm_checked.succeed("journalctl --sync")
        vm_kernel_log = vm_checked.succeed("journalctl --no-pager -o short-monotonic _TRANSPORT=kernel")
        vm_crashes = [
            line
            for line in vm_kernel_log.splitlines()
            if any(said in line for said in ("segfault at", "general protection fault", "trap invalid opcode"))
        ]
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
