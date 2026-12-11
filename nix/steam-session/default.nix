# hecate-steam: Steam's big-screen UI in gamescope, as one script with SteamOS shims.
{
  lib,
  stdenvNoCC,
  runCommand,
  makeWrapper,
  bash,
  coreutils,
  gnugrep,
  gnused,
  jq,
  procps,
  systemd,
  mangohud,
  hecate,
}:
stdenvNoCC.mkDerivation (finalAttrs: {
  pname = "hecate-steam";
  version = "0.1.0";
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./hecate-steam.sh
      ./shims
    ];
  };
  nativeBuildInputs = [ makeWrapper ];
  dontConfigure = true;
  dontBuild = true;

  installPhase = ''
    runHook preInstall

    shims=$out/libexec/hecate-steam/shims
    mkdir -p $shims $out/bin $out/share/applications
    install -m755 shims/* $shims/
    # Steam calls the polkit helpers by name, from steamos-polkit-helpers/ and from PATH.
    mkdir -p $shims/steamos-polkit-helpers
    for h in steamos-update steamos-set-timezone; do
      ln -s ../$h $shims/steamos-polkit-helpers/$h
    done
    for h in jupiter-biosupdate jupiter-dock-updater; do
      ln -s no-update $shims/$h
      ln -s ../no-update $shims/steamos-polkit-helpers/$h
    done
    for h in steamos-format-sdcard steamos-set-hostname steamos-factory-reset-config \
             steamos-enable-sshd steamos-reboot-to-recovery; do
      ln -s refuse $shims/$h
      ln -s ../refuse $shims/steamos-polkit-helpers/$h
    done
    patchShebangs $shims

    install -m755 hecate-steam.sh $out/libexec/hecate-steam/hecate-steam
    patchShebangs $out/libexec/hecate-steam/hecate-steam
    # systemd-run/systemctl, jq and pgrep come with it; hecate, steam and gamescope are the
    # system's (steam and gamescope are not in a wrapper's PATH: they need the setuid wrappers
    # and the FHS environment).
    makeWrapper $out/libexec/hecate-steam/hecate-steam $out/bin/hecate-steam \
      --set HECATE_STEAM_SHIMS $shims \
      --set HECATE_STEAM_MANGOAPP ${lib.getExe' mangohud "mangoapp"} \
      --prefix PATH : ${
        lib.makeBinPath [
          coreutils
          gnugrep
          gnused
          jq
          procps
          systemd
          hecate
        ]
      }
    # The shims call these two themselves.
    for s in $shims/steamos-session-select $shims/steamos-set-timezone; do
      wrapProgram $s --prefix PATH : ${lib.makeBinPath [ systemd ]}
    done

    substitute ${./hecate-steam.desktop} $out/share/applications/hecate-steam.desktop \
      --replace-fail @bin@ $out/bin/hecate-steam

    runHook postInstall
  '';

  # Steam runs some helpers by absolute path (/usr/bin/steamos-polkit-helpers/..., found on
  # David's PC), which PATH shims never see. This puts the same shims at that path inside Steam's
  # FHS sandbox: `programs.steam.extraPackages` (the NixOS module does it). Steam only calls them
  # in SteamOS mode, so desktop Steam is unaffected.
  passthru.fhsHelpers = runCommand "hecate-steam-fhs-helpers" { } ''
    mkdir -p $out/bin/steamos-polkit-helpers
    for f in ${finalAttrs.finalPackage}/libexec/hecate-steam/shims/steamos-polkit-helpers/*; do
      ln -s "$f" $out/bin/steamos-polkit-helpers/
    done
  '';

  meta = {
    description = "Steam's big-screen UI fullscreen in gamescope, on hecate";
    mainProgram = "hecate-steam";
    platforms = lib.platforms.linux;
  };
})
