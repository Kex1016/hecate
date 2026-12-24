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
  # hecate-ocr's runtime (crates/hecate-ocr, through the `ort` crate).
  onnxruntime,
  # hecate-lens's PipeWire producer (crates/hecate-lens; pipewire-sys and libspa-sys run bindgen).
  pipewire,
  rustPlatform,
  # hecate-preview's HEIC/HEIF/AVIF decoding (its `heif` feature).
  libheif,
  # Satchel's archive explorer (crates/hecate-satchel/src/core/archive) links libarchive.
  libarchive,
  lz4,
  # Memento, the screen recorder (crates/hecate-memento), links GStreamer.
  gst_all_1,
  # Lectern's PDF reader (crates/hecate-lectern/helper) links it; its bindings come from its headers.
  pdfium,
  callPackage,
}:
let
  # Seance's terminal core (crates/hecate-seance) links its static library, found with pkg-config.
  # Called here, because an argument named libghostty-vt would be nixpkgs' older one.
  libghosttyVt = callPackage ./libghostty-vt.nix { };
  # nixpkgs builds libarchive without liblz4, which leaves .tar.lz4 to an external `lz4`
  # program; Satchel runs no archive programs. Its own test suite already ran in nixpkgs.
  libarchiveLz4 = libarchive.overrideAttrs (old: {
    buildInputs = old.buildInputs ++ [ lz4 ];
    doCheck = false;
  });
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
    # The globals test compares its tables with the registry.
    ../docs/protocols.md
  ];
  # Clippy's own settings, and files only the test targets read (`include_str!`), so clippy's
  # `--all-targets` needs them too; kept out of `src` so editing them doesn't rebuild the compositor or the shell.
  testFiles = [
    ../clippy.toml
    # The Alt+Tab test checks every signal the binds send is forwarded to hecate.
    ../nix/shell-binds.nix
  ];
in
rec {
  # For the dev shell.
  inherit libarchiveLz4;

  # For the flake's package and Seance's.
  inherit libghosttyVt;

  # The scripts the shell runs (crates/hecate-shell/scripts): the Claude hook and bridge, the
  # keyring unlock, the equalizer backend. A store path of their own, baked into
  # the shell binary (HECATE_SHELL_SCRIPTS) and installed by the shell package.
  scripts = lib.fileset.toSource {
    root = ../crates/hecate-shell/scripts;
    fileset = ../crates/hecate-shell/scripts;
  };

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions workspaceFiles;
  };

  lintSrc = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions (workspaceFiles ++ testFiles);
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
    # The share picker's live previews come from Lens (hecate-lens), whose crate links
    # PipeWire (bindgen) and GBM.
    nativeBuildInputs = commonArgs.nativeBuildInputs ++ [ rustPlatform.bindgenHook ];
    # What the shell links or dlopens; none of the compositor's input, DRM or seat libraries.
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
      linux-pam
      # gilrs (gamepads) links libudev
      udev
      pipewire
      libgbm
    ];
    cargoExtraArgs = "--locked -p hecate-shell";
  };
  shellArtifacts = craneLib.buildDepsOnly shellArgs;

  # `ort` links nixpkgs' ONNX Runtime rather than downloading one at build time.
  ortEnv = {
    ORT_LIB_LOCATION = "${lib.getLib onnxruntime}/lib";
    ORT_PREFER_DYNAMIC_LINK = "1";
  };

  # hecate-ocr: its own dependency build, so the shell and the compositor never wait for
  # ONNX Runtime's bindings and the image stack it pulls in.
  ocrArgs =
    withoutRev commonArgs
    // ortEnv
    // {
      pname = "hecate-ocr";
      nativeBuildInputs = [ pkg-config ];
      buildInputs = [ onnxruntime ];
      cargoExtraArgs = "--locked -p hecate-ocr";
    };
  ocrArtifacts = craneLib.buildDepsOnly ocrArgs;

  # hecate-lens (Lens, the capture library) and its test CLI: PipeWire, GBM and Wayland only.
  lensArgs = withoutRev commonArgs // {
    pname = "hecate-lens";
    nativeBuildInputs = [
      pkg-config
      rustPlatform.bindgenHook
    ];
    buildInputs = [
      pipewire
      libgbm
      wayland
    ];
    cargoExtraArgs = "--locked -p hecate-lens";
  };
  lensArtifacts = craneLib.buildDepsOnly lensArgs;

  # Memento, the screen recorder (crates/hecate-memento): Lens's PipeWire, GBM and Wayland, and
  # GStreamer for encoding. Its own dependency build, so the shell never waits for gstreamer-rs.
  mementoArgs = withoutRev commonArgs // {
    pname = "hecate-memento";
    nativeBuildInputs = [
      pkg-config
      makeWrapper
      rustPlatform.bindgenHook
    ];
    buildInputs = [
      pipewire
      libgbm
      wayland
      gst_all_1.gstreamer
      gst_all_1.gst-plugins-base
    ];
    cargoExtraArgs = "--locked -p hecate-memento";
  };
  mementoArtifacts = craneLib.buildDepsOnly mementoArgs;

  # Satchel, the file manager (crates/hecate-satchel), with the editor and viewer widgets it
  # previews with: iced and wgpu, libarchive, libheif. Its own dependency build, so the shell's
  # never waits for the preview stack.
  satchelArgs = withoutRev commonArgs // {
    pname = "hecate-satchel";
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
      libheif
      libarchiveLz4
    ];
    # The app and its admin helper (crates/hecate-satchel/helper), one package.
    cargoExtraArgs = "--locked -p hecate-satchel -p hecate-satchel-helper";
  };
  satchelArtifacts = craneLib.buildDepsOnly satchelArgs;

  # Scribe, the text editor (crates/hecate-scribe): the app and its save-as-root helper. iced and
  # wgpu, syntect; no libheif or libarchive, so its dependency build is its own.
  scribeArgs = withoutRev commonArgs // {
    pname = "hecate-scribe";
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
    ];
    cargoExtraArgs = "--locked -p hecate-scribe";
  };
  scribeArtifacts = craneLib.buildDepsOnly scribeArgs;
  # Scry, the viewer (crates/hecate-scry): the same inputs as Satchel, whose dependency build
  # it reuses (nix/scry.nix).
  scryArgs = satchelArgs // {
    pname = "hecate-scry";
    cargoExtraArgs = "--locked -p hecate-scry --bin hecate-scry";
  };
  # Lectern, the PDF viewer (crates/hecate-lectern): Satchel's inputs and dependency build too, since
  # Satchel embeds its pages (nix/lectern.nix).
  lecternArgs = satchelArgs // {
    pname = "hecate-lectern";
    cargoExtraArgs = "--locked -p hecate-lectern --bin hecate-lectern";
  };
  # Wisp, the process monitor (crates/hecate-wisp): iced and wgpu like Satchel, and nothing else
  # (its D-Bus is zbus). The privileged helper (crates/hecate-wisp/helper) is its own package.
  wispArgs = withoutRev commonArgs // {
    pname = "hecate-wisp";
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
    ];
    cargoExtraArgs = "--locked -p hecate-wisp";
  };
  wispArtifacts = craneLib.buildDepsOnly wispArgs;
  # Seance, the terminal (crates/hecate-seance): iced and wgpu, and its terminal core.
  seanceArgs = withoutRev commonArgs // {
    pname = "hecate-seance";
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [
      wayland
      libxkbcommon
      libGL
      vulkan-loader
      libghosttyVt
    ];
    cargoExtraArgs = "--locked -p hecate-seance";
  };
  seanceArtifacts = craneLib.buildDepsOnly seanceArgs;
  # Wisp's privileged helper (crates/hecate-wisp/helper): zbus and the sampler, no GUI libraries,
  # so it builds (and its VM test runs) without the iced stack.
  wispHelperArgs = withoutRev commonArgs // {
    pname = "hecate-wisp-helper";
    cargoExtraArgs = "--locked -p hecate-wisp-helper";
  };
  wispHelperArtifacts = craneLib.buildDepsOnly wispHelperArgs;

  # Lectern's PDF reader (crates/hecate-lectern/helper): PDFium and nothing of the GUI stack. The
  # apps that show PDFs only need its path (HECATE_LECTERN_HELPER).
  lecternHelperArgs = withoutRev commonArgs // {
    pname = "hecate-lectern-helper";
    nativeBuildInputs = [ rustPlatform.bindgenHook ];
    buildInputs = [ pdfium ];
    cargoExtraArgs = "--locked -p hecate-lectern-helper";
  };
  lecternHelperArtifacts = craneLib.buildDepsOnly lecternHelperArgs;

  # The whole workspace, for clippy and the tests, which run on every member. `--workspace` is
  # spelled out: crane runs plain `cargo clippy/test`, which covers only a manifest's
  # `default-members` when it sets them, and the shell's tests would silently stop running.
  workspaceArgs =
    commonArgs
    // ortEnv
    // {
      nativeBuildInputs = commonArgs.nativeBuildInputs ++ [ rustPlatform.bindgenHook ];
      buildInputs = commonArgs.buildInputs ++ [
        linux-pam
        onnxruntime
        pipewire
        libheif
        libarchiveLz4
        gst_all_1.gstreamer
        gst_all_1.gst-plugins-base
        pdfium
        libghosttyVt
      ];
      cargoExtraArgs = "--locked --workspace";
    };
  workspaceArtifacts = craneLib.buildDepsOnly (withoutRev workspaceArgs);
}
