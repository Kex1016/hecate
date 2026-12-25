# Decky Loader, the Steam UI plugin loader. Copied from Jovian-NixOS
# (pkgs/decky-loader/generic.nix + stable.nix at 558ff86ad63378942220ab0bc22b520e31857ee6,
# MIT): just the package, none of Jovian's modules. Bump version and both hashes together.
{
  lib,
  fetchFromGitHub,
  nodejs,
  pnpm_11,
  fetchPnpmDeps,
  pnpmConfigHook,
  python3,
  coreutils,
  psmisc,
}:
let
  version = "3.3.1";
  srcHash = "sha256-Dm/O4ChRH3qKisJXdhiByTMOf4AfvBoEL8xroJ737tU=";
  depsHash = "sha256-8vD7fInV+x3REDdlMXhZle8fRtqptOdEc0rPRKH2zLg=";
in
python3.pkgs.buildPythonPackage (finalAttrs: {
  pname = "decky-loader";
  inherit version;

  src = fetchFromGitHub {
    owner = "SteamDeckHomebrew";
    repo = "decky-loader";
    rev = "v${finalAttrs.version}";
    hash = srcHash;
  };

  pnpmDeps = fetchPnpmDeps {
    fetcherVersion = 4;
    inherit (finalAttrs) pname version src;
    pnpm = pnpm_11;
    sourceRoot = "${finalAttrs.src.name}/frontend";
    hash = depsHash;
  };

  pyproject = true;

  pnpmRoot = "frontend";

  nativeBuildInputs = [
    nodejs
    pnpm_11
    pnpmConfigHook
  ];

  preBuild = ''
    cd frontend
    pnpm build
    cd ../backend
  '';

  build-system = with python3.pkgs; [
    poetry-core
    poetry-dynamic-versioning
  ];

  dependencies = with python3.pkgs; [
    aiohttp
    aiohttp-cors
    aiohttp-jinja2
    certifi
    multidict
    packaging
    setproctitle
    watchdog
  ];

  makeWrapperArgs = [
    "--prefix"
    "PATH"
    ":"
    (lib.makeBinPath [
      coreutils
      psmisc
    ])
  ];

  pythonRelaxDeps = [
    "aiohttp-cors"
    "multidict"
    "packaging"
    "watchdog"
  ];

  passthru.python = python3;

  meta = {
    description = "A plugin loader for the Steam Deck";
    homepage = "https://github.com/SteamDeckHomebrew/decky-loader";
    platforms = lib.platforms.linux;
    license = lib.licenses.gpl2Only;
    mainProgram = "decky-loader";
  };
})
