//! Background and text colour of an image, as `text_color.py` found them: the background is
//! the median of the four corner pixels, the text is the median of the 5 % of pixels furthest
//! from it.

use image::RgbImage;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextColors {
    pub background: String,
    pub text: String,
}

fn hex(c: [i64; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// numpy's median of an integer column, truncated back to an integer like `.astype(int)`.
fn median(mut v: Vec<i64>) -> i64 {
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2
    }
}

/// numpy's default (linear) percentile of sorted values.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let pos = p / 100.0 * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

pub fn detect(img: &RgbImage) -> TextColors {
    let (w, h) = img.dimensions();
    let px = |x: u32, y: u32| img.get_pixel(x, y).0.map(i64::from);
    let corners = [px(0, 0), px(w - 1, 0), px(0, h - 1), px(w - 1, h - 1)];
    let bg: [i64; 3] = std::array::from_fn(|c| median(corners.iter().map(|p| p[c]).collect()));

    let dist = |p: [i64; 3]| {
        (0..3)
            .map(|c| ((p[c] - bg[c]) as f64).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    let pixels: Vec<[i64; 3]> = img.pixels().map(|p| p.0.map(i64::from)).collect();
    let dists: Vec<f64> = pixels.iter().map(|p| dist(*p)).collect();
    let mut sorted = dists.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let threshold = percentile(&sorted, 95.0);

    let text: Vec<[i64; 3]> = pixels
        .iter()
        .zip(&dists)
        .filter(|(_, d)| **d >= threshold)
        .map(|(p, _)| *p)
        .collect();
    let text_color = if text.is_empty() {
        [255, 255, 255]
    } else {
        std::array::from_fn(|c| median(text.iter().map(|p| p[c]).collect()))
    };
    TextColors {
        background: hex(bg),
        text: hex(text_color),
    }
}

/// Decode `bytes` (any format the `image` crate reads; alpha is dropped, as opencv's
/// `IMREAD_COLOR` does) and detect.
pub fn detect_bytes(bytes: &[u8]) -> Result<TextColors, String> {
    if bytes.is_empty() {
        return Err("No data received via stdin".into());
    }
    let img = image::load_from_memory(bytes).map_err(|_| "Could not decode image data".to_string())?;
    Ok(detect(&img.to_rgb8()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn light_text_on_dark() {
        let mut img = RgbImage::from_pixel(40, 20, Rgb([10, 10, 30]));
        for x in 5..35 {
            for y in 8..10 {
                img.put_pixel(x, y, Rgb([240, 230, 200]));
            }
        }
        let c = detect(&img);
        assert_eq!(c.background, "#0a0a1e");
        assert_eq!(c.text, "#f0e6c8");
    }

    #[test]
    fn flat_image_is_its_own_text() {
        let img = RgbImage::from_pixel(8, 8, Rgb([1, 2, 3]));
        let c = detect(&img);
        assert_eq!((c.background.as_str(), c.text.as_str()), ("#010203", "#010203"));
    }

    #[test]
    fn errors_match_the_script() {
        assert_eq!(detect_bytes(&[]).unwrap_err(), "No data received via stdin");
        assert_eq!(detect_bytes(b"nope").unwrap_err(), "Could not decode image data");
    }
}
