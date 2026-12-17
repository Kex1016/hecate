# Dev shell for building the kit and running its gallery headless: cage on pixman, lavapipe for
# wgpu, grim for the screenshots, wtype for keys.
#
#   nix-shell crates/haiiro-iced/harness/shell.nix --arg pkgs "import $(nix eval --raw --impure \
#     --expr '(builtins.getFlake "git+file://$PWD").inputs.nixpkgs.outPath') {}"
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
    cage
    wtype
    grim
    wlr-randr
    mesa
    imagemagick
  ];
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libs;
  # Software only, as on a GPU-less VM: lavapipe for Vulkan.
  VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
}
