# The shell binary on its own (crates/hecate-shell), as hecate-greetd runs it for the login
# screen. packages.hecate-shell wraps it with the tools it runs; see shell-package.nix.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  # The list of keyboard layouts Settings › keyboard offers.
  xkeyboard_config,
  # The faces the shell draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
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
    # Where the faces are, for the kit to find at run time when the wrapper's variable is gone.
    # Set here and not in the dependency build, so a font change rebuilds no dependency.
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # Where the list of keyboard layouts is (NixOS only links it under /run with an X server).
    HECATE_SHELL_XKB = "${xkeyboard_config}/share/X11/xkb";
    # Where the scripts it runs are, for it to find when the wrapper's variable is gone.
    HECATE_SHELL_SCRIPTS = "${common.scripts}";
    # Tests run in the separate `checks.test` derivation.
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
