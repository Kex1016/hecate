{
  lib,
  craneLib,
  common,
  mesa,
  libGL,
  libxkbcommon,
  wayland,
  runCommand,
  python3,
  curl,
  jq,
  dbus,
  imagemagick,
  gitMinimal,
  haiiro-fonts,
}:
{
  clippy = craneLib.cargoClippy (
    common.workspaceArgs
    // {
      src = common.lintSrc;
      cargoArtifacts = common.workspaceArtifacts;
      cargoClippyExtraArgs = "--all-targets -- --deny warnings -A dead_code";
    }
  );

  fmt = craneLib.cargoFmt { inherit (common) src; };

  # The committed Cantrip files are what the drawings in resources/fonts/haiiro/src build, and
  # the Cider theme carries those files. The compositor's table for window labels is built from
  # the same drawings.
  cantrip =
    runCommand "cantrip-check"
      {
        nativeBuildInputs = [
          (python3.withPackages (ps: [
            ps.fonttools
            ps.brotli
          ]))
        ];
      }
      ''
        export PYTHONDONTWRITEBYTECODE=1
        python3 ${../resources/fonts/haiiro}/src/check.py --copies ${./haiiro/cider/main.css}
        python3 ${
          lib.fileset.toSource {
            root = ../.;
            fileset = lib.fileset.unions [
              ../resources/fonts/haiiro/src
              ../crates/hecate/src/render/fonts
            ];
          }
        }/crates/hecate/src/render/fonts/gen.py --check
        touch $out
      '';

  test = craneLib.cargoTest (
    common.workspaceArgs
    // {
      src = common.lintSrc;
      # The D-Bus services' tests start a private bus, and the wallpaper tests run `magick`;
      # without them they return early. The Repos widget's tests run git, and fail without it.
      nativeBuildInputs = common.workspaceArgs.nativeBuildInputs ++ [
        dbus
        imagemagick
        gitMinimal
      ];
      cargoArtifacts = common.workspaceArtifacts;
      # Software EGL for the headless render tests.
      __EGL_VENDOR_LIBRARY_FILENAMES = "${mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
      LIBGL_ALWAYS_SOFTWARE = "1";
      GALLIUM_DRIVER = "llvmpipe";
      LD_LIBRARY_PATH = lib.makeLibraryPath [
        libGL
        libxkbcommon
        wayland
      ];
      HECATE_NO_SESSION = "1";
      # Without them the tests of what is drawn from which font return early.
      HAIIRO_FONTS_DIR = "${haiiro-fonts}";
    }
  );

  # The Claude Code hook bridge (hook.py, bridge.py, sessions.py) against real sockets, with a
  # stand-in notify-send.
  shell-claude-bridge =
    runCommand "hecate-shell-claude-bridge"
      {
        # curl and jq: the iCloud Drive sign-in script; its test skips itself without them
        nativeBuildInputs = [
          python3
          curl
          jq
        ];
      }
      ''
        export HOME=$TMPDIR
        cp -r ${common.scripts} scripts
        chmod -R u+w scripts
        cd scripts
        patchShebangs --build claude
        python3 -m unittest discover -v -s claude/tests -p 'test_*.py'
        # the calendar sync's iCalendar parser (scripts/apple/ical.py)
        python3 -m unittest discover -v -s apple -p 'test_*.py'
        touch $out
      '';
}
