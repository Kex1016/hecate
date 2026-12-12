# hecate-lens (crates/hecate-lens): the CLI over Lens, hecate's capture library, for tests and
# diagnostics (`hecate-lens offer` prints what the compositor offers per output, DMA-BUF
# modifiers included). The library itself is linked by the programs that capture.
{
  lib,
  craneLib,
  common,
}:
craneLib.buildPackage (
  common.lensArgs
  // {
    cargoArtifacts = common.lensArtifacts;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;

    meta = {
      description = "Lens: hecate's screen capture (ext-image-copy-capture to PipeWire) from a terminal";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-lens";
    };
  }
)
