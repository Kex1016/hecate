# Lectern (crates/hecate-lectern), hecate's PDF viewer: the `hecate-lectern` binary, its desktop
# entry and its icon. Files are read by hecate-lectern-helper (nix/lectern-helper.nix), whose path is
# built in.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  # The faces it draws in and the process that reads the files (flake.nix passes both packages).
  haiiro-fonts,
  hecate-lectern-helper,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so the apps Lectern opens don't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.lecternArgs
  // {
    # Satchel's dependency build: Satchel embeds the pages, so Lectern's crates are among its own.
    cargoArtifacts = common.satchelArtifacts;
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    HECATE_LECTERN_HELPER = lib.getExe hecate-lectern-helper;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-lectern
      install -Dm644 crates/hecate-lectern/data/hecate-lectern.desktop $out/share/applications/hecate-lectern.desktop
      install -Dm644 crates/hecate-lectern/data/hecate-lectern.svg $out/share/icons/hicolor/scalable/apps/hecate-lectern.svg
    '';

    meta = {
      description = "Lectern: hecate's PDF viewer";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-lectern";
      platforms = lib.platforms.linux;
    };
  }
)
