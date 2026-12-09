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
pub const SCRIPT: &str = r#"tesseract "$1" stdout -l "$(tesseract --list-langs 2>/dev/null | awk 'NR>1 && $1 != "osd" {print $1}' | tr '\n' '+' | sed 's/+$//')" tsv 2>/dev/null"#;

#[cfg(test)]
mod tests {
    use super::*;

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
