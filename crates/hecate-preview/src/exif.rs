//! EXIF for the viewer's info pane and Satchel's spot: the fields a person reads, already
//! formatted, from JPEG, TIFF, HEIF, PNG and WebP (kamadak-exif reads the container).

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use exif::{In, Tag, Value};

/// The interesting fields of a photo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// `(label, value)` in reading order: camera, lens, date, exposure, aperture, ISO, focal
    /// length, flash, size, GPS.
    pub fields: Vec<(&'static str, String)>,
    /// EXIF orientation, 1 to 8 (1 when absent).
    pub orientation: u16,
    /// Decimal degrees.
    pub gps: Option<(f64, f64)>,
}

impl Summary {
    pub fn get(&self, label: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(l, _)| *l == label)
            .map(|(_, v)| v.as_str())
    }
}

/// Read the EXIF of `path`. `None` when there is none or the file can't be read.
pub fn read(path: &Path) -> Option<Summary> {
    let file = File::open(path).ok()?;
    let ex = exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()?;
    Some(summarize(&ex))
}

/// Summarize raw EXIF (a TIFF block, as found after `Exif\0\0`).
pub fn read_raw(data: Vec<u8>) -> Option<Summary> {
    exif::Reader::new().read_raw(data).ok().map(|e| summarize(&e))
}

fn summarize(ex: &exif::Exif) -> Summary {
    let field = |tag: Tag| ex.get_field(tag, In::PRIMARY);
    let text = |tag: Tag| {
        field(tag).map(|f| {
            f.display_value()
                .with_unit(ex)
                .to_string()
                .trim_matches('"')
                .trim()
                .to_string()
        })
    };
    let mut s = Summary {
        orientation: 1,
        ..Default::default()
    };
    let make = text(Tag::Make).unwrap_or_default();
    let model = text(Tag::Model).unwrap_or_default();
    let camera = if model.starts_with(&make) || make.is_empty() {
        model
    } else {
        format!("{make} {model}")
    };
    if !camera.trim().is_empty() {
        s.fields.push(("Camera", camera.trim().to_string()));
    }
    for (label, tag) in [
        ("Lens", Tag::LensModel),
        ("Taken", Tag::DateTimeOriginal),
        ("Exposure", Tag::ExposureTime),
        ("Aperture", Tag::FNumber),
        ("ISO", Tag::PhotographicSensitivity),
        ("Focal length", Tag::FocalLength),
        ("Flash", Tag::Flash),
        ("Software", Tag::Software),
    ] {
        if let Some(v) = text(tag).filter(|v| !v.is_empty()) {
            s.fields.push((label, v));
        }
    }
    if let (Some(w), Some(h)) = (
        field(Tag::PixelXDimension).and_then(|f| f.value.get_uint(0)),
        field(Tag::PixelYDimension).and_then(|f| f.value.get_uint(0)),
    ) {
        s.fields.push(("Size", format!("{w} × {h}")));
    }
    if let Some(o) = field(Tag::Orientation).and_then(|f| f.value.get_uint(0))
        && (1..=8).contains(&o)
    {
        s.orientation = o as u16;
    }
    let coord = |tag: Tag, reftag: Tag| -> Option<f64> {
        let Value::Rational(v) = &field(tag)?.value else {
            return None;
        };
        if v.len() < 3 {
            return None;
        }
        let deg = v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0;
        let r = text(reftag).unwrap_or_default();
        Some(if r.starts_with('S') || r.starts_with('W') {
            -deg
        } else {
            deg
        })
    };
    if let (Some(lat), Some(lon)) = (
        coord(Tag::GPSLatitude, Tag::GPSLatitudeRef),
        coord(Tag::GPSLongitude, Tag::GPSLongitudeRef),
    ) {
        s.gps = Some((lat, lon));
        s.fields.push(("Location", format!("{lat:.5}, {lon:.5}")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A big-endian TIFF block with Make, Model, Orientation and XResolution.
    fn tiff() -> Vec<u8> {
        let mut t = b"MM\0\x2a\0\0\0\x08".to_vec();
        let entries: u16 = 4;
        t.extend(entries.to_be_bytes());
        let data_at = 8 + 2 + 12 * entries as u32 + 4;
        let make = b"Witch\0";
        let model = b"Witch Lens Eye\0";
        let mut extra = Vec::new();
        let mut entry = |tag: u16, ty: u16, count: u32, value: [u8; 4], t: &mut Vec<u8>| {
            t.extend(tag.to_be_bytes());
            t.extend(ty.to_be_bytes());
            t.extend(count.to_be_bytes());
            t.extend(value);
        };
        let off = |n: usize| (data_at + n as u32).to_be_bytes();
        entry(0x010f, 2, make.len() as u32, off(0), &mut t);
        extra.extend(make);
        entry(0x0110, 2, model.len() as u32, off(extra.len()), &mut t);
        extra.extend(model);
        entry(0x0112, 3, 1, [0, 8, 0, 0], &mut t);
        entry(0x011a, 5, 1, off(extra.len()), &mut t); // XResolution 72/1
        extra.extend(72u32.to_be_bytes());
        extra.extend(1u32.to_be_bytes());
        t.extend(0u32.to_be_bytes());
        t.extend(extra);
        t
    }

    #[test]
    fn fields_and_orientation() {
        let s = read_raw(tiff()).unwrap();
        assert_eq!(s.orientation, 8);
        // The model repeats the make: shown once.
        assert_eq!(s.get("Camera"), Some("Witch Lens Eye"));
    }

    #[test]
    fn no_exif() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.png");
        std::fs::write(&p, b"not an image").unwrap();
        assert!(read(&p).is_none());
    }
}
