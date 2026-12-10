# The PaddleOCR models hecate-ocr reads with (crates/hecate-ocr): fetched here, fixed-output,
# never at run time. PP-OCRv6 small (detector, and the recognizer for Chinese, Japanese, Latin
# and Greek) and the PP-OCRv5 mobile recognizers for the scripts that one can't read. The ONNX
# files are PaddlePaddle's (Apache-2.0); the v6 recognizer is byte for byte the official
# `PP-OCRv6_small_rec_onnx_infer.tar`. oar-ocr's releases carry them as flat files with the
# dictionaries beside them.
{
  lib,
  fetchurl,
  linkFarm,
}:
let
  release = v: name: "https://github.com/GreatV/oar-ocr/releases/download/${v}/${name}";
  files = {
    # v0.7.0: PP-OCRv6
    "pp-ocrv6_small_det.onnx" = [
      "v0.7.0"
      "sha256-1z4AWLeoCGu9V/PRC4vNT/lTY/Z+BuJ2K16BT+nJQQ4="
    ];
    "pp-ocrv6_small_rec.onnx" = [
      "v0.7.0"
      "sha256-VDX9dHyeDv4VqW0LN41b0VfpSS7Y/YDt8I8w0C+iRjQ="
    ];
    "ppocrv6_dict.txt" = [
      "v0.7.0"
      "sha256-tfK/4r3ZRIQp4+grUceJd12bQvJAPQgrAGYut35AHF0="
    ];
    # v0.3.0: PP-OCRv5 script recognizers
    "korean_pp-ocrv5_mobile_rec.onnx" = [
      "v0.3.0"
      "sha256-LX7ZYwgGWoYQMyXSKvB6iMTQavwAnyFgKkiCNCwMwFQ="
    ];
    "ppocrv5_korean_dict.txt" = [
      "v0.3.0"
      "sha256-qIBxxowBcHSJuqeevgQFt761zKIp9PyUzD75kjKIAtc="
    ];
    "cyrillic_pp-ocrv5_mobile_rec.onnx" = [
      "v0.3.0"
      "sha256-oY2W18jXPZDy7QVlScqh3jqObLdEzMuhbNWT6ozS1Wk="
    ];
    "ppocrv5_cyrillic_dict.txt" = [
      "v0.3.0"
      "sha256-20CqUs6xEgVb6AxpSv32VdXSxPeHNwRSTMFqRHypE7o="
    ];
    "arabic_pp-ocrv5_mobile_rec.onnx" = [
      "v0.3.0"
      "sha256-J2ggbZoM5I66RbWWGRhOGBYd3o9EEV8CmSDKF6ncA4Q="
    ];
    "ppocrv5_arabic_dict.txt" = [
      "v0.3.0"
      "sha256-f5L327m3WkeHqDv7T20UqKtRVSUTDJ1AqQNvYc9pmek="
    ];
    "th_pp-ocrv5_mobile_rec.onnx" = [
      "v0.3.0"
      "sha256-X27iEkJpFoEmH+4BvDmGfanMj/m4ifLwSLPLf3Q4Ahc="
    ];
    "ppocrv5_th_dict.txt" = [
      "v0.3.0"
      "sha256-V/VAb5S7Zoj7cHf3vmXwi71xzs9IwB6ibFIstcSDa3o="
    ];
    "devanagari_pp-ocrv5_mobile_rec.onnx" = [
      "v0.3.0"
      "sha256-s9UHdN++xq4CJJ/3mpJUMaQ4HIxvhtNC/257Y+X++nc="
    ];
    "ppocrv5_devanagari_dict.txt" = [
      "v0.3.0"
      "sha256-CcdEC/xUd+XEEFIwS2sYWv+MSl6LK0wjwccG9v4e6fw="
    ];
  };
in
linkFarm "hecate-ocr-models" (
  lib.mapAttrsToList (name: v: {
    inherit name;
    path = fetchurl {
      url = release (builtins.elemAt v 0) name;
      hash = builtins.elemAt v 1;
    };
  }) files
)
