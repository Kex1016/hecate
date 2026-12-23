# Scry (crates/hecate-scry), hecate's viewer: the `hecate-scry` binary, its desktop entry
# (with the media types it opens) and its icon.
{
  lib,
  craneLib,
  common,
  makeWrapper,
  libGL,
  vulkan-loader,
  wayland,
  libxkbcommon,
  mpv-unwrapped,
  ffmpegthumbnailer,
  wl-clipboard,
  # The faces it draws in (flake.nix passes packages.haiiro-fonts).
  haiiro-fonts,
}:
let
  # Loaded with dlopen at runtime (wgpu's Vulkan and EGL backends, the Wayland client and
  # xkbcommon). In the RPATH, not LD_LIBRARY_PATH, so the apps Scry opens don't inherit it.
  dlopenLibs = [
    wayland
    libGL
    vulkan-loader
    libxkbcommon
  ];
in
craneLib.buildPackage (
  common.scryArgs
  // {
    # Satchel's dependency build: Scry's crates are a subset of Satchel's (Satchel embeds the
    # viewer widget), so the viewer needs no dependency build of its own.
    cargoArtifacts = common.satchelArtifacts;
    nativeBuildInputs = common.scryArgs.nativeBuildInputs ++ [ makeWrapper ];
    HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    # libmpv for video, audio and the pictures the native decoder can't draw (dlopened).
    HECATE_LIBMPV = "${lib.getLib mpv-unwrapped}/lib/libmpv.so.2";
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;
    # The fixup phase shrinks RPATHs to what's linked; the dlopen libraries must stay.
    dontPatchELF = true;

    postInstall = ''
      patchelf --add-rpath ${lib.makeLibraryPath dlopenLibs} $out/bin/hecate-scry
      # Video posters, grid thumbnails and seek-bar previews; wl-copy for yanked files.
      wrapProgram $out/bin/hecate-scry --suffix PATH : ${
        lib.makeBinPath [
          ffmpegthumbnailer
          wl-clipboard
        ]
      }
      install -Dm644 crates/hecate-scry/data/hecate-scry.desktop $out/share/applications/hecate-scry.desktop
      install -Dm644 crates/hecate-scry/data/hecate-scry.svg $out/share/icons/hicolor/scalable/apps/hecate-scry.svg
    '';

    meta = {
      description = "Scry: hecate's viewer for pictures, video and audio";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-scry";
      platforms = lib.platforms.linux;
    };
  }
)
