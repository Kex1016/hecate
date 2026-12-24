# libghostty-vt, the core of Ghostty's terminal without a window: parser, screen, scrollback,
# selection, search, key and mouse encoding, kitty images. Seance (crates/hecate-seance) is built
# on it, through the Rust bindings pinned in that crate's Cargo.toml.
#
# Our own package, because nixpkgs is a release or more behind. `src` is a commit of Ghostty's main
# branch rather than the 1.1.0 release: the fixes since then all matter for output nobody vouches
# for (a 12 KiB picture could take 1 GiB before the picture limit was looked at, pictures that
# left the scrollback were never freed, and a resize could reach `unreachable`). The headers have
# only additions since 1.0.2, which the bindings are generated from.
#
# To move it: change `rev`, `version` (the headers' version, include/ghostty/vt/version.h) and `hash`,
# and compare deps/libghostty-vt.txt between the release `deps` comes from and the new commit. The
# smoke test (crates/hecate-seance/tests/engine.rs) says whether the bindings still fit.
{
  lib,
  stdenv,
  fetchFromGitHub,
  fetchzip,
  pkg-config,
  zig_0_17,
}:
stdenv.mkDerivation (finalAttrs: {
  pname = "libghostty-vt";
  version = "1.1.1-dev+3b9972e";

  src = fetchFromGitHub {
    owner = "ghostty-org";
    repo = "ghostty";
    rev = "3b9972e41e7644502d808d324c3ba61697d490cd";
    hash = "sha256-2yANtBn1PYGUTm/5rUhad4FzEc/EAN3z789AxuCQsQI=";
  };

  # The Zig packages the library needs, unpacked the way `--system` reads them. The release's own
  # archive: this commit wants the same five packages as 1.1.0.
  deps = fetchzip {
    url = "https://release.files.ghostty.org/libghostty-vt/1.1.0/libghostty-vt-1.1.0-deps.tar.gz";
    hash = "sha256-bqi6TjqxfMtLYyStfHeqZBPsapfdJHVT3ILxL7u+kEQ=";
  };

  strictDeps = true;

  nativeBuildInputs = [
    pkg-config
    zig_0_17
  ];

  dontSetZigDefaultFlags = true;

  zigBuildFlags = [
    "--system"
    "${finalAttrs.deps}"
    "-Dlib-version-string=${finalAttrs.version}"
    # Without this a checkout builds the whole Ghostty app.
    "-Demit-lib-vt=true"
    "-Dapp-runtime=none"
    # Not the build machine's own CPU: the cache serves every machine.
    "-Dcpu=baseline"
    # Checks stay on: what a program prints is hostile until shown otherwise, and a wrong index
    # should end the terminal, not write past a buffer. It costs about a sixth of the speed (90 to
    # 190 MB/s of output, against 116 to 237).
    "-Doptimize=ReleaseSafe"
  ];

  # The shared library in `out`; the static one, which the bindings link, with the headers.
  outputs = [
    "out"
    "dev"
  ];

  postInstall = ''
    mkdir -p "$dev/lib"
    mv "$out/lib/libghostty-vt.a" "$dev/lib/"
  '';

  postFixup = ''
    substituteInPlace "$dev/lib/pkgconfig/libghostty-vt-static.pc" --replace-fail "$out" "$dev"
  '';

  meta = {
    description = "Ghostty's terminal core as a C library";
    homepage = "https://ghostty.org/";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
})
