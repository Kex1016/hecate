//! `hecate-ocr [--lang <iso>] [--text] <image|->`: the text on a screenshot, read with
//! PaddleOCR's models. Prints one paragraph per line (`x y w h confidence text`, tab-separated)
//! for the screen translator, or with `--text` the text as a person would copy it, for the
//! region tool. `--lang` is the translator's source language (`auto` or ISO 639-1); it picks
//! the recognizer tried first.

use std::io::{Read, Write};
use std::process::ExitCode;

use hecate_ocr::Script;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-ocr: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut lang = String::from("auto");
    let mut text = false;
    let mut input = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--lang" => lang = args.next().ok_or("--lang needs a language")?,
            "--text" => text = true,
            "-h" | "--help" => {
                println!("usage: hecate-ocr [--lang <iso>] [--text] <image|->");
                return Ok(());
            }
            _ if input.is_none() => input = Some(a),
            _ => return Err(format!("unexpected argument {a}").into()),
        }
    }
    let input = input.ok_or("no image (a path, or - for stdin)")?;
    let models = hecate_ocr::models_dir().ok_or("HECATE_OCR_MODELS is not set")?;

    let bytes = if input == "-" {
        let mut b = vec![];
        std::io::stdin().read_to_end(&mut b)?;
        b
    } else {
        std::fs::read(&input)?
    };
    let image = image::load_from_memory(&bytes)?.to_rgb8();

    let lines = hecate_ocr::read(&models, image, Script::of_language(&lang))?;
    let paragraphs = hecate_ocr::paragraphs(&lines);
    let out = if text {
        hecate_ocr::plain(&paragraphs)
    } else {
        hecate_ocr::tsv(&paragraphs)
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(out.as_bytes())?;
    if text && !out.is_empty() {
        stdout.write_all(b"\n")?;
    }
    Ok(())
}
