//! Reading the frozen screen: tesseract's TSV, words grouped into paragraphs with their boxes
//! (what Google Cloud Vision's `coherentParagraphs` gave the QML translator), and each box's
//! background and text colour (`text_color.py`, [`crate::services::images::color`]).

use std::collections::BTreeMap;

/// A box in capture pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Px {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Px {
    fn union(self, o: Px) -> Px {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Px {
            x,
            y,
            w: (self.x + self.w).max(o.x + o.w) - x,
            h: (self.y + self.h).max(o.y + o.h) - y,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub text: String,
    pub at: Px,
    /// `#rrggbb`, from the box's pixels.
    pub background: String,
    pub ink: String,
}

/// Paragraphs from `tesseract ... tsv`: the words (level 5) with text, grouped by block and
/// paragraph, lines joined with a space, in reading order.
pub fn paragraphs(tsv: &str) -> Vec<Paragraph> {
    // (page, block, paragraph) to its words (line, word) and box
    type Words = (Vec<(u32, String)>, Px);
    let mut groups: BTreeMap<(u32, u32, u32), Words> = BTreeMap::new();
    for line in tsv.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let word = cols[11].trim();
        if word.is_empty() {
            continue;
        }
        let n = |i: usize| cols[i].trim().parse::<f32>().unwrap_or(0.);
        let conf = n(10);
        if conf < 0. {
            continue;
        }
        let key = (n(1) as u32, n(2) as u32, n(3) as u32);
        let at = Px {
            x: n(6),
            y: n(7),
            w: n(8),
            h: n(9),
        };
        let e = groups.entry(key).or_insert_with(|| (vec![], at));
        e.0.push((n(4) as u32, word.to_owned()));
        e.1 = e.1.union(at);
    }
    groups
        .into_values()
        .map(|(words, at)| Paragraph {
            text: words.into_iter().map(|(_, w)| w).collect::<Vec<_>>().join(" "),
            at,
            background: String::new(),
            ink: String::new(),
        })
        .filter(|p| p.text.chars().any(char::is_alphanumeric))
        .collect()
}

/// Each paragraph's colours, from its box in the capture.
pub fn colour(paragraphs: &mut [Paragraph], img: &image::RgbImage) {
    for p in paragraphs {
        let x = (p.at.x.max(0.) as u32).min(img.width().saturating_sub(1));
        let y = (p.at.y.max(0.) as u32).min(img.height().saturating_sub(1));
        let w = (p.at.w as u32).clamp(1, img.width() - x);
        let h = (p.at.h as u32).clamp(1, img.height() - y);
        let crop = image::imageops::crop_imm(img, x, y, w, h).to_image();
        let c = crate::services::images::color::detect(&crop);
        p.background = c.background;
        p.ink = c.text;
    }
}

/// The text size (logical px, at scale 1) that fits `text` into a box `w` by `h`, the way
/// `SqueezedAnnotationStyledText` squeezes it: as large as the box's height allows, smaller
/// until the wrapped lines fit.
pub fn fit(text: &str, w: f32, h: f32) -> f32 {
    let chars = text.chars().count().max(1) as f32;
    let mut size = (h * 0.75).clamp(6., 40.);
    while size > 6. {
        let per_line = (w / (size * 0.55)).floor().max(1.);
        let lines = (chars / per_line).ceil();
        if lines * size * 1.25 <= h.max(size * 1.25) {
            break;
        }
        size -= 0.5;
    }
    size
}

/// The shell script: $1 the capture. All installed languages at once, as the region OCR.
/// tesseract on the capture (`$1`) in the languages `$2`, as TSV.
pub const SCRIPT: &str = r#"tesseract "$1" stdout -l "$2" tsv 2>/dev/null"#;

/// The languages tesseract has (`tesseract --list-langs`), `osd` left out.
pub const LIST: &str = r#"tesseract --list-langs 2>/dev/null | awk 'NR>1 && $1 != "osd" {print $1}'"#;

/// With at most this many languages installed, all of them are used (as the region tool's OCR
/// does). A full screen in every language a big install has (nixpkgs' tesseract has ~120)
/// takes minutes, so past that only English, the translator's source language and the
/// session's language are read, plus [`AUTO`] while the source is `auto`.
pub const ALL_UP_TO: usize = 8;

/// What a screen translator with no source language set reads besides English and `$LANG`:
/// the scripts a Latin model reads only as noise, which are what a screen translator is
/// mostly for (R5 #5). The QML used Google Cloud Vision, which reads any script. On a
/// 1920x1080 screen this takes about 2 s where English alone takes 0.6 s; setting a source
/// language brings it back down.
pub const AUTO: [&str; 4] = ["jpn", "chi_sim", "kor", "rus"];

/// ISO 639-1 (what `trans` and `$LANG` use) to tesseract's names.
fn tesseract_code(iso: &str) -> Option<&'static str> {
    Some(match iso {
        "en" => "eng",
        "de" => "deu",
        "fr" => "fra",
        "es" => "spa",
        "it" => "ita",
        "pt" => "por",
        "nl" => "nld",
        "hu" => "hun",
        "pl" => "pol",
        "cs" => "ces",
        "sk" => "slk",
        "ro" => "ron",
        "sv" => "swe",
        "da" => "dan",
        "no" | "nb" => "nor",
        "fi" => "fin",
        "tr" => "tur",
        "ru" => "rus",
        "uk" => "ukr",
        "el" => "ell",
        "ja" => "jpn",
        "ko" => "kor",
        "zh" | "zh-CN" => "chi_sim",
        "zh-TW" => "chi_tra",
        "ar" => "ara",
        "he" => "heb",
        "hi" => "hin",
        "th" => "tha",
        "vi" => "vie",
        _ => return None,
    })
}

/// The `-l` argument: every installed language when there are few, else English, the
/// translator's source language and the session's (`$LANG`), and with no source language
/// (`auto`, or one tesseract doesn't know) [`AUTO`]; those that are installed.
pub fn languages(installed: &[String], source: &str, lang_env: &str) -> String {
    if installed.len() <= ALL_UP_TO {
        return installed.join("+");
    }
    let session = lang_env.split(['_', '.', '@']).next().unwrap_or("");
    let source = tesseract_code(source);
    let mut wants = vec!["eng", source.unwrap_or(""), tesseract_code(session).unwrap_or("")];
    if source.is_none() {
        wants.extend(AUTO);
    }
    let mut out: Vec<&str> = vec![];
    for want in wants {
        if !want.is_empty() && installed.iter().any(|l| l == want) && !out.contains(&want) {
            out.push(want);
        }
    }
    if out.is_empty() {
        return installed.first().cloned().unwrap_or_else(|| "eng".into());
    }
    out.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_install_reads_a_few_languages() {
        let few: Vec<String> = ["eng", "deu"].map(String::from).to_vec();
        assert_eq!(languages(&few, "auto", "C"), "eng+deu");
        let many: Vec<String> = ["afr", "deu", "eng", "fra", "hun", "jpn", "kor", "rus", "spa"]
            .map(String::from)
            .to_vec();
        assert_eq!(languages(&many, "de", "hu_HU.UTF-8"), "eng+deu+hun");
        // no source language: English, the session's, and CJK and Cyrillic (R5 #5)
        assert_eq!(languages(&many, "auto", "en_US.UTF-8"), "eng+jpn+kor+rus");
        assert_eq!(languages(&many, "auto", "hu_HU.UTF-8"), "eng+hun+jpn+kor+rus");
        assert_eq!(languages(&many, "xx", ""), "eng+jpn+kor+rus");
        let mut all = many.clone();
        all.push("chi_sim".into());
        assert_eq!(languages(&all, "auto", "C"), "eng+jpn+chi_sim+kor+rus");
        assert_eq!(
            languages(&all, "ja", "C"),
            "eng+jpn",
            "a source language reads just that"
        );
    }

    const TSV: &str =
        "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t800\t600\t-1\t
5\t1\t1\t1\t1\t1\t10\t20\t50\t15\t96\tGuten
5\t1\t1\t1\t1\t2\t65\t20\t40\t15\t95\tTag
5\t1\t1\t1\t2\t1\t10\t40\t30\t15\t90\twelt
5\t1\t2\t1\t1\t1\t300\t200\t60\t20\t91\tHallo
5\t1\t2\t1\t1\t2\t370\t200\t10\t20\t-1\t
5\t1\t3\t1\t1\t1\t5\t5\t5\t5\t50\t|
";

    #[test]
    fn groups_words_into_paragraphs() {
        let p = paragraphs(TSV);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].text, "Guten Tag welt");
        assert_eq!(
            p[0].at,
            Px {
                x: 10.,
                y: 20.,
                w: 95.,
                h: 35.
            }
        );
        assert_eq!(p[1].text, "Hallo");
        assert!(paragraphs("").is_empty());
    }

    #[test]
    fn colours_come_from_the_box() {
        let mut img = image::RgbImage::from_pixel(40, 20, image::Rgb([255, 255, 255]));
        for x in 10..30 {
            for y in 8..12 {
                img.put_pixel(x, y, image::Rgb([0, 0, 0]));
            }
        }
        let mut p = vec![Paragraph {
            text: "x".into(),
            at: Px {
                x: 0.,
                y: 0.,
                w: 40.,
                h: 20.,
            },
            background: String::new(),
            ink: String::new(),
        }];
        colour(&mut p, &img);
        assert_eq!(p[0].background, "#ffffff");
        assert_eq!(p[0].ink, "#000000");
    }

    #[test]
    fn text_fits_its_box() {
        let one = fit("hello", 200., 20.);
        assert!((one - 15.).abs() < 0.01, "{one}");
        let long = fit(&"word ".repeat(40), 200., 20.);
        assert!(long < one);
        assert!(fit("x", 1., 1.) >= 6.);
    }
}
