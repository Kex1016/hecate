# Shared crane arguments for the package and the flake checks.
{
  lib,
  craneLib,
  rev,
  pkg-config,
  makeWrapper,
  libinput,
  libxkbcommon,
  libgbm,
  libdrm,
  libGL,
  udev,
  seatd,
  wayland,
  pixman,
  libdisplay-info_0_3,
  vulkan-loader,
  # The lock screen's PAM conversation (crates/hecate-shell/src/panels/lock/pam.rs links it).
  linux-pam,
}:
let
  workspaceFiles = [
    ../Cargo.toml
    ../Cargo.lock
    ../rustfmt.toml
    ../crates
    ../resources
    # A test checks the base binds against their docs.
    ../docs/keybinds.md
    # The shell's alt_tab test reads the binds it must keep working.
    ../nix/shell-binds.nix
  ];
  # The QML shell, which the native shell's tests read: `defaults_match_config_qml` compares
  # its defaults with Config.qml, and the IPC test lists every IpcHandler in the tree. Without
  # it both skip themselves, so the tests that guard the switch from QML would silently pass.
  # Only `test` takes this source: a QML edit must not rebuild the compositor or the shell.
  qmlTree = lib.fileset.difference ../shell/end4-pC ../shell/end4-pC/screenshots;
  # Files only the test targets read (`include_str!`), so clippy's `--all-targets` needs them
  # too; kept out of `src` so editing them doesn't rebuild the compositor or the shell.
  testFiles = [
    # The Alt+Tab test checks every signal the binds send is forwarded to hecate.
    ../nix/shell-binds.nix
  ];
in
rec {
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions workspaceFiles;
  };

  lintSrc = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions (workspaceFiles ++ testFiles);
  };

  testSrc = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions (workspaceFiles ++ testFiles ++ [ qmlTree ]);
  };

  commonArgs = {
    inherit src;
    pname = "hecate";
    # From the workspace, so there is one place to bump it.
    version = (lib.importTOML ../Cargo.toml).workspace.package.version;
    strictDeps = true;
    nativeBuildInputs = [
      pkg-config
      makeWrapper
    ];
    buildInputs = [
      libinput
      libxkbcommon
      libgbm
      libdrm
      libGL
      udev
      seatd
      wayland
      pixman
      libdisplay-info_0_3
    ];
    HECATE_GIT_REV = rev;
  };

  # Three dependency builds, each for the packages it serves, so a package never recompiles
  # crates built with other features and the compositor does not wait for iced and wgpu.
  # The commit is left out of every one of them, so they only rebuild when Cargo.lock or the
  # toolchain moves, and a commit that touches only hecate's own crates is a cache hit.
  withoutRev = args: removeAttrs args [ "HECATE_GIT_REV" ];

  # The compositor, its IPC library and the MCP server: no iced, no wgpu.
  compositorArgs = commonArgs // {
    cargoExtraArgs = "--locked -p hecate -p hecate-ipc -p hecate-mcp";
  };
  cargoArtifacts = craneLib.buildDepsOnly (withoutRev compositorArgs);

  # The native shell. It does not use the commit, so nothing here carries it.
  shellArgs = withoutRev commonArgs // {
    pname = "hecate-shell";
    # What the shell links or dlopens; none of the compositor's input, DRM or seat libraries.
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
      linux-pam
    ];
    cargoExtraArgs = "--locked -p hecate-shell";
  };
  shellArtifacts = craneLib.buildDepsOnly shellArgs;

  # The whole workspace, for clippy and the tests, which run on every member. `--workspace` is
  # spelled out: crane runs plain `cargo clippy/test`, which covers only a manifest's
  # `default-members` when it sets them, and the shell's tests would silently stop running.
  workspaceArgs = commonArgs // {
    buildInputs = commonArgs.buildInputs ++ [ linux-pam ];
    cargoExtraArgs = "--locked --workspace";
  };
  workspaceArtifacts = craneLib.buildDepsOnly (withoutRev workspaceArgs);
}
