use std::path::Path;
use std::sync::Arc;

use super::*;

/// haiiro's title face, a real font in this repository.
const JACQUARD: &[u8] = include_bytes!("../../../../../resources/fonts/haiiro/Jacquard24-Regular.ttf");

fn face_with(chars: &str) -> Face {
    let mut chars: Vec<char> = chars.chars().collect();
    chars.sort_unstable();
    Face {
        chars: Arc::new(chars),
        ..Face::default()
    }
}

#[test]
fn says_what_the_font_says() {
    let f = read(JACQUARD).unwrap();
    assert_eq!(f.family, "Jacquard 24");
    assert_eq!(f.style, "regular");
    assert_eq!(f.weight, 400);
    assert_eq!(f.format, "truetype font");
    assert!(f.glyphs > 200, "{}", f.glyphs);
    assert!(f.covers.contains(&"latin"), "{:?}", f.covers);
    assert!(f.lacks.contains(&"cyrillic"), "{:?}", f.lacks);
    assert!(f.lacks.contains(&"greek"), "{:?}", f.lacks);
    assert!(f.chars.contains(&'A') && !f.chars.contains(&'ж'));
}

#[test]
fn refuses_what_it_cannot_read_in_words() {
    assert!(read(b"wOF2\0\0\0\0").unwrap_err().contains("compressed web font"));
    assert!(read(b"wOFF\0\0\0\0").unwrap_err().contains("compressed web font"));
    assert!(read(b"not a font at all").unwrap_err().contains("not a font"));
    assert!(read(b"").is_err());
}

#[test]
fn knows_a_font_by_type_or_name() {
    assert!(is_font(Path::new("a.bin"), "font/ttf"));
    assert!(is_font(Path::new("a.bin"), "application/x-font-otf"));
    assert!(is_font(Path::new("A.OTF"), "application/octet-stream"));
    assert!(is_font(Path::new("a.woff2"), "font/woff2"));
    assert!(!is_font(Path::new("a.png"), "image/png"));
    // Bitmap fonts have no outlines to draw.
    assert!(!is_font(Path::new("a.pcf.gz"), "application/x-font-pcf"));
}

#[test]
fn samples_rise_from_the_smallest() {
    let f = read(JACQUARD).unwrap();
    let lines = sample_lines(&f, None);
    assert_eq!(lines.map(|l| l.0), [96, 64, 40, 24, 16]);
    let lines = sample_lines(&f, None);
    assert_eq!(lines[0].1, "Hecate at the crossroads");
    assert_eq!(lines[1].1, "Sphinx of black quartz, judge my vow.");
    assert!(lines[3].1.ends_with("0123456789"));
    assert!(lines[4].1.contains("0123456789 &"));
    let own = sample_lines(&f, Some("my own line"));
    assert!(own.iter().all(|l| l.1 == "my own line"));
}

#[test]
fn a_font_without_latin_shows_its_own_letters() {
    let f = face_with("αβγδεζηθικλμνξοπρστυφχψω");
    let lines = sample_lines(&f, None);
    assert!(lines[0].1.starts_with('α'), "{}", lines[0].1);
    assert!(
        lines
            .iter()
            .all(|l| l.1.chars().all(|c| f.chars.contains(&c) || c == ' '))
    );
    assert_eq!(grid_chars(&f).first(), Some(&'α'));
}

#[test]
fn the_grid_keeps_only_what_the_file_has() {
    let f = face_with("ABCxyz019&!");
    assert_eq!(grid_chars(&f).iter().collect::<String>(), "ABCxyz019&!");
}

#[test]
fn draws_with_the_file_alone() {
    let mut pen = Pen::new(Arc::new(JACQUARD.to_vec())).unwrap();
    let b = pen.draw("Ag", 48.0, 0xe0def4).unwrap();
    assert_eq!(b.rgba.len(), (b.width * b.height * 4) as usize);
    assert!(b.width > 20 && b.height >= 48, "{}x{}", b.width, b.height);
    let inked: Vec<&[u8; 4]> = b.rgba.as_chunks::<4>().0.iter().filter(|p| p[3] == 255).collect();
    assert!(!inked.is_empty());
    assert!(inked.iter().all(|p| p[..3] == [0xe0, 0xde, 0xf4]));
    // A line too long for a picture is cut, not refused.
    let long = "A".repeat(2000);
    assert!(pen.draw(&long, 96.0, 0).unwrap().width <= MAX_PICTURE);
    assert!(pen.draw("", 48.0, 0).is_none());
}

#[test]
fn says_whether_it_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Jacquard.ttf");
    std::fs::write(&file, JACQUARD).unwrap();
    let mut db = cosmic_text::fontdb::Database::new();
    assert_eq!(installed(&file, "Jacquard 24", &db), Installed::No);
    db.load_font_file(&file).unwrap();
    assert_eq!(installed(&file, "Jacquard 24", &db), Installed::ThisFile);
    let other = dir.path().join("elsewhere.ttf");
    std::fs::write(&other, JACQUARD).unwrap();
    assert_eq!(installed(&other, "Jacquard 24", &db), Installed::AnotherCopy);
}

#[test]
fn names_what_haiiro_uses_it_for() {
    assert_eq!(used_by("Jacquard 24"), Some("haiiro's titles"));
    assert_eq!(used_by("IBM VGA 8x16"), Some("haiiro's text"));
    assert_eq!(used_by("Unifont"), Some("haiiro's missing letters"));
    assert_eq!(used_by("Comic Sans"), None);
}
