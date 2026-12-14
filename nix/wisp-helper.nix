# Wisp's privileged helper (crates/hecate-wisp/helper): `hecate-wisp-helper`, the D-Bus system
# service that signals and renices processes of other users and stops system units once polkit
# said yes, with its bus policy, bus-activation file, systemd unit and polkit actions.
# `programs.hecate.wisp.enable` (nix/nixos-module.nix) installs it next to the app.
{
  lib,
  craneLib,
  common,
}:
craneLib.buildPackage (
  common.wispHelperArgs
  // {
    cargoArtifacts = common.wispHelperArtifacts;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;

    postInstall = ''
      dist=crates/hecate-wisp/helper/dist
      install -Dm644 $dist/org.hecate.WispHelper.conf -t $out/share/dbus-1/system.d
      install -Dm644 $dist/org.hecate.wisp.policy -t $out/share/polkit-1/actions
      mkdir -p $out/share/dbus-1/system-services $out/lib/systemd/system
      substitute $dist/org.hecate.WispHelper.service \
        $out/share/dbus-1/system-services/org.hecate.WispHelper.service --replace-fail @bin@ $out/bin
      substitute $dist/hecate-wisp-helper.service \
        $out/lib/systemd/system/hecate-wisp-helper.service --replace-fail @bin@ $out/bin
    '';

    meta = {
      description = "Wisp's privileged helper: signals and priority for other users' processes, behind polkit";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-wisp-helper";
      platforms = lib.platforms.linux;
    };
  }
)
