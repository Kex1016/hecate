//! Rectangles on one output, in logical pixels from its top left, and the QML shell's
//! `RegionFunctions` filters.

use haiiro_iced::iced::Point;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// The rectangle two corners span.
    pub fn spanning(a: Point, b: Point) -> Rect {
        Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
    }

    /// Edges included, as the QML `find`.
    pub fn contains(&self, p: Point) -> bool {
        self.x <= p.x && p.x <= self.x + self.w && self.y <= p.y && p.y <= self.y + self.h
    }

    pub fn area(&self) -> f32 {
        self.w * self.h
    }

    pub fn grow(&self, by: f32) -> Rect {
        Rect::new(self.x - by, self.y - by, self.w + 2. * by, self.h + 2. * by)
    }

    /// `snip`'s clamp to the screen.
    pub fn clamp_to(&self, width: f32, height: f32) -> Rect {
        let x = self.x.min(width - self.w).max(0.);
        let y = self.y.min(height - self.h).max(0.);
        let w = self.w.min(width - x).max(0.);
        let h = self.h.min(height - y).max(0.);
        Rect::new(x, y, w, h)
    }

    pub fn scaled(&self, s: f32) -> Rect {
        Rect::new(self.x * s, self.y * s, self.w * s, self.h * s)
    }

    /// `w`x`h`+`x`+`y`, rounded, for magick's `-crop`.
    pub fn crop(&self) -> String {
        format!(
            "{}x{}+{}+{}",
            self.w.round(),
            self.h.round(),
            self.x.round(),
            self.y.round()
        )
    }
}

/// `intersectionOverUnion`.
pub fn iou(a: &Rect, b: &Rect) -> f32 {
    let ix = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let iy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    let inter = ix.max(0.) * iy.max(0.);
    let union = a.area() + b.area() - inter;
    if union > 0. { inter / union } else { 0. }
}

/// `filterWindowRegionsByLayers`: windows that no layer overlaps.
pub fn windows_clear_of(windows: Vec<Rect>, layers: &[Rect]) -> Vec<Rect> {
    windows
        .into_iter()
        .filter(|w| layers.iter().all(|l| iou(w, l) <= 0.))
        .collect()
}

/// `filterImageRegions`: content regions that are not mostly a window, and of overlapping
/// ones the smaller.
pub fn content_regions(regions: Vec<Rect>, windows: &[Rect]) -> Vec<Rect> {
    let regions: Vec<Rect> = regions
        .into_iter()
        .filter(|r| windows.iter().all(|w| iou(r, w) <= 0.1))
        .collect();
    let mut removed = vec![false; regions.len()];
    for i in 0..regions.len() {
        if removed[i] {
            continue;
        }
        for j in i + 1..regions.len() {
            if removed[j] {
                continue;
            }
            if iou(&regions[i], &regions[j]) > 0. {
                if regions[i].area() <= regions[j].area() {
                    removed[j] = true;
                } else {
                    removed[i] = true;
                }
            }
        }
    }
    regions
        .into_iter()
        .zip(removed)
        .filter(|(_, r)| !r)
        .map(|(r, _)| r)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iou_and_filters() {
        let a = Rect::new(0., 0., 10., 10.);
        let b = Rect::new(5., 0., 10., 10.);
        assert!((iou(&a, &b) - 50. / 150.).abs() < 1e-6);
        assert_eq!(iou(&a, &Rect::new(20., 20., 5., 5.)), 0.);
        let small = Rect::new(1., 1., 2., 2.);
        assert_eq!(content_regions(vec![a, small], &[]), vec![small]);
        assert_eq!(content_regions(vec![small], &[a]), vec![small]);
        assert_eq!(content_regions(vec![a], &[b]), vec![]);
        assert_eq!(
            windows_clear_of(vec![a, Rect::new(30., 30., 5., 5.)], &[b]).len(),
            1
        );
    }

    #[test]
    fn clamps_and_crops() {
        let r = Rect::new(-5., 1070., 100., 20.).clamp_to(1920., 1080.);
        assert_eq!(r, Rect::new(0., 1060., 100., 20.));
        assert_eq!(Rect::new(1.4, 2.6, 10., 20.).scaled(2.).crop(), "20x40+3+5");
        assert_eq!(
            Rect::spanning(Point::new(10., 5.), Point::new(2., 8.)),
            Rect::new(2., 5., 8., 3.)
        );
    }
}
