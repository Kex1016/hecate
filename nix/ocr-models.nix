# The PaddleOCR models hecate-ocr reads with (crates/hecate-ocr): fetched here, fixed-output,
# never at run time. PP-OCRv6 small (detector, and the recognizer for Chinese, Japanese, Latin
# and Greek) and the PP-OCRv5 mobile recognizers for the scripts that one can't read.
#
# Everything comes from PaddlePaddle's own repositories (Apache-2.0), each pinned to a commit:
# `huggingface.co/PaddlePaddle/<model>_onnx`. The ONNX file is used as it is; a recognizer's
# dictionary is the `character_dict` list in the `inference.yml` beside it, one entry a line.
{
  lib,
  fetchurl,
  linkFarm,
  runCommand,
  yq-go,
}:
let
  official =
    model: rev: file: hash:
    fetchurl {
      name = "${model}-${file}";
      url = "https://huggingface.co/PaddlePaddle/${model}_onnx/resolve/${rev}/${file}";
      inherit hash;
    };

  dictionary =
    name: yml:
    runCommand name { nativeBuildInputs = [ yq-go ]; } ''
      yq -r '.PostProcess.character_dict[]' ${yml} > $out
    '';

  detector = {
    "pp-ocrv6_small_det.onnx" =
      official "PP-OCRv6_small_det" "28fe5895c24fd108c19eb3e8479f4ab385fbfc62" "inference.onnx"
        "sha256-1z4AWLeoCGu9V/PRC4vNT/lTY/Z+BuJ2K16BT+nJQQ4=";
  };

  # Each recognizer: its ONNX file and dictionary, under the names hecate-ocr asks for.
  recognizer =
    {
      model,
      rev,
      onnx,
      dict,
      onnxHash,
      ymlHash,
    }:
    {
      ${onnx} = official model rev "inference.onnx" onnxHash;
      ${dict} = dictionary dict (official model rev "inference.yml" ymlHash);
    };

  recognizers = map recognizer [
    {
      model = "PP-OCRv6_small_rec";
      rev = "b8f84f0b80c529de40b4fbb3544b84fa7233a513";
      onnx = "pp-ocrv6_small_rec.onnx";
      dict = "ppocrv6_dict.txt";
      onnxHash = "sha256-VDX9dHyeDv4VqW0LN41b0VfpSS7Y/YDt8I8w0C+iRjQ=";
      ymlHash = "sha256-qweGcbtJ8GIo6tzNNPG7UB4Vf3oEcJX/uUO6gVEsd9E=";
    }
    {
      model = "korean_PP-OCRv5_mobile_rec";
      rev = "5c6f574b8e2230adf4287b33e736d71b9fabd28e";
      onnx = "korean_pp-ocrv5_mobile_rec.onnx";
      dict = "ppocrv5_korean_dict.txt";
      onnxHash = "sha256-kvC3eF5k/JCQEGokHPTB65dHKCRVgnJ1G4iipEdtOgg=";
      ymlHash = "sha256-91f6HEDpntzyfpzOh5uT6ypR+kb17zkJVom4w33XWZg=";
    }
    {
      model = "cyrillic_PP-OCRv5_mobile_rec";
      rev = "2cef88145434beb8afa9dd82d77d799eb1ad7b29";
      onnx = "cyrillic_pp-ocrv5_mobile_rec.onnx";
      dict = "ppocrv5_cyrillic_dict.txt";
      onnxHash = "sha256-U3HuHdqnmDzGLQgY2Z6YK2gEY4yF5Plg1ZpXQJThcuU=";
      ymlHash = "sha256-XHbMkfqYQQF4oJ9JjbEAUNDsFjSmYAU9MAWre+WB9QE=";
    }
    {
      model = "arabic_PP-OCRv5_mobile_rec";
      rev = "14aaedcd75825982689ecf5cd64ab33ee083215a";
      onnx = "arabic_pp-ocrv5_mobile_rec.onnx";
      dict = "ppocrv5_arabic_dict.txt";
      onnxHash = "sha256-eZET6/Jn++dC3rmes26NQsndxSkc6s+SrdQbTVKlkRA=";
      ymlHash = "sha256-ITaEGebAFsMdtV0xbVnhHBKOGRPm5v4QKHCEcQBD06Y=";
    }
    {
      model = "th_PP-OCRv5_mobile_rec";
      rev = "1d4adbbafb1034a2fd6618498575b81ea7b69f69";
      onnx = "th_pp-ocrv5_mobile_rec.onnx";
      dict = "ppocrv5_th_dict.txt";
      onnxHash = "sha256-J2GL5mAY+FmKwKUmpZP58c6/eU5+3tk0KOj7AW5Tf18=";
      ymlHash = "sha256-9rp/78OMof85jdr6ddZ9FuCzdXxObIM63/7pipgXZsk=";
    }
    {
      model = "devanagari_PP-OCRv5_mobile_rec";
      rev = "251aec19e36739540d35e2cc943f6aa7503b98e5";
      onnx = "devanagari_pp-ocrv5_mobile_rec.onnx";
      dict = "ppocrv5_devanagari_dict.txt";
      onnxHash = "sha256-y3iSEs6Wxp0+dHKK5DCdF5KB1oyzlF0GFrZ8r6tByYY=";
      ymlHash = "sha256-m9Fy3SZEDIzpTRzeXVuupq79x888XISS4L7t72VtTlQ=";
    }
  ];
in
linkFarm "hecate-ocr-models" (
  lib.mapAttrsToList (name: path: { inherit name path; }) (
    lib.mergeAttrsList ([ detector ] ++ recognizers)
  )
)
