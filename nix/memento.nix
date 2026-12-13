# Memento (crates/hecate-memento), hecate's screen recorder: the `hecate-memento` process the
# shell's recorder service runs for each recording and for the replay buffer. Frames come from
# Lens; GStreamer encodes them (VA-API first, x264 on the CPU) and writes MP4 or MKV.
{
  lib,
  craneLib,
  common,
  gst_all_1,
  pipewire,
}:
let
  # The elements it builds pipelines from: pipewiresrc (PipeWire's own plugin); videoconvert,
  # videoscale, audio conversion, audiomixer and opusenc (base); videocrop, mp4mux,
  # matroskamux and aacparse (good); the VA-API encoders and vapostproc, the h.264/h.265/AV1
  # and Opus parsers and fdkaacenc (bad); x264enc (ugly).
  plugins = [
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-plugins-bad
    gst_all_1.gst-plugins-ugly
    pipewire
  ];
in
craneLib.buildPackage (
  common.mementoArgs
  // {
    cargoArtifacts = common.mementoArtifacts;
    # Tests run in the separate `checks.test` derivation.
    doCheck = false;

    # Only these plugins, never whatever the session's GST_PLUGIN_PATH points at.
    postInstall = ''
      wrapProgram $out/bin/hecate-memento \
        --set GST_PLUGIN_SYSTEM_PATH_1_0 ${lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" plugins}
    '';

    meta = {
      description = "Memento: hecate's screen recorder and replay buffer";
      homepage = "https://github.com/Kex1016/hecate";
      license = lib.licenses.gpl3Plus;
      mainProgram = "hecate-memento";
      platforms = lib.platforms.linux;
    };
  }
)
