# Seance (crates/hecate-seance), hecate's terminal: the `hecate-seance` binary, its desktop entry (with
# the keys `xdg-terminal-exec` starts it by) and its icon.
{
  lib,
  craneLib,
  common,
  desktop-file-utils,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  # A program that asks for the clipboard is told what is on it only after a yes, which shows it first;
  # links open with xdg-open.
  wl-clipboard,
  xdg-utils,
  # fc-match says which fonts have the letters its own faces lack, such as a Nerd Font's icons.
  fontconfig,
  # The bell's sound, for those who want one.
  pulseaudio,
  sound-theme-freedesktop,
  # The faces it draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so the programs in it don't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.seanceArgs
  // {
    cargoArtifacts = common.seanceArtifacts;
    # Where the faces are, for the kit to find at run time. Set here and not in the dependency
    # build, so a font change rebuilds no dependency.
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # Seance's own tools. Built in and not in a wrapper, whose PATH every program in the terminal would have.
    HECATE_SEANCE_TOOLS = lib.makeBinPath [
      wl-clipboard
      xdg-utils
      fontconfig
      pulseaudio
    ];
    HECATE_SEANCE_SOUNDS = "${sound-theme-freedesktop}/share/sounds/freedesktop/stereo";
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-seance
      install -Dm644 crates/hecate-seance/data/hecate-seance.desktop -t $out/share/applications
      install -Dm644 crates/hecate-seance/data/hecate-seance.svg -t $out/share/icons/hicolor/scalable/apps
    '';

    doInstallCheck = true;
    nativeInstallCheckInputs = [ desktop-file-utils ];
    installCheckPhase = ''
      desktop-file-validate $out/share/applications/hecate-seance.desktop
      $out/bin/hecate-seance --version
    '';

    meta = {
      description = "Seance: hecate's terminal";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-seance";
      platforms = lib.platforms.linux;
    };
  }
)
