# Crossroads (crates/hecate-crossroads), hecate's xdg-desktop-portal backend: the binary in
# libexec, `hecate.portal` for the frontend, its D-Bus activation file and systemd user unit.
# Which interfaces it answers is resources/hecate-portals.conf (in the hecate package).
{
  lib,
  craneLib,
  common,
  pkg-config,
  rustPlatform,
  pipewire,
  libgbm,
}:
let
  args = common.withoutRev common.commonArgs // {
    pname = "hecate-crossroads";
    # zbus and wayland-client's own protocol code are pure Rust; the ScreenCast and
    # Screenshot portals capture through Lens (hecate-lens): PipeWire (bindgen) and GBM.
    nativeBuildInputs = [
      pkg-config
      rustPlatform.bindgenHook
    ];
    buildInputs = [
      pipewire
      libgbm
    ];
    cargoExtraArgs = "--locked -p hecate-crossroads";
  };
  cargoArtifacts = craneLib.buildDepsOnly args;
in
craneLib.buildPackage (
  args
  // {
    inherit cargoArtifacts;
    # Its tests run in the workspace's `checks.test` (they need a dbus-daemon).
    doCheck = false;

    postInstall = ''
      mkdir -p $out/libexec
      mv $out/bin/hecate-crossroads $out/libexec/hecate-crossroads
      rmdir $out/bin
      data=crates/hecate-crossroads/data
      mkdir -p $out/share/dbus-1/services $out/share/systemd/user
      install -Dm644 $data/hecate.portal $out/share/xdg-desktop-portal/portals/hecate.portal
      substitute $data/org.freedesktop.impl.portal.desktop.hecate.service.in \
        $out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.hecate.service \
        --subst-var-by libexec $out/libexec
      substitute $data/hecate-crossroads.service.in \
        $out/share/systemd/user/hecate-crossroads.service \
        --subst-var-by libexec $out/libexec
    '';

    passthru = {
      inherit cargoArtifacts;
    };

    meta = {
      description = "Crossroads, hecate's xdg-desktop-portal backend";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      platforms = lib.platforms.linux;
    };
  }
)
