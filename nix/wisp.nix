# Wisp (crates/hecate-wisp), hecate's process monitor: the `hecate-wisp` binary and its desktop
# entry. The Game Mode overlay is not a program of its own: it runs inside hecate-shell (a panel
# and a page of the pad menu), and `hecate-wisp --overlay` only asks the shell for it. The
# privileged helper (crates/hecate-wisp/helper: D-Bus service, polkit actions) is its own package
# (nix/wisp-helper.nix); `programs.hecate.wisp.enable` installs both. Without the helper Wisp
# still acts on the user's own processes.
{
  lib,
  craneLib,
  common,
  makeDesktopItem,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  # The faces it draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so the programs it starts don't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
  desktopItem = makeDesktopItem {
    name = "hecate-wisp";
    desktopName = "Wisp";
    genericName = "Process Monitor";
    comment = "Processes, load and temperatures; end or renice what runs";
    exec = "hecate-wisp";
    icon = "hecate-wisp";
    terminal = false;
    startupWMClass = "hecate-wisp";
    categories = [
      "System"
      "Monitor"
    ];
    keywords = [
      "process"
      "task"
      "monitor"
      "cpu"
      "memory"
      "kill"
      "hecate"
    ];
    actions = {
      overlay = {
        name = "Game overlay";
        exec = "hecate-wisp --overlay";
      };
      processes = {
        name = "Processes";
        exec = "hecate-wisp --page processes";
      };
    };
  };
in
craneLib.buildPackage (
  common.wispArgs
  // {
    cargoArtifacts = common.wispArtifacts;
    # Where the faces are, for the kit to find at run time. Set here and not in the dependency
    # build, so a font change rebuilds no dependency.
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-wisp
      install -Dm644 ${desktopItem}/share/applications/hecate-wisp.desktop \
        $out/share/applications/hecate-wisp.desktop
      install -Dm644 crates/hecate-wisp/data/hecate-wisp.svg \
        $out/share/icons/hicolor/scalable/apps/hecate-wisp.svg
    '';

    meta = {
      description = "Wisp: hecate's process monitor";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-wisp";
      platforms = lib.platforms.linux;
    };
  }
)
