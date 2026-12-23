# Lectern's PDF reader (crates/hecate-lectern/helper): `hecate-lectern-helper`, the process that
# reads untrusted PDF files with PDFium behind seccomp and Landlock. It is no use on its own:
# the apps that show PDFs are built with `HECATE_LECTERN_HELPER = lib.getExe hecate-lectern-helper`
# and start it themselves.
{
  lib,
  craneLib,
  common,
}:
craneLib.buildPackage (
  common.lecternHelperArgs
  // {
    cargoArtifacts = common.lecternHelperArtifacts;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;

    meta = {
      description = "Reads PDF files for Lectern in a process that can do nothing else";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-lectern-helper";
      platforms = lib.platforms.linux;
    };
  }
)
