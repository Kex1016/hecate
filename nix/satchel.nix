# Satchel (crates/hecate-satchel), hecate's file manager: the `hecate-satchel` binary. The
# desktop entry, the FileManager1 service and the admin helper come with F2b.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  mpv-unwrapped,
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
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-satchel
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
