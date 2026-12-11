# The bundled desktop shell: the native shell (crates/hecate-shell) with the commands it runs on
# its PATH. See docs/shell.md.
#
# bin/hecate-shell        the shell, and `hecate-shell msg ...` to call it
# bin/hecate-share-picker xdg-desktop-portal-wlr's chooser (asks the shell's picker)
{
  lib,
  stdenv,
  makeWrapper,
  python3,
  pkgs,
  # crates/hecate-shell, built by nix/shell-native.nix.
  hecate-shell-native,
  # The faces the shell draws in.
  haiiro-fonts,
  # The scripts it runs (crates/hecate-shell/scripts; nix/common.nix).
  scripts,
  # The screen translator's and region tool's OCR (crates/hecate-ocr; nix/ocr.nix).
  hecate-ocr,
  # More commands for the shell's PATH (the Home Manager module adds hecate itself).
  extraPackages ? [ ],
}:
let
  # What the Claude hook and bridge need: only Python's standard library. cakeos's
  # `cakeos.claude.hooks.python` takes it from here.
  pythonEnv = python3;

  # Commands the shell and its scripts run (crates/hecate-shell: every `Command::new`, `sh -c`
  # and script). Night light uses wlsunset; the screenshot and recorder tools are the region
  # tool's.
  runtimeTools =
    with pkgs;
    [
      bash
      coreutils
      findutils
      gnugrep
      gnused
      gawk
      procps
      psmisc
      util-linux
      jq
      curl
      file
      libnotify
      # secret-tool: the calendars, Cider and iCloud read their secrets from the keyring
      libsecret
      xdg-user-dirs
      dbus
      pythonEnv
      # audio: the volume mixer's default command falls back to this when pavucontrol-qt is not
      # installed (the Qt build would bring Qt back into the shell's closure)
      pavucontrol
      # pactl: the volume, and turning a bluetooth card profile back on
      pulseaudio
      # backlight
      ddcutil
      # capture
      imagemagick
      grim
      slurp
      swappy
      wf-recorder
      wl-clipboard
      cliphist
      # the launcher's / (files under ~)
      fd
      # widgets and tools
      translate-shell
      libqalculate
      upower
      wtype
      ydotool
      networkmanager
      wlsunset
      # the media panel's and the media hover's visualiser
      cava
      # iCloud: Photos as a wallpaper album, Drive as a mount
      icloudpd
      rclone
    ]
    ++ [ hecate-ocr ]
    ++ extraPackages;
in
stdenv.mkDerivation {
  pname = "hecate-shell";
  version = hecate-shell-native.version;

  dontUnpack = true;
  nativeBuildInputs = [ makeWrapper ];

  installPhase = ''
    runHook preInstall

    mkdir -p $out/bin $out/share/hecate-shell
    ln -s ${scripts} $out/share/hecate-shell/scripts

    makeWrapper ${hecate-shell-native}/bin/hecate-shell $out/bin/hecate-shell \
      --prefix PATH : ${lib.makeBinPath runtimeTools} \
      --set-default HAIIRO_FONTS_DIR ${haiiro-fonts}

    # xdg-desktop-portal-wlr's screen sharing chooser (chooser_type=simple): open the shell's
    # picker and print its answer ("Monitor: DP-1", "Window: hecate-…", nothing to decline).
    cat > $out/bin/hecate-share-picker <<EOF
    #!${stdenv.shell}
    dir=\$(${pkgs.coreutils}/bin/mktemp -d) || exit 1
    trap '${pkgs.coreutils}/bin/rm -rf "\$dir"' EXIT
    ${pkgs.coreutils}/bin/mkfifo "\$dir/answer" || exit 1
    # xdg-desktop-portal-wlr doesn't say who asks; the app that has focus almost always does.
    app=\$(hecate msg --json focused-window 2>/dev/null | ${pkgs.jq}/bin/jq -r '.app_id // empty' 2>/dev/null)
    $out/bin/hecate-shell msg sharePicker pickFor "\$dir/answer" "\$app" >/dev/null || exit 1
    ${pkgs.coreutils}/bin/timeout 600 ${pkgs.coreutils}/bin/cat "\$dir/answer"
    EOF
    chmod +x $out/bin/hecate-share-picker

    runHook postInstall
  '';

  passthru = {
    inherit pythonEnv scripts;
    native = hecate-shell-native;
  };

  meta = {
    description = "The haiiro shell for hecate: bar, launcher, panels, lock screen, desktop widgets";
    homepage = "https://github.com/Kex1016/hecate";
    license = lib.licenses.gpl3Plus;
    mainProgram = "hecate-shell";
    platforms = lib.platforms.linux;
  };
}
