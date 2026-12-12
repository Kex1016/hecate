# V0 spike shell: libmpv, EGL/GL, Vulkan for iced's wgpu, ffmpeg for the test media, grim for
# screenshots. `software = true` (default) pins Mesa's llvmpipe and lavapipe, as on a GPU-less
# VM; `software = false` uses the system's drivers in /run/opengl-driver (NixOS).
#
#   nix-shell spike/mpv/shell.nix --arg pkgs "import $(nix eval --raw --impure \
#     --expr '(builtins.getFlake "git+file://$PWD").inputs.nixpkgs.outPath') {}"
{
  pkgs ? import <nixpkgs> { },
  software ? true,
}:
let
  libs =
    with pkgs;
    [
      wayland
      libxkbcommon
      vulkan-loader
      libglvnd
      fontconfig
      freetype
      mpv-unwrapped
    ]
    ++ pkgs.lib.optional software mesa;
in
pkgs.mkShell (
  {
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
      imagemagick
      libva-utils
      python3
      bc
    ];
    LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libs + pkgs.lib.optionalString (!software) ":/run/opengl-driver/lib";
  }
  // pkgs.lib.optionalAttrs software {
    __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
    VK_ICD_FILENAMES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
    LIBGL_ALWAYS_SOFTWARE = "1";
    GALLIUM_DRIVER = "llvmpipe";
  }
)
