# P0 capture spike tools. Uses hecate's locked nixpkgs:
#   nix-shell --arg pkgs "import $(nix eval --raw --impure --expr '(builtins.getFlake "git+file://$PWD/../..").inputs.nixpkgs.outPath') {}"
{ pkgs ? import <nixpkgs> { } }:
let
  gst = with pkgs.gst_all_1; [ gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad ];
in
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ pkg-config rustPlatform.bindgenHook cargo rustc clippy rustfmt ];
  buildInputs = with pkgs; [ pipewire wayland libgbm libdrm ];
  packages = with pkgs; [
    pipewire wireplumber xdg-desktop-portal dbus
    gst_all_1.gstreamer obs-studio firefox
    wayland-utils grim sysstat jq procps wtype ffmpeg-headless imagemagick
  ] ++ gst;
  GST_PLUGIN_SYSTEM_PATH_1_0 = pkgs.lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" (gst ++ [ pkgs.pipewire ]);
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [ libGL libglvnd mesa libxkbcommon wayland pipewire ]);
  __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
  LIBGL_ALWAYS_SOFTWARE = "1";
  GALLIUM_DRIVER = "llvmpipe";
  P0_DBUS_SESSION_CONF = "${pkgs.dbus}/share/dbus-1/session.conf";
  P0_XDP = "${pkgs.xdg-desktop-portal}";
  P0_PIPEWIRE = "${pkgs.pipewire}";
  P0_WIREPLUMBER = "${pkgs.wireplumber}";
}
