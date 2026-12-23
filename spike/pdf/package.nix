# One engine as a Nix package, built in the sandbox from vendored crates:
#   nix build --impure --expr 'import ./package.nix { nixpkgs = <path>; engine = "mupdf"; src = ./.; }'
{ nixpkgs, engine, src }:
let
    pkgs = import nixpkgs { };
    inherit (pkgs) lib;
in
pkgs.rustPlatform.buildRustPackage {
    pname = "e-${engine}";
    version = "0";
    inherit src;
    cargoVendorDir = "vendor";
    buildAndTestSubdir = "e-${engine}";
    doCheck = false;
    # Its hook rewrites config.guess inside the vendored freetype-sys and breaks cargo's checksums.
    dontUpdateAutotoolsGnuConfigScripts = true;
    nativeBuildInputs = [ pkgs.pkg-config ] ++ lib.optional (engine == "mupdf") pkgs.rustPlatform.bindgenHook;
    buildInputs =
        lib.optionals (engine == "mupdf") [ pkgs.fontconfig pkgs.freetype ]
        ++ lib.optionals (engine == "poppler") [ pkgs.poppler_gi pkgs.cairo pkgs.glib ];
}
