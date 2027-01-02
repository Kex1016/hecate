# The nushell and the carapace that CakeOS has, for the tests of Seance's suggestions only. hecate's own nixpkgs
# has an older nushell, which can't say where in a command the cursor is. The tests run with both.
#
#   nix build -f nix/tests/seance-suggestions/nushell.nix nushell
#   SEANCE_TEST_NU=$PWD/result/bin/nu cargo test -p hecate-seance
#
# `rev` and `narHash` are those of `nixpkgs` in CakeOS' flake.lock. Nothing depends on them being the newest: move
# them when CakeOS gets a nushell with another minor version.
{
  system ? builtins.currentSystem,
}:
let
  pkgs =
    import
      (builtins.fetchTree {
        type = "git";
        url = "https://github.com/NixOS/nixpkgs";
        ref = "nixos-unstable";
        rev = "11059ad89cac3bcc4be50a035eeceb52e0545eec";
        narHash = "sha256-TbqgSnCgbXo0j6r/7eFWSHj5cYQFL4CGfG7kNivfRgU=";
        shallow = true;
      })
      {
        inherit system;
        config = { };
        overlays = [ ];
      };
in
{
  inherit (pkgs) nushell carapace;
}
