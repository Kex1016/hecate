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
    /// What the general model's doubtful lines are read again with, in this order.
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

    fn has(self, c: char) -> bool {
        let c = c as u32;
        match self {
            Script::General => false,
            Script::Korean => matches!(c, 0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af),
            Script::Cyrillic => matches!(c, 0x0400..=0x052f),
            Script::Arabic => is_arabic(c),
            Script::Thai => matches!(c, 0x0e00..=0x0e7f),
            Script::Devanagari => matches!(c, 0x0900..=0x097f),
        }
    }

    /// Whether enough of `text`'s letters are in this script for a fallback's reading to
    /// count. A script's recognizer also reads other scripts, as Latin lookalikes or noise,
    /// often with a good score: Korean's makes `CeroAHA B MocKBe` of Russian.
    pub fn wrote(self, text: &str) -> bool {
        let letters = text.chars().filter(|c| c.is_alphanumeric()).count();
        let own = text
            .chars()
            .filter(|&c| c.is_alphanumeric() && self.has(c))
            .count();
        self == Script::General || (own > 0 && own * 10 >= letters * 3)
    }

    /// Whether `text` holds anything only this script could have written, however much of
    /// the line is Latin. Enough for the chosen language, whose lines are often mixed
    /// (`Steam Deck OLED 설정`). Cyrillic letters that look Latin prove nothing: its
    /// recognizer reads `CAT` as `САТ`.
    pub fn appears_in(self, text: &str) -> bool {
        match self {
            Script::General => true,
            Script::Cyrillic => text
                .chars()
                .any(|c| self.has(c) && !"АВЕЗКМНОРСТУХаеорсухкмт".contains(c)),
            _ => text.chars().any(|c| c.is_alphabetic() && self.has(c)),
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

fn is_arabic(c: u32) -> bool {
    matches!(c, 0x0600..=0x06ff | 0x0750..=0x077f | 0xfb50..=0xfdff | 0xfe70..=0xfeff)
}

/// A right-to-left line as the recognizer gives it, left to right across the image, put in
/// reading order. Latin words, numbers and what sits inside them (addresses, prices) keep
/// their own order, and brackets, read by their shape, are turned round.
pub fn logical_order(visual: &str) -> String {
    // Letters of any left-to-right alphabet, and digits, Arabic ones included.
    let ltr = |c: char| {
        matches!(c, '\u{660}'..='\u{669}' | '\u{6f0}'..='\u{6f9}')
            || (c.is_alphanumeric() && !is_arabic(c as u32))
    };
    // What may sit inside a left-to-right run, between two of its characters.
    let joins = |c: char| !is_arabic(c as u32) && !"()[]".contains(c);
    // Signs that stay with the number or name they touch.
    let before = |c: char| "$€£¥₩#@+-".contains(c);
    let after = |c: char| "%$€£¥₩+".contains(c) || matches!(c, '\u{300}'..='\u{36f}');
    let chars: Vec<char> = visual.chars().collect();
    let mut runs: Vec<String> = vec![];
    let mut i = 0;
    while i < chars.len() {
        let mut end = i + 1;
        let mut start = i;
        while start < chars.len() && before(chars[start]) {
            start += 1;
        }
        if start < chars.len() && ltr(chars[start]) {
            end = start + 1;
            let mut j = end;
            while j < chars.len() && (ltr(chars[j]) || joins(chars[j])) {
                j += 1;
                if ltr(chars[j - 1]) {
                    end = j;
                }
            }
            while end < chars.len() && after(chars[end]) {
                end += 1;
            }
        }
        let run = chars[i..end].iter().map(|&c| match c {
            '(' => ')',
            ')' => '(',
            '[' => ']',
            ']' => '[',
            c => c,
        });
        runs.push(run.collect());
        i = end;
    }
    runs.reverse();
    runs.concat()
}

/// A line scored under this is read again by the other recognizers, weak or not: a wrong
/// script often scores around 0.5, a right one near 1.
const SURE: f32 = 0.8;

/// A line no recognizer scored this well is noise, mostly a script none of them knows
/// (Hebrew, Tamil and so on), and is left out.
const READABLE: f32 = 0.6;

/// How many lines a recognizer gets at a time. A batch is padded to its widest line, so a
/// whole screen in one batch takes gigabytes.
const BATCH: usize = 4;

/// A line in capitals can be Russian with only letters that look Latin (`РЕСТОРАН СОРТ`),
/// which the general model reads as `PECTOPAH COPT`. It is believed when not one Latin letter
/// came with it and it scores close to the general reading: Latin text read as lookalikes
/// (`CAT` as `САТ`) scores far lower.
fn all_cyrillic(old: &Line, new: &Line, script: Script) -> bool {
    script == Script::Cyrillic
        && new.confidence > old.confidence - 0.12
        && new.text.chars().any(char::is_alphabetic)
        && new
            .text
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(|c| script.has(c))
}

/// Whether `new`, read by `script`, should take the place of `old`. The chosen source
/// language's recognizer (`chosen`) read every line before this split, so it wins whenever
/// its script shows up at all and it isn't much less sure than the general model, which is
/// very sure of a mixed line's Latin half and drops the rest.
fn replaces(old: &Line, new: &Line, script: Script, chosen: bool) -> bool {
    let (shows, margin) = if chosen {
        (
            script.appears_in(&new.text) || all_cyrillic(old, new, script),
            -0.15,
        )
    } else {
        (script.wrote(&new.text), 0.)
    };
    !weak(new) && shows && (weak(old) || new.confidence > old.confidence + margin)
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

/// Reads `image`: the lines, top to bottom. The general model reads every line first. The
/// recognizer of `script` (the translator's source language) then reads them all, and lines
/// still in doubt are tried with the others, so a chosen language never garbles another.
pub fn read(
    models: &Path,
    image: image::RgbImage,
    script: Script,
) -> Result<Vec<Line>, Box<dyn std::error::Error>> {
    let (rec, dict) = Script::General.files();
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

    if script != Script::General {
        let all: Vec<usize> = (0..lines.len()).collect();
        read_again(models, &image, &mut lines, &all, script, true)?;
    }
    for other in Script::FALLBACKS {
        // Small boxes (icons, a lone glyph) aren't worth loading the others for.
        let doubtful: Vec<usize> = (0..lines.len())
            .filter(|&i| {
                let l = &lines[i];
                (weak(l) || l.confidence < SURE) && l.at.w >= 3. * l.at.h
            })
            .collect();
        if other != script {
            read_again(models, &image, &mut lines, &doubtful, other, false)?;
        }
    }

    let found = lines.len();
    lines.retain(|l| l.confidence >= READABLE && l.text.chars().any(char::is_alphanumeric));
    if lines.len() < found {
        eprintln!(
            "hecate-ocr: left out {} unreadable lines (it reads Latin, Greek, Chinese, \
             Japanese, Korean, Cyrillic, Arabic, Thai and Devanagari)",
            found - lines.len()
        );
    }
    lines.sort_by(|a, b| a.at.y.total_cmp(&b.at.y).then(a.at.x.total_cmp(&b.at.x)));
    Ok(lines)
}

/// Reads the lines numbered in `which` with `script`'s recognizer, and keeps each reading
/// that beats the one there.
fn read_again(
    models: &Path,
    image: &image::RgbImage,
    lines: &mut [Line],
    which: &[usize],
    script: Script,
    chosen: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if which.is_empty() {
        return Ok(());
    }
    let (rec, dict) = script.files();
    let recognizer = TextRecognitionPredictor::builder()
        .dict_path(models.join(dict))
        .build(models.join(rec))?;
    // Lines of about the same shape together, so that little of a batch is padding.
    let mut by_shape = which.to_vec();
    by_shape.sort_by(|&a, &b| {
        let shape = |i: usize| lines[i].at.w / lines[i].at.h.max(1.);
        shape(a).total_cmp(&shape(b))
    });
    for batch in by_shape.chunks(BATCH) {
        let crops: Vec<image::RgbImage> = batch
            .iter()
            .map(|&i| {
                let r = lines[i].at;
                let x = (r.x.max(0.) as u32).min(image.width() - 1);
                let y = (r.y.max(0.) as u32).min(image.height() - 1);
                let w = (r.w.ceil() as u32).clamp(1, image.width() - x);
                let h = (r.h.ceil() as u32).clamp(1, image.height() - y);
                image::imageops::crop_imm(image, x, y, w, h).to_image()
            })
            .collect();
        let got = recognizer.predict(crops)?;
        for (n, &i) in batch.iter().enumerate() {
            let mut text = got.texts.get(n).map(|t| t.trim().to_owned()).unwrap_or_default();
            if script == Script::Arabic {
                text = logical_order(&text);
            }
            let new = Line {
                at: lines[i].at,
                text,
                confidence: got.scores.get(n).copied().unwrap_or(0.),
            };
            if replaces(&lines[i], &new, script, chosen) {
                lines[i] = new;
            }
        }
    }
    Ok(())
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
