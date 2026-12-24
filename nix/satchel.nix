# Satchel (crates/hecate-satchel), hecate's file manager: the `hecate-satchel` binary, its
# desktop entry, and its admin helper `hecate-satchel-helper` with the helper's system bus
# service, bus policy, systemd unit and polkit actions (activated by `programs.hecate.satchel`).
# The FileManager1 activation file is kept aside under share/hecate-satchel/dbus-1/services:
# the module links it only when Satchel is the default file manager.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  mpv-unwrapped,
  # Reads PDF files for the previews, in a process of its own (flake.nix passes the package).
  hecate-lectern-helper,
  # The faces it draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so the apps Satchel opens don't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.satchelArgs
  // {
    cargoArtifacts = common.satchelArtifacts;
    # Where the faces are, for the kit to find at run time. Set here and not in the dependency
    # build, so a font change rebuilds no dependency.
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # libmpv for video and audio previews, opened only when one plays (hecate-mpv's dlopen).
    HECATE_LIBMPV = "${lib.getLib mpv-unwrapped}/lib/libmpv.so.2";
    # What draws the previews of PDF files.
    HECATE_LECTERN_HELPER = lib.getExe hecate-lectern-helper;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-satchel

      data=crates/hecate-satchel/data
      dist=crates/hecate-satchel/helper/dist
      install -Dm644 $data/hecate-satchel.desktop $out/share/applications/hecate-satchel.desktop
      install -Dm644 $data/org.freedesktop.FileManager1.service \
        $out/share/hecate-satchel/dbus-1/services/org.freedesktop.FileManager1.service
      substituteInPlace $out/share/hecate-satchel/dbus-1/services/org.freedesktop.FileManager1.service \
        --replace-fail @out@ $out

      install -Dm644 $dist/org.hecate.SatchelHelper.service \
        $out/share/dbus-1/system-services/org.hecate.SatchelHelper.service
      install -Dm644 $dist/org.hecate.SatchelHelper.conf $out/share/dbus-1/system.d/org.hecate.SatchelHelper.conf
      install -Dm644 $dist/hecate-satchel-helper.service $out/lib/systemd/system/hecate-satchel-helper.service
      install -Dm644 $dist/org.hecate.satchel.policy $out/share/polkit-1/actions/org.hecate.satchel.policy
      substituteInPlace $out/share/dbus-1/system-services/org.hecate.SatchelHelper.service \
        $out/lib/systemd/system/hecate-satchel-helper.service \
        --replace-fail @bin@ $out/bin
    '';

    meta = {
      description = "Satchel: hecate's keyboard-first file manager";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-satchel";
      platforms = lib.platforms.linux;
    };
  }
)
