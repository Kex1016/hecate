//! The blobs background, as one still frame: base ground, overlay halos and highlight-med
//! cores on 6px cells, dithered with a 4x4 Bayer matrix. It is the still the design system asks
//! for under reduced motion: nothing moves, so an idle screen costs nothing. It is drawn as one
//! image with a texel per cell, stretched with nearest-neighbour filtering.

use std::cell::RefCell;
use std::f32::consts::TAU;

use iced::advanced::Layout;
use iced::advanced::Renderer as _;
use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::{Element, Length, Rectangle, Size, mouse};

use crate::draw::Renderer;
use crate::tokens::{BLOB_CELL, palette};

/// The 4x4 Bayer matrix the three tones are dithered with.
const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// A small deterministic generator (SplitMix64): the same seed always draws the same picture.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A float in `0..1`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

#[derive(Clone, Copy, Debug)]
struct Blob {
    x: f32,
    y: f32,
    r: f32,
    vx: f32,
    vy: f32,
}

/// Runs the design system's blob simulation on a `w` by `h` grid of cells for 40 simulated
/// seconds, as `theme/blobs.py` does, and returns where the blobs ended up.
fn simulate(w: f32, h: f32, rng: &mut Rng) -> Vec<Blob> {
    let target = ((w * h / 700.).round() as usize).clamp(6, 60);
    let mut blobs: Vec<Blob> = Vec::with_capacity(target);
    let radius = |rng: &mut Rng| 2. + rng.unit().powi(2) * 7.;
    let make = |x: f32, y: f32, r: f32, angle: f32, rng: &mut Rng| {
        let speed = rng.range(1.5, 6.);
        Blob {
            x,
            y,
            r,
            vx: angle.cos() * speed,
            vy: angle.sin() * speed,
        }
    };
    for _ in 0..target {
        let (x, y) = (rng.range(0., w), rng.range(0., h));
        let r = radius(rng);
        let angle = rng.range(0., TAU);
        blobs.push(make(x, y, r, angle, rng));
    }
    let dt = 0.1;
    for _ in 0..400 {
        for blob in &mut blobs {
            blob.x += blob.vx * dt;
            blob.y += blob.vy * dt;
        }
        // blobs that touch merge, conserving area, up to a radius of 24 cells
        let mut i = 0;
        while i < blobs.len() {
            let mut j = i + 1;
            while j < blobs.len() {
                let (a, c) = (blobs[i], blobs[j]);
                let distance = (a.x - c.x).hypot(a.y - c.y);
                let merged = (a.r * a.r + c.r * c.r).sqrt();
                if distance <= a.r.max(c.r) && merged <= 24. {
                    let (wa, wc) = (a.r * a.r, c.r * c.r);
                    let ww = wa + wc;
                    let mut vx = (a.vx * wa + c.vx * wc) / ww;
                    let mut vy = (a.vy * wa + c.vy * wc) / ww;
                    let mut speed = vx.hypot(vy);
                    if speed < 1e-3 {
                        let angle = rng.range(0., TAU);
                        (vx, vy, speed) = (angle.cos(), angle.sin(), 1.);
                    }
                    if speed < 1.5 {
                        vx *= 1.5 / speed;
                        vy *= 1.5 / speed;
                    }
                    blobs[i] = Blob {
                        x: (a.x * wa + c.x * wc) / ww,
                        y: (a.y * wa + c.y * wc) / ww,
                        r: merged,
                        vx,
                        vy,
                    };
                    blobs.remove(j);
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        blobs.retain(|blob| {
            let margin = 3. * blob.r + 2.;
            !((blob.x < -margin && blob.vx <= 0.)
                || (blob.x > w + margin && blob.vx >= 0.)
                || (blob.y < -margin && blob.vy <= 0.)
                || (blob.y > h + margin && blob.vy >= 0.))
        });
        while (blobs.len() as f32) < target as f32 * 0.85 {
            let r = radius(rng);
            let margin = 3. * r;
            let (x, y) = match rng.next() % 4 {
                0 => (-margin, rng.range(0., h)),
                1 => (w + margin, rng.range(0., h)),
                2 => (rng.range(0., w), -margin),
                _ => (rng.range(0., w), h + margin),
            };
            let angle = (h / 2. - y).atan2(w / 2. - x) + rng.range(-0.6, 0.6);
            blobs.push(make(x, y, r, angle, rng));
        }
    }
    blobs
}

/// The tone of every cell of a `w` by `h` grid: 0 ground (base), 1 halo (overlay), 2 core
/// (highlight-med).
pub fn cells(w: usize, h: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let blobs = simulate(w as f32, h as f32, &mut rng);
    let mut field = vec![0f32; w * h];
    for blob in &blobs {
        let reach = 3. * blob.r;
        let x0 = (blob.x - reach).floor().max(0.) as usize;
        let y0 = (blob.y - reach).floor().max(0.) as usize;
        let x1 = ((blob.x + reach).ceil() as isize).min(w as isize - 1);
        let y1 = ((blob.y + reach).ceil() as isize).min(h as isize - 1);
        if x1 < x0 as isize || y1 < y0 as isize {
            continue;
        }
        for y in y0..=y1 as usize {
            for x in x0..=x1 as usize {
                let (dx, dy) = (x as f32 + 0.5 - blob.x, y as f32 + 0.5 - blob.y);
                field[y * w + x] += blob.r * blob.r / (dx * dx + dy * dy + 0.01);
            }
        }
    }
    field
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let (x, y) = (index % w, index / w);
            let threshold = (f32::from(BAYER[(y % 4) * 4 + x % 4]) + 0.5) / 16.;
            if (value - 0.9) / 0.5 > threshold {
                2
            } else if (value - 0.3) / 0.75 > threshold {
                1
            } else {
                0
            }
        })
        .collect()
}

/// The last picture drawn and what it was drawn for.
type Picture = ((usize, usize, u64), image::Handle);

thread_local! {
    static PICTURE: RefCell<Option<Picture>> = const { RefCell::new(None) };
}

fn picture(w: usize, h: usize, seed: u64) -> image::Handle {
    PICTURE.with(|p| {
        let mut p = p.borrow_mut();
        if let Some((key, handle)) = p.as_ref()
            && *key == (w, h, seed)
        {
            return handle.clone();
        }
        let tones = cells(w, h, seed);
        let rgba = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255];
        let colors = [
            rgba(palette::BASE),
            rgba(palette::OVERLAY),
            rgba(palette::HIGHLIGHT_MED),
        ];
        let px: Vec<u8> = tones.iter().flat_map(|t| colors[*t as usize]).collect();
        let handle = image::Handle::from_rgba(w as u32, h as u32, px);
        *p = Some(((w, h, seed), handle.clone()));
        handle
    })
}

/// Blobs: the haiiro background. It fills what it is given; put it under everything in a
/// stack. The same seed and size always give the same picture.
pub struct Blobs {
    seed: u64,
}

/// The default blobs picture.
pub fn blobs() -> Blobs {
    Blobs { seed: 7 }
}

impl Blobs {
    /// Another picture.
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }
}

impl<M> Widget<M, iced::Theme, Renderer> for Blobs {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fill, Size::ZERO))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        // a layer is not cut to the list around it
        let Some(clip) = b.intersection(viewport) else {
            return;
        };
        let w = (b.width / BLOB_CELL).ceil().max(1.) as usize;
        let h = (b.height / BLOB_CELL).ceil().max(1.) as usize;
        let drawn = Rectangle {
            x: b.x.round(),
            y: b.y.round(),
            width: w as f32 * BLOB_CELL,
            height: h as f32 * BLOB_CELL,
        };
        renderer.with_layer(clip, |r| {
            r.draw_image(
                image::Image {
                    filter_method: image::FilterMethod::Nearest,
                    snap: true,
                    ..image::Image::new(picture(w, h, self.seed))
                },
                drawn,
                drawn,
            )
        });
    }
}

impl<'a, M: 'a> From<Blobs> for Element<'a, M> {
    fn from(b: Blobs) -> Self {
        Element::new(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_picture() {
        assert_eq!(cells(40, 30, 7), cells(40, 30, 7));
        assert_ne!(cells(40, 30, 7), cells(40, 30, 8));
        assert!(cells(80, 60, 7).contains(&2));
    }
}
