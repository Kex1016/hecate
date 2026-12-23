# Build shell for the PDF engine spike: nix-shell --argstr nixpkgs <path>
{ nixpkgs }:
let
    pkgs = import nixpkgs { };
in
pkgs.mkShell {
    nativeBuildInputs = with pkgs; [ rustc cargo pkg-config clang python3 python3Packages.numpy python3Packages.pillow python3Packages.python-bidi qpdf bubblewrap ];
    buildInputs = with pkgs; [ mupdf poppler_gi cairo glib freetype fontconfig ];
    LIBCLANG_PATH = "${pkgs.lib.getLib pkgs.libclang}/lib";
    PDFIUM_LIB = "${pkgs.lib.getLib pkgs.pdfium}/lib";
}
