//! Reading the frozen screen: `hecate-ocr` (crates/hecate-ocr, PaddleOCR's models) gives the
//! paragraphs and their boxes (what Google Cloud Vision's `coherentParagraphs` gave the QML
//! translator), and each box's background and text colour come from its pixels
//! (`text_color.py`, [`crate::services::images::color`]).

/// A box in capture pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Px {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub text: String,
    pub at: Px,
    /// `#rrggbb`, from the box's pixels.
    pub background: String,
    pub ink: String,
}

/// Paragraphs from `hecate-ocr`'s output: one per line, `x y w h confidence text`,
/// tab-separated, in reading order. Lines that don't parse, or hold no letter or digit, are
/// left out.
pub fn paragraphs(tsv: &str) -> Vec<Paragraph> {
    tsv.lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.splitn(6, '\t').collect();
            let [x, y, w, h, _conf, text] = cols[..] else {
                return None;
            };
            let n = |v: &str| v.trim().parse::<f32>().ok();
            let text = text.trim();
            if !text.chars().any(char::is_alphanumeric) {
                return None;
            }
            Some(Paragraph {
                text: text.to_owned(),
                at: Px {
                    x: n(x)?,
                    y: n(y)?,
                    w: n(w)?,
                    h: n(h)?,
                },
                background: String::new(),
                ink: String::new(),
            })
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    const TSV: &str = "10\t20\t95\t35\t0.970\tGuten Tag welt
300\t200\t60\t20\t0.910\tHallo
5\t5\t5\t5\t0.500\t|
oops
";

    #[test]
    fn reads_hecate_ocr_paragraphs() {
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
