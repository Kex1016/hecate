//! Reading a screenshot with PaddleOCR's models (PP-OCRv6 small, plus the PP-OCRv5 script
//! recognizers for what the general model can't read), and grouping the lines it finds into
//! paragraphs for the translator.

use std::path::{Path, PathBuf};

use oar_ocr::domain::tasks::TextDetectionConfig;
use oar_ocr::prelude::*;

/// A box in image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn union(self, o: Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect {
            x,
            y,
            w: self.right().max(o.right()) - x,
            h: self.bottom().max(o.bottom()) - y,
        }
    }
}

/// One detected line of text.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub at: Rect,
    pub text: String,
    pub confidence: f32,
}

/// Lines that read as one block: its lines, top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub at: Rect,
    pub lines: Vec<String>,
    pub confidence: f32,
}

impl Paragraph {
    /// The lines as one run of text, for translating: joined with a space, or with nothing
    /// between two CJK characters.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            if let (Some(a), Some(b)) = (out.chars().last(), line.chars().next())
                && !(is_cjk(a) && is_cjk(b))
            {
                out.push(' ');
            }
            out.push_str(line);
        }
        out
    }
}

/// A script with a recognizer of its own. The general model reads Chinese, Japanese,
/// Latin (accents included) and Greek; these read what it can't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    General,
    Korean,
    Cyrillic,
    Arabic,
    Thai,
    Devanagari,
}

impl Script {
    /// What the general model's weak lines are read again with, in this order.
    pub const FALLBACKS: [Script; 5] = [
        Script::Korean,
        Script::Cyrillic,
        Script::Arabic,
        Script::Thai,
        Script::Devanagari,
    ];

    /// The script of an ISO 639-1 language (what `trans` and the translator settings use).
    pub fn of_language(iso: &str) -> Script {
        match iso.split(['-', '_']).next().unwrap_or("") {
            "ko" => Script::Korean,
            "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "ky" | "mn" | "tg" | "tt" | "ba" | "cv" => {
                Script::Cyrillic
            }
            "ar" | "fa" | "ur" | "ug" | "ps" | "ku" | "sd" => Script::Arabic,
            "th" => Script::Thai,
            "hi" | "mr" | "ne" | "sa" | "bh" | "mai" | "kok" => Script::Devanagari,
            _ => Script::General,
        }
    }

    /// Its model and dictionary, as file names in the models directory.
    pub fn files(self) -> (&'static str, &'static str) {
        match self {
            Script::General => ("pp-ocrv6_small_rec.onnx", "ppocrv6_dict.txt"),
            Script::Korean => ("korean_pp-ocrv5_mobile_rec.onnx", "ppocrv5_korean_dict.txt"),
            Script::Cyrillic => ("cyrillic_pp-ocrv5_mobile_rec.onnx", "ppocrv5_cyrillic_dict.txt"),
            Script::Arabic => ("arabic_pp-ocrv5_mobile_rec.onnx", "ppocrv5_arabic_dict.txt"),
            Script::Thai => ("th_pp-ocrv5_mobile_rec.onnx", "ppocrv5_th_dict.txt"),
            Script::Devanagari => (
                "devanagari_pp-ocrv5_mobile_rec.onnx",
                "ppocrv5_devanagari_dict.txt",
            ),
        }
    }
}

/// The detector, shared by every recognizer.
pub const DETECTOR: &str = "pp-ocrv6_small_det.onnx";

/// Where the models are: `$HECATE_OCR_MODELS`, else the directory the package was built with.
pub fn models_dir() -> Option<PathBuf> {
    std::env::var_os("HECATE_OCR_MODELS")
        .map(PathBuf::from)
        .or_else(|| option_env!("HECATE_OCR_MODELS").map(PathBuf::from))
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x30ff   // CJK punctuation, hiragana, katakana
        | 0x3400..=0x4dbf // CJK extension A
        | 0x4e00..=0x9fff // CJK unified ideographs
        | 0xf900..=0xfaff // compatibility ideographs
        | 0xff00..=0xffef // full-width forms
        | 0xac00..=0xd7af // hangul syllables
    )
}

/// A line the recognizer most likely couldn't read: no letters or digits where the box is
/// wide enough for several, or a low score. What the general model makes of Hangul or
/// Cyrillic is an empty string or a few dots.
pub fn weak(line: &Line) -> bool {
    let glyphs = line.text.chars().filter(|c| c.is_alphanumeric()).count() as f32;
    // A CJK glyph is about as wide as the line is tall, Latin about half that, so a line
    // `w / h` long holds at least that many glyphs; a quarter of it is a generous floor.
    let room = (line.at.w / line.at.h.max(1.)).max(1.);
    line.confidence < 0.5 || glyphs == 0. || glyphs < room * 0.25
}

/// The PP-OCRv6 detector settings PaddleOCR ships for the small model.
fn detection() -> TextDetectionConfig {
    TextDetectionConfig {
        score_threshold: 0.2,
        box_threshold: 0.45,
        unclip_ratio: 1.4,
        max_candidates: 3000,
        ..TextDetectionConfig::default()
    }
}

fn rect(b: &oar_ocr::processors::BoundingBox) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &b.points {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    if x0 > x1 {
        return Rect::default();
    }
    Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

/// Reads `image`: the lines, top to bottom. `script` picks the first recognizer (from the
/// translator's source language); lines it can't read are tried again with the others.
pub fn read(
    models: &Path,
    image: image::RgbImage,
    script: Script,
) -> Result<Vec<Line>, Box<dyn std::error::Error>> {
    let (rec, dict) = script.files();
    let ocr = OAROCRBuilder::new(models.join(DETECTOR), models.join(rec), models.join(dict))
        .text_detection_config(detection())
        .build()?;
    let page = ocr.predict(vec![image.clone()])?.remove(0);
    let mut lines: Vec<Line> = page
        .text_regions
        .iter()
        .map(|r| Line {
            at: rect(&r.bounding_box),
            text: r.text.as_deref().unwrap_or("").trim().to_owned(),
            confidence: r.confidence.unwrap_or(0.),
        })
        .filter(|l| l.at.w >= 1. && l.at.h >= 1.)
        .collect();

    // Weak lines wide enough to hold text, read again with every other script's recognizer;
    // the reading with the best score that isn't weak itself wins. Small boxes (icons, a
    // lone glyph) aren't worth loading the others for.
    let todo: Vec<usize> = (0..lines.len())
        .filter(|&i| weak(&lines[i]) && lines[i].at.w >= 3. * lines[i].at.h)
        .collect();
    if !todo.is_empty() {
        let crops: Vec<image::RgbImage> = todo
            .iter()
            .map(|&i| {
                let r = lines[i].at;
                let x = (r.x.max(0.) as u32).min(image.width() - 1);
                let y = (r.y.max(0.) as u32).min(image.height() - 1);
                let w = (r.w.ceil() as u32).clamp(1, image.width() - x);
                let h = (r.h.ceil() as u32).clamp(1, image.height() - y);
                image::imageops::crop_imm(&image, x, y, w, h).to_image()
            })
            .collect();
        let mut best: Vec<Option<Line>> = vec![None; todo.len()];
        let others = std::iter::once(Script::General)
            .chain(Script::FALLBACKS)
            .filter(|s| *s != script);
        for other in others {
            let (rec, dict) = other.files();
            let recognizer = TextRecognitionPredictor::builder()
                .dict_path(models.join(dict))
                .build(models.join(rec))?;
            let got = recognizer.predict(crops.clone())?;
            for (n, &i) in todo.iter().enumerate() {
                let candidate = Line {
                    at: lines[i].at,
                    text: got.texts.get(n).map(|t| t.trim().to_owned()).unwrap_or_default(),
                    confidence: got.scores.get(n).copied().unwrap_or(0.),
                };
                let better = best[n]
                    .as_ref()
                    .is_none_or(|b| candidate.confidence > b.confidence);
                if !weak(&candidate) && better {
                    best[n] = Some(candidate);
                }
            }
        }
        for (n, &i) in todo.iter().enumerate() {
            if let Some(line) = best[n].take() {
                lines[i] = line;
            }
        }
    }

    lines.retain(|l| l.text.chars().any(char::is_alphanumeric));
    lines.sort_by(|a, b| a.at.y.total_cmp(&b.at.y).then(a.at.x.total_cmp(&b.at.x)));
    Ok(lines)
}

/// Whether `next` carries on the paragraph whose last line is `last`: about as tall, starting
/// less than half a line below it, and either starting at the same left edge or centred under
/// it. The detector's boxes are padded (`unclip_ratio`), so wrapped lines nearly touch, and the
/// space between paragraphs on a web page is about half a box or more.
fn continues(last: &Rect, next: &Rect) -> bool {
    let h = last.h.max(next.h);
    let similar = last.h.min(next.h) / h > 0.7;
    let gap = next.y - last.bottom();
    let below = gap > -0.3 * h && gap < 0.4 * h;
    let left = (last.x - next.x).abs() < 1.5 * h;
    let centred = ((last.x + last.right()) / 2. - (next.x + next.right()) / 2.).abs() < 1.5 * h;
    let overlap = last.right().min(next.right()) - last.x.max(next.x) > 0.;
    similar && below && overlap && (left || centred)
}

/// Lines (top to bottom) grouped into paragraphs, in reading order.
pub fn paragraphs(lines: &[Line]) -> Vec<Paragraph> {
    // Each paragraph with the box of its last line.
    let mut out: Vec<(Paragraph, Rect, usize)> = vec![];
    for line in lines {
        let host = out
            .iter_mut()
            .filter(|(_, last, _)| continues(last, &line.at))
            .min_by(|a, b| {
                let d = |r: &Rect| (line.at.y - r.bottom()).abs() + (line.at.x - r.x).abs();
                d(&a.1).total_cmp(&d(&b.1))
            });
        match host {
            Some((p, last, n)) => {
                p.at = p.at.union(line.at);
                p.lines.push(line.text.clone());
                p.confidence += line.confidence;
                *last = line.at;
                *n += 1;
            }
            None => out.push((
                Paragraph {
                    at: line.at,
                    lines: vec![line.text.clone()],
                    confidence: line.confidence,
                },
                line.at,
                1,
            )),
        }
    }
    let mut out: Vec<Paragraph> = out
        .into_iter()
        .map(|(mut p, _, n)| {
            p.confidence /= n as f32;
            p
        })
        .collect();
    out.sort_by(|a, b| a.at.y.total_cmp(&b.at.y).then(a.at.x.total_cmp(&b.at.x)));
    out
}

/// One paragraph per line: `x y w h confidence text`, tab-separated, the text with its
/// lines joined ([`Paragraph::text`]) and any tab or newline in it made a space.
pub fn tsv(paragraphs: &[Paragraph]) -> String {
    let mut out = String::new();
    for p in paragraphs {
        let text: String = p
            .text()
            .chars()
            .map(|c| {
                if c == '\t' || c == '\n' || c == '\r' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        out.push_str(&format!(
            "{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.3}\t{}\n",
            p.at.x, p.at.y, p.at.w, p.at.h, p.confidence, text
        ));
    }
    out
}

/// The text as a person would copy it: each paragraph's lines on lines of their own, a blank
/// line between paragraphs.
pub fn plain(paragraphs: &[Paragraph]) -> String {
    paragraphs
        .iter()
        .map(|p| p.lines.join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests;
