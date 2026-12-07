# Everything the N1 spike needs to build and measure, from hecate's own nixpkgs:
#   nix-shell harness/shell.nix --arg pkgs "import $(nix eval --raw --impure --expr \
#     '(builtins.getFlake "git+file://$PWD/../..").inputs.nixpkgs.outPath') {}"
{
  pkgs ? import <nixpkgs> { },
}:
let
  libs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    fontconfig
    freetype
    libGL
    libglvnd
    mesa
  ];
in
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    cargo
    rustc
    clippy
    rustfmt
    pkg-config
    cmake
    perl
    python3
  ];
  buildInputs =
    libs
    ++ (with pkgs; [
      libxcb
      libx11
      openssl
      zstd
      alsa-lib
    ]);
  packages = with pkgs; [
    wtype
    grim
    wlr-randr
    wayland-utils
    sysstat
    imagemagick
    dbus
    (qt6Packages.fcitx5-with-addons.override { addons = [ qt6Packages.fcitx5-chinese-addons ]; })
  ];
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libs;
  # Software only, as on a GPU-less VM: lavapipe for Vulkan, llvmpipe for GL.
  VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
  __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
  LIBGL_ALWAYS_SOFTWARE = "1";
  GALLIUM_DRIVER = "llvmpipe";
}
