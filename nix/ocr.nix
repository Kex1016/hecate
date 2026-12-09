# hecate-ocr (crates/hecate-ocr): the text on a screenshot, read with PaddleOCR's models on ONNX
# Runtime, for the shell's screen translator and region tool. The models' directory is baked
# in (HECATE_OCR_MODELS), so it runs offline with nothing downloaded.
{
  lib,
  craneLib,
  common,
  hecate-ocr-models,
}:
craneLib.buildPackage (
  common.ocrArgs
  // {
    cargoArtifacts = common.ocrArtifacts;
    HECATE_OCR_MODELS = "${hecate-ocr-models}";
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;

    meta = {
      description = "Reads the text on a screenshot with PaddleOCR's models, for hecate's shell";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-ocr";
    };
  }
)
