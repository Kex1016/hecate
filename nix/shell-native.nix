# The native shell binary (crates/hecate-shell). packages.hecate-shell wraps it next to the
# QML tree until the QML shell is gone; see shell-package.nix.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). Kept in the RPATH rather than LD_LIBRARY_PATH so spawned applications don't
  # inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.shellArgs
  // {
    cargoArtifacts = common.shellArtifacts;
    # Tests run in the separate `checks.test` derivation, which also has the QML tree.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-shell
    '';

    meta = {
      description = "The native haiiro shell for hecate";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-shell";
      platforms = lib.platforms.linux;
    };
  }
)
