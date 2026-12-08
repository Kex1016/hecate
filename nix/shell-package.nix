# The bundled desktop shell: the native shell (crates/hecate-shell) next to end4-pC (QuickShell)
# patched for hecate, with its Qt modules, runtime tools and Python environment, until the QML
# shell is gone. See docs/shell.md.
#
# bin/hecate-shell      the native shell, which also takes `msg` (native first, then QML)
# bin/hecate-shell-qml  the QML shell
# bin/hecate-shell-ipc  `qs ipc call` into the QML shell, which `hecate-shell msg` falls back to
{
  lib,
  stdenv,
  runCommand,
  makeWrapper,
  quickshell,
  qt6,
  kdePackages,
  python3,
  gsettings-desktop-schemas,
  pkgs,
  # crates/hecate-shell, built by nix/shell-native.nix.
  hecate-shell-native,
  # The faces the native shell draws in.
  haiiro-fonts,
  # More commands for the shell's PATH (the Home Manager module adds hecate itself).
  extraPackages ? [ ],
}:
let
  rev = "26fe30f";

  pythonEnv = python3.withPackages (
    # What the bundled scripts import: thumbnails/thumbgen.py (click, loguru, gi, tqdm),
    # images/*.py (numpy, opencv), gCloud/token_from_key.py (google-auth).
    ps: with ps; [
      click
      loguru
      pycairo
      pygobject3
      tqdm
      numpy
      opencv4
      google-auth
      requests
    ]
  );

  # The shell's scripts `source $ILLOGICAL_IMPULSE_VIRTUAL_ENV/bin/activate`; a Nix Python env
  # has no activate script, so provide one.
  venv = runCommand "hecate-shell-python" { } ''
    mkdir -p $out/bin
    ln -s ${pythonEnv}/bin/* $out/bin/
    cat > $out/bin/activate <<EOF
    export VIRTUAL_ENV=$out
    export PATH=${pythonEnv}/bin:\$PATH
    deactivate() { :; }
    EOF
  '';

  # Commands the QML and scripts run (see shell/dots-hyprland/sdata/deps-info.md), minus the
  # Hyprland-only ones (hyprshot, hyprsunset, hypridle); night light uses wlsunset.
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
      bc
      jq
      curl
      wget
      ripgrep
      file
      libnotify
      # secret-tool: the calendars, Cider and iCloud read their secrets from the keyring
      libsecret
      glib
      xdg-user-dirs
      dbus
      # The QML calls `python3` directly for some scripts (claude usage, calendars, ...).
      pythonEnv
      # audio
      cava
      lxqt.pavucontrol-qt
      wireplumber
      # pactl: turning a bluetooth card profile back on (Audio.wakeOutput)
      pulseaudio
      playerctl
      # backlight
      brightnessctl
      ddcutil
      # theming
      imagemagick
      kdePackages.kconfig
      # capture
      grim
      slurp
      swappy
      wf-recorder
      tesseract
      hyprpicker
      wl-clipboard
      cliphist
      # the launcher's / (files under ~)
      fd
      ffmpeg
      # widgets and tools
      fuzzel
      translate-shell
      libqalculate
      songrec
      upower
      wtype
      ydotool
      networkmanager
      bluez
      wlsunset
      mpvpaper
      quickshell
      # iCloud: Photos as a wallpaper album, Drive as a mount
      icloudpd
      rclone
    ]
    ++ extraPackages;

  qtModules = [
    qt6.qtbase
    qt6.qtdeclarative
    qt6.qt5compat
    qt6.qtimageformats
    qt6.qtmultimedia
    qt6.qtpositioning
    qt6.qtquicktimeline
    qt6.qtsensors
    qt6.qtsvg
    qt6.qttranslations
    qt6.qtvirtualkeyboard
    qt6.qtwayland
    kdePackages.qtlocation
    kdePackages.kirigami
    kdePackages.syntax-highlighting
    kdePackages.kdialog
  ];
in
stdenv.mkDerivation {
  pname = "hecate-shell";
  version = "0-unstable-${rev}";

  src = lib.fileset.toSource {
    root = ../shell/end4-pC;
    fileset = lib.fileset.difference ../shell/end4-pC ../shell/end4-pC/screenshots;
  };

  nativeBuildInputs = [
    makeWrapper
    qt6.wrapQtAppsHook
  ];
  buildInputs = qtModules;

  dontConfigure = true;
  dontBuild = true;
  # The Python scripts use `#!/usr/bin/env -S /bin/sh -c "source …/activate && exec python"`,
  # which patchShebangs can't handle; `/usr/bin/env` exists on NixOS anyway.
  dontPatchShebangs = true;

  installPhase = ''
    runHook preInstall

    mkdir -p $out/share/hecate-shell $out/bin
    cp -r . $out/share/hecate-shell/end4-pC
    config=$out/share/hecate-shell/end4-pC

    # QuickShell with everything the shell needs. wrapQtAppsHook adds the Qt modules.
    makeWrapper ${quickshell}/bin/qs $out/bin/qs \
      --prefix PATH : ${lib.makeBinPath runtimeTools} \
      --prefix XDG_DATA_DIRS : ${gsettings-desktop-schemas}/share/gsettings-schemas/${gsettings-desktop-schemas.name} \
      --set ILLOGICAL_IMPULSE_VIRTUAL_ENV ${venv} \
      --set HECATE_SHELL_NIX 1

    # The native shell. Calls it doesn't answer go to the QML shell through the real
    # `qs ipc call` (hecate-shell-ipc); pointing it at `hecate-shell msg` itself would loop.
    makeWrapper ${hecate-shell-native}/bin/hecate-shell $out/bin/hecate-shell \
      --prefix PATH : ${lib.makeBinPath runtimeTools} \
      --set-default HECATE_SHELL_QML_IPC $out/bin/hecate-shell-ipc \
      --set-default HAIIRO_FONTS_DIR ${haiiro-fonts}

    # Run the QML shell. The shell calls itself as `qs -c end4-pC`, so prefer that name when the
    # config is linked into ~/.config/quickshell (the Home Manager module does), else the store.
    cat > $out/bin/hecate-shell-qml <<EOF
    #!${stdenv.shell}
    if [ -e "\''${XDG_CONFIG_HOME:-\$HOME/.config}/quickshell/end4-pC/shell.qml" ]; then
      exec $out/bin/qs -c end4-pC "\$@"
    fi
    exec $out/bin/qs -p $config "\$@"
    EOF

    # Call the shell's IPC, e.g. `hecate-shell-ipc shortcut press searchToggleRelease`.
    # One shell per user: don't filter by display, so it works from a TTY or ssh (no
    # WAYLAND_DISPLAY) as well as from hecate's binds.
    cat > $out/bin/hecate-shell-ipc <<EOF
    #!${stdenv.shell}
    if [ -e "\''${XDG_CONFIG_HOME:-\$HOME/.config}/quickshell/end4-pC/shell.qml" ]; then
      exec $out/bin/qs -c end4-pC ipc --any-display call "\$@"
    fi
    exec $out/bin/qs -p $config ipc --any-display call "\$@"
    EOF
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
    chmod +x $out/bin/hecate-shell-qml $out/bin/hecate-shell-ipc $out/bin/hecate-share-picker

    runHook postInstall
  '';

  # Only wrap QuickShell, not the launcher scripts.
  dontWrapQtApps = true;
  postFixup = ''
    wrapQtApp $out/bin/qs
  '';

  passthru = {
    inherit pythonEnv venv;
    native = hecate-shell-native;
    config = "share/hecate-shell/end4-pC";
  };

  meta = {
    description = "The haiiro shell for hecate: native, with end-4's illogical-impulse (end4-pC) for what is not ported";
    homepage = "https://github.com/pctrade/end4-pC";
    license = lib.licenses.gpl3Only;
    mainProgram = "hecate-shell";
    platforms = lib.platforms.linux;
  };
}
