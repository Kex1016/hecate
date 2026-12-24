//! Dark pages: a page's ink in the text ink on the surface, its pictures dithered to a few of
//! haiiro's colours. A way of looking at a page: the file and what is printed stay as they are.

use haiiro_iced::tokens::palette;

use crate::engine::{Area, Image, Rect, Rotation};

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
/// What a picture is made of, from dark to light.
const SHADES: [u32; 5] = [
    palette::BASE,
    palette::OVERLAY,
    palette::HIGHLIGHT_HIGH,
    palette::SUBTLE,
    palette::TEXT,
];
/// A picture this large a part of its page is the page: a scan, which is ink on paper too.
const SCAN: f32 = 0.7;
/// A picture of which this much is as white as paper is ink on paper too: a drawing, a chart, or a
/// see-through one that only has some letters on it. As a picture it would be a bright block.
const PAPER: f32 = 0.6;

fn rgb(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

/// How light a pixel is, 0 to 255.
fn light(p: &[u8]) -> u8 {
    ((u32::from(p[0]) * 77 + u32::from(p[1]) * 151 + u32::from(p[2]) * 28) >> 8) as u8
}

/// Where the pictures of a page are in the pixels of a drawing of it. `points` is the page before
/// the reader turned it, `size` all of the drawn page and `area` the part that was drawn.
pub fn pictures(
    images: &[Rect],
    points: (f32, f32),
    rotation: Rotation,
    size: (u32, u32),
    area: Option<Area>,
) -> Vec<[u32; 4]> {
    let page = points.0 * points.1;
    let turned = if rotation.is_sideways() {
        (points.1, points.0)
    } else {
        points
    };
    let (sx, sy) = (size.0 as f32 / turned.0, size.1 as f32 / turned.1);
    let area = area.unwrap_or(Area {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    });
    images
        .iter()
        .filter(|r| r.width() * r.height() < page * SCAN)
        .filter_map(|r| {
            let r = rotation.rect(*r, points.0, points.1);
            let clip = |v: f32, from: u32, len: u32| (v - from as f32).clamp(0., len as f32) as u32;
            let [l, t, r, b] = [
                clip((r.left * sx).round(), area.x, area.width),
                clip((r.top * sy).round(), area.y, area.height),
                clip((r.right * sx).round(), area.x, area.width),
                clip((r.bottom * sy).round(), area.y, area.height),
            ];
            (l < r && t < b).then_some([l, t, r, b])
        })
        .collect()
}

fn is_paper(image: &Image, [left, top, right, bottom]: [u32; 4]) -> bool {
    let row = |y: u32| {
        let from = (y * image.width + left) as usize * 4;
        let to = (y * image.width + right) as usize * 4;
        image.pixels.get(from..to).unwrap_or_default()
    };
    let white = (top..bottom)
        .flat_map(|y| row(y).as_chunks::<4>().0)
        .filter(|p| light(*p) >= 250)
        .count();
    white as f32 > ((right - left) * (bottom - top)) as f32 * PAPER
}

/// Recolours a drawn page. `cell` is how many of its pixels make one of a picture's.
pub fn darken(image: &mut Image, pictures: &[[u32; 4]], cell: u32) {
    let (ink, paper) = (rgb(palette::TEXT), rgb(palette::SURFACE));
    let mut ramp = [[0u8; 3]; 256];
    for (l, out) in ramp.iter_mut().enumerate() {
        for c in 0..3 {
            let (from, to) = (i32::from(ink[c]), i32::from(paper[c]));
            out[c] = (from + (to - from) * l as i32 / 255) as u8;
        }
    }
    let width = image.width.max(1);
    // which pixels belong to a picture; pictures may lie on each other, and are done once
    let mut covered = vec![false; image.pixels.len() / 4];
    let cell = cell.max(1);
    // looked at before anything is recoloured, because they may lie on each other
    let pictures: Vec<_> = pictures.iter().filter(|p| !is_paper(image, **p)).collect();
    for [left, top, right, bottom] in pictures {
        for y in (*top..*bottom).step_by(cell as usize) {
            for x in (*left..*right).step_by(cell as usize) {
                let at = (y * width + x) as usize;
                if covered.get(at).copied() != Some(false) {
                    continue;
                }
                let shade = shade(light(&image.pixels[at * 4..]), x / cell, y / cell);
                for yy in y..(y + cell).min(*bottom) {
                    for xx in x..(x + cell).min(*right) {
                        let at = (yy * width + xx) as usize;
                        if !covered[at] {
                            covered[at] = true;
                            image.pixels[at * 4..at * 4 + 3].copy_from_slice(&shade);
                        }
                    }
                }
            }
        }
    }
    for (p, covered) in image.pixels.as_chunks_mut::<4>().0.iter_mut().zip(covered) {
        if !covered {
            let to = ramp[usize::from(light(p))];
            p[..3].copy_from_slice(&to);
        }
    }
}

fn shade(light: u8, x: u32, y: u32) -> [u8; 3] {
    let steps = (SHADES.len() - 1) as u32;
    let level = u32::from(light) * steps;
    let over = u32::from(BAYER[(y % 4) as usize][(x % 4) as usize]) * 255 / 16;
    rgb(SHADES[(level / 255 + u32::from(level % 255 > over)).min(steps) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, grey: u8) -> Image {
        Image {
            width,
            height,
            pixels: [grey, grey, grey, 255].repeat((width * height) as usize),
        }
    }

    #[test]
    fn paper_turns_dark_and_ink_light() {
        let mut paper = picture(4, 1, 255);
        paper.pixels[..3].copy_from_slice(&[0, 0, 0]);
        darken(&mut paper, &[], 1);
        assert_eq!(&paper.pixels[..3], rgb(palette::TEXT));
        assert_eq!(&paper.pixels[4..8], [0x1f, 0x1d, 0x2e, 255]);
    }

    #[test]
    fn a_picture_keeps_its_light_side_light() {
        let mut page = picture(8, 8, 240);
        // the same part twice: the second time must not dither what is dithered
        darken(&mut page, &[[0, 0, 4, 8], [0, 0, 4, 4]], 2);
        assert_eq!(&page.pixels[..3], rgb(palette::TEXT));
        assert!(light(&page.pixels[7 * 4..]) < 60);
        let mut grey = picture(16, 16, 90);
        darken(&mut grey, &[[0, 0, 16, 16]], 1);
        let shades: Vec<_> = SHADES.iter().map(|s| rgb(*s)).collect();
        assert!(
            grey.pixels
                .chunks(4)
                .all(|p| shades.contains(&[p[0], p[1], p[2]]))
        );
        assert!(grey.pixels.chunks(4).any(|p| p != &grey.pixels[..4]));
    }

    #[test]
    fn a_picture_that_is_mostly_paper_turns_dark_like_the_page() {
        let mut page = picture(8, 8, 255);
        page.pixels[..8 * 4].fill(120);
        darken(&mut page, &[[0, 0, 8, 8]], 2);
        assert_eq!(&page.pixels[60 * 4..60 * 4 + 3], rgb(palette::SURFACE));
    }

    #[test]
    fn pictures_are_found_in_the_drawn_part() {
        let r = [Rect::new(10., 10., 60., 60.)];
        let whole = pictures(&r, (100., 200.), Rotation::None, (200, 400), None);
        assert_eq!(whole, [[20, 20, 120, 120]]);
        let part = Area {
            x: 100,
            y: 100,
            width: 50,
            height: 50,
        };
        let cut = pictures(&r, (100., 200.), Rotation::None, (200, 400), Some(part));
        assert_eq!(cut, [[0, 0, 20, 20]]);
        let scan = [Rect::new(0., 0., 100., 200.)];
        assert!(pictures(&scan, (100., 200.), Rotation::None, (200, 400), None).is_empty());
        let turned = pictures(&r, (100., 200.), Rotation::Quarter, (400, 200), None);
        assert_eq!(turned, [[280, 20, 380, 120]]);
    }
}
