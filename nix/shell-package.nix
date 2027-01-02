# The bundled desktop shell: the native shell (crates/hecate-shell) with the commands it runs on
# its PATH. See docs/shell.md.
#
# bin/hecate-shell        the shell, and `hecate-shell msg ...` to call it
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
  # Memento, the screen recorder the recorder service runs (crates/hecate-memento; nix/memento.nix).
  hecate-memento,
  # More commands for the shell's PATH (the Home Manager module adds hecate itself).
  extraPackages ? [ ],
}:
let
  # What the Claude hook and bridge need: only Python's standard library. cakeos's
  # `cakeos.claude.hooks.python` takes it from here.
  pythonEnv = python3;

  # Commands the shell and its scripts run (crates/hecate-shell: every `Command::new`, `sh -c`
  # and script). Night light uses wlsunset; the screenshot tools are the region tool's, the
  # recorder is Memento.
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
      # Settings › privacy reads and writes GTK's recent-files switches
      dconf
      # pactl, parec, pacat and paplay: volumes, profiles, level meters, the speaker test and the
      # shell's own sounds
      pulseaudio
      # pw-metadata: which output was picked, while it is unplugged
      pipewire
      # backlight
      ddcutil
      # capture
      imagemagick
      # Lens's library: a video's thumbnail, and moving a file to the trash
      ffmpegthumbnailer
      glib
      grim
      swappy
      wl-clipboard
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
    ++ [
      hecate-ocr
      hecate-memento
    ]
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

    # HECATE_SHELL_USER_PATH: the PATH the shell was started with. The apps it starts get that
    # one, not the tools below (crates/hecate-shell/src/panels/launcher/apps.rs).
    makeWrapper ${hecate-shell-native}/bin/hecate-shell $out/bin/hecate-shell \
      --run 'export HECATE_SHELL_USER_PATH="$PATH"' \
      --prefix PATH : ${lib.makeBinPath runtimeTools} \
      --set-default HAIIRO_FONTS_DIR ${haiiro-fonts} \
      --set-default HECATE_SHELL_SOUNDS ${pkgs.sound-theme-freedesktop}/share/sounds/freedesktop/stereo

    # Launcher entries for the apps that are panels or settings pages: Lens, Reliquary, Settings,
    # Orrery (Settings › displays) and Ley (Settings › network and bluetooth)
    install -Dm644 -t $out/share/applications ${../crates/hecate-shell/data}/hecate-*.desktop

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
