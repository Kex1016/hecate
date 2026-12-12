# V0 spike shell: libmpv, EGL/GL (Mesa llvmpipe), Vulkan (lavapipe) for iced's wgpu, ffmpeg for
# the test media, grim for screenshots.
#
#   nix-shell spike/mpv/shell.nix --arg pkgs "import $(nix eval --raw --impure \
#     --expr '(builtins.getFlake "git+file://$PWD").inputs.nixpkgs.outPath') {}"
{
  pkgs ? import <nixpkgs> { },
  software ? true,
}:
let
  libs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    libglvnd
    mesa
    fontconfig
    freetype
    mpv-unwrapped
    libgbm
    libdrm
  ];
in
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    cargo
    rustc
    clippy
    rustfmt
    pkg-config
  ];
  buildInputs = libs;
  packages = with pkgs; [
    ffmpeg-full
    grim
    wtype
    imagemagick
    sysstat
    python3
    bc
  ];
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libs;
  __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
}
// pkgs.lib.optionalAttrs software {
  VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
  LIBGL_ALWAYS_SOFTWARE = "1";
  GALLIUM_DRIVER = "llvmpipe";
}
