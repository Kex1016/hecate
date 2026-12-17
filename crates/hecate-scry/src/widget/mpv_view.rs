//! Zoom, pan, rotation and flips for what mpv draws, as mpv's own properties (`video-zoom`,
//! `video-pan-x/y`, `video-rotate`, `video-unscaled`), so the keys and the mouse do the same on
//! both paths. The still path keeps its own [`hecate_preview::widget::View`].
//!
//! mpv fits the video to the view by itself; `video-zoom` is a power of two on top of that fit,
//! and `video-pan-x/y` move the picture by fractions of its shown size.

use haiiro_iced::iced::{Size, Vector};

use hecate_preview::widget::{MAX_SCALE, MIN_SCALE};

const STEP: f64 = 1.25;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MpvView {
    /// log2 of the scale over mpv's fit (0: fit).
    pub zoom: f64,
    /// Fractions of the shown picture's size.
    pub pan: (f64, f64),
    /// Clockwise quarter turns, 0 to 3.
    pub turns: u8,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// How mpv fits a picture of `video` pixels (before rotation) into `bounds` (logical pixels),
/// turned `turns` quarter turns: the scale. `enlarge` is mpv's default; images are never
/// enlarged (`video-unscaled=downscale-big`), as on the still path.
pub fn fit_scale(video: Size, bounds: Size, turns: u8, enlarge: bool) -> f32 {
    if video.width <= 0.0 || video.height <= 0.0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return 1.0;
    }
    let (w, h) = if turns % 2 == 1 {
        (video.height, video.width)
    } else {
        (video.width, video.height)
    };
    let s = (bounds.width / w).min(bounds.height / h);
    if enlarge { s } else { s.min(1.0) }
}

impl MpvView {
    pub fn fit(&mut self) {
        self.zoom = 0.0;
        self.pan = (0.0, 0.0);
    }

    /// The scale in effect, in logical pixels per video pixel.
    pub fn scale(&self, video: Size, bounds: Size, enlarge: bool) -> f32 {
        fit_scale(video, bounds, self.turns, enlarge) * 2f32.powf(self.zoom as f32)
    }

    /// The picture's shown size (turned), logical pixels.
    pub fn shown(&self, video: Size, bounds: Size, enlarge: bool) -> Size {
        let s = self.scale(video, bounds, enlarge);
        let (w, h) = if self.turns % 2 == 1 {
            (video.height, video.width)
        } else {
            (video.width, video.height)
        };
        Size::new(w * s, h * s)
    }

    /// One video pixel per logical pixel.
    pub fn actual_size(&mut self, video: Size, bounds: Size, enlarge: bool) {
        let fit = fit_scale(video, bounds, self.turns, enlarge) as f64;
        self.zoom = (1.0 / fit).log2();
        self.pan = (0.0, 0.0);
    }

    pub fn toggle_fit(&mut self, video: Size, bounds: Size, enlarge: bool) {
        if self.zoom == 0.0 && self.pan == (0.0, 0.0) {
            self.actual_size(video, bounds, enlarge)
        } else {
            self.fit()
        }
    }

    /// Zoom by `factor` keeping the point `at` (from the view's centre, logical pixels) still.
    pub fn zoom_about(&mut self, factor: f64, at: Vector, video: Size, bounds: Size, enlarge: bool) {
        let fit = fit_scale(video, bounds, self.turns, enlarge) as f64;
        let old = 2f64.powf(self.zoom) * fit;
        let new = (old * factor).clamp(MIN_SCALE as f64, MAX_SCALE as f64);
        let shown_old = self.shown(video, bounds, enlarge);
        self.zoom = (new / fit).log2();
        let shown_new = self.shown(video, bounds, enlarge);
        // The point under `at` is `at - pan * shown` from the picture's centre; keep it under
        // `at` at the new size.
        let axis = |at: f32, pan: f64, old: f32, new: f32| -> f64 {
            if old <= 0.0 || new <= 0.0 {
                return pan;
            }
            let u = (at as f64 - pan * old as f64) / old as f64;
            at as f64 / new as f64 - u
        };
        self.pan = (
            axis(at.x, self.pan.0, shown_old.width, shown_new.width),
            axis(at.y, self.pan.1, shown_old.height, shown_new.height),
        );
    }

    pub fn zoom_in(&mut self, video: Size, bounds: Size, enlarge: bool) {
        self.zoom_about(STEP, Vector::ZERO, video, bounds, enlarge);
    }

    pub fn zoom_out(&mut self, video: Size, bounds: Size, enlarge: bool) {
        self.zoom_about(1.0 / STEP, Vector::ZERO, video, bounds, enlarge);
    }

    /// Move the picture by `by` logical pixels, kept on screen like the still path: no pan along
    /// an axis that fits.
    pub fn pan_by(&mut self, by: Vector, video: Size, bounds: Size, enlarge: bool) {
        let shown = self.shown(video, bounds, enlarge);
        let axis = |pan: f64, by: f32, shown: f32, room: f32| -> f64 {
            if shown <= room || shown <= 0.0 {
                return 0.0;
            }
            let max = ((shown - room) / 2.0 / shown) as f64;
            (pan + by as f64 / shown as f64).clamp(-max, max)
        };
        self.pan = (
            axis(self.pan.0, by.x, shown.width, bounds.width),
            axis(self.pan.1, by.y, shown.height, bounds.height),
        );
    }

    pub fn rotate_cw(&mut self) {
        self.turns = (self.turns + 1) % 4;
        self.pan = (0.0, 0.0);
    }

    pub fn rotate_ccw(&mut self) {
        self.turns = (self.turns + 3) % 4;
        self.pan = (0.0, 0.0);
    }

    /// The degrees mpv's `video-rotate` takes.
    pub fn degrees(&self) -> i64 {
        self.turns as i64 * 90
    }

    /// mpv's `vf` for the flips: empty, `hflip`, `vflip` or both.
    pub fn filters(&self) -> String {
        match (self.flip_h, self.flip_v) {
            (false, false) => String::new(),
            (true, false) => "hflip".into(),
            (false, true) => "vflip".into(),
            (true, true) => "hflip,vflip".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: Size = Size::new(1920.0, 1080.0);
    const BOX: Size = Size::new(960.0, 540.0);

    #[test]
    fn fit_and_one_to_one() {
        assert_eq!(fit_scale(VIDEO, BOX, 0, true), 0.5);
        // A small image is not enlarged, a small video is.
        assert_eq!(fit_scale(Size::new(100.0, 50.0), BOX, 0, false), 1.0);
        assert_eq!(fit_scale(Size::new(480.0, 270.0), BOX, 0, true), 2.0);
        // On its side a 16:9 picture fits by height.
        assert_eq!(fit_scale(VIDEO, BOX, 1, true), 540.0 / 1920.0);
        let mut v = MpvView::default();
        v.actual_size(VIDEO, BOX, true);
        assert_eq!(v.zoom, 1.0);
        assert_eq!(v.scale(VIDEO, BOX, true), 1.0);
        v.toggle_fit(VIDEO, BOX, true);
        assert_eq!(v, MpvView::default());
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let mut v = MpvView::default();
        v.actual_size(VIDEO, BOX, true);
        // The pixel 100 px right of the centre is 100 video pixels right of the picture's
        // centre at 1:1; at 2:1 it must still be under the cursor.
        let at = Vector::new(100.0, -40.0);
        v.zoom_about(2.0, at, VIDEO, BOX, true);
        assert!((v.scale(VIDEO, BOX, true) - 2.0).abs() < 1e-6);
        let shown = v.shown(VIDEO, BOX, true);
        // Picture centre on screen = pan * shown; the cursor's point is 200 px right of it.
        let cx = v.pan.0 * shown.width as f64;
        let cy = v.pan.1 * shown.height as f64;
        assert!((100.0 - cx - 200.0).abs() < 1e-3, "{cx}");
        assert!((-40.0 - cy + 80.0).abs() < 1e-3, "{cy}");
        v.zoom_about(1e9, Vector::ZERO, VIDEO, BOX, true);
        assert!((v.scale(VIDEO, BOX, true) - MAX_SCALE).abs() < 1e-3);
    }

    #[test]
    fn pan_is_clamped_and_needs_room() {
        let mut v = MpvView::default();
        v.pan_by(Vector::new(50.0, 50.0), VIDEO, BOX, true);
        assert_eq!(v.pan, (0.0, 0.0));
        v.actual_size(VIDEO, BOX, true);
        v.pan_by(Vector::new(96.0, 1e6), VIDEO, BOX, true);
        assert!((v.pan.0 - 0.05).abs() < 1e-9);
        // 540 px of slack down at most: 270 / 1080 of the picture.
        assert!((v.pan.1 - 0.25).abs() < 1e-9);
    }

    #[test]
    fn rotation_and_flips_as_mpv_takes_them() {
        let mut v = MpvView::default();
        v.rotate_ccw();
        assert_eq!(v.degrees(), 270);
        v.rotate_cw();
        v.rotate_cw();
        assert_eq!(v.degrees(), 90);
        assert_eq!(v.filters(), "");
        v.flip_h = true;
        v.flip_v = true;
        assert_eq!(v.filters(), "hflip,vflip");
    }
}
