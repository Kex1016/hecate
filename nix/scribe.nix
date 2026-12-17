# Scribe (crates/hecate-scribe), hecate's text editor: `hecate-scribe`, its desktop entry and
# icon, and `hecate-scribe-helper`, the polkit-checked save-as-root service with its D-Bus,
# systemd and polkit files. `programs.hecate.scribe.enable` (nix/nixos-module.nix) installs it.
{
  lib,
  craneLib,
  common,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  # The faces it draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so what Scribe starts doesn't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.scribeArgs
  // {
    cargoArtifacts = common.scribeArtifacts;
    # Where the faces are, for the kit to find at run time. Set here and not in the dependency
    # build, so a font change rebuilds no dependency.
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-scribe
      dist=crates/hecate-scribe/dist
      install -Dm644 $dist/moe.haiiro.scribe.desktop -t $out/share/applications
      install -Dm644 $dist/moe.haiiro.scribe.svg -t $out/share/icons/hicolor/scalable/apps
      install -Dm644 $dist/org.hecate.ScribeHelper.conf -t $out/share/dbus-1/system.d
      install -Dm644 $dist/org.hecate.scribe.policy -t $out/share/polkit-1/actions
      mkdir -p $out/share/dbus-1/system-services $out/lib/systemd/system
      substitute $dist/org.hecate.ScribeHelper.service \
        $out/share/dbus-1/system-services/org.hecate.ScribeHelper.service --replace-fail @bin@ $out/bin
      substitute $dist/hecate-scribe-helper.service \
        $out/lib/systemd/system/hecate-scribe-helper.service --replace-fail @bin@ $out/bin
    '';

    meta = {
      description = "Scribe: hecate's text editor for config files and quick edits";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-scribe";
      platforms = lib.platforms.linux;
    };
  }
)
