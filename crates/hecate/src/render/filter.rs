//! Colour filters: a matrix on the colours as they are sent to the screen.
//!
//! The three for colour blindness work out what the eye would miss (the difference between the
//! colour and how it is seen) and add that to the channels it does see, the usual daltonising.

use crate::config::Color;
use crate::config::accessibility::{ColorFilter, FilterKind};

type Matrix = [[f64; 3]; 3];

const SAME: Matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
const GREY: [f64; 3] = [0.299, 0.587, 0.114];

/// `out = matrix * colour + offset`, on red, green and blue from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Filter {
    /// Row by row.
    pub matrix: Matrix,
    pub offset: f64,
}

/// `sim` is how the eye sees a colour, `shift` where what it misses goes.
fn correction(sim: Matrix, shift: Matrix) -> Matrix {
    let mut out = SAME;
    for (row, out) in out.iter_mut().enumerate() {
        for (col, v) in out.iter_mut().enumerate() {
            for k in 0..3 {
                *v += shift[row][k] * (SAME[k][col] - sim[k][col]);
            }
        }
    }
    out
}

impl Filter {
    /// None when the colours stay as they are.
    pub fn new(config: &ColorFilter) -> Option<Filter> {
        const RED_GREEN: Matrix = [[0., 0., 0.], [0.7, 1., 0.], [0.7, 0., 1.]];
        const BLUE: Matrix = [[1., 0., 0.7], [0., 1., 0.7], [0., 0., 0.]];
        let (matrix, offset) = match config.kind {
            FilterKind::None => return None,
            FilterKind::Protanopia => {
                let sim = [[0.567, 0.433, 0.], [0.558, 0.442, 0.], [0., 0.242, 0.758]];
                (correction(sim, RED_GREEN), 0.)
            }
            FilterKind::Deuteranopia => {
                let sim = [[0.625, 0.375, 0.], [0.7, 0.3, 0.], [0., 0.3, 0.7]];
                (correction(sim, RED_GREEN), 0.)
            }
            FilterKind::Tritanopia => {
                let sim = [[0.95, 0.05, 0.], [0., 0.433, 0.567], [0., 0.475, 0.525]];
                (correction(sim, BLUE), 0.)
            }
            FilterKind::Grey => ([GREY; 3], 0.),
            FilterKind::Inverted => ([[-1., 0., 0.], [0., -1., 0.], [0., 0., -1.]], 1.),
        };
        let strength = if config.strength.is_finite() {
            config.strength.clamp(0., 1.)
        } else {
            1.
        };
        if strength == 0. {
            return None;
        }
        let mut blended = SAME;
        for (row, out) in blended.iter_mut().enumerate() {
            for (col, v) in out.iter_mut().enumerate() {
                *v += strength * (matrix[row][col] - *v);
            }
        }
        Some(Filter {
            matrix: blended,
            offset: strength * offset,
        })
    }

    pub fn apply(&self, c: Color) -> Color {
        let from = [c.r as f64, c.g as f64, c.b as f64];
        let to = |row: usize| {
            let sum: f64 = (0..3).map(|k| self.matrix[row][k] * from[k]).sum();
            (sum + self.offset).clamp(0., 1.) as f32
        };
        Color {
            r: to(0),
            g: to(1),
            b: to(2),
            a: c.a,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(kind: FilterKind, strength: f64) -> Option<Filter> {
        Filter::new(&ColorFilter { kind, strength })
    }

    const KINDS: [FilterKind; 5] = [
        FilterKind::Protanopia,
        FilterKind::Deuteranopia,
        FilterKind::Tritanopia,
        FilterKind::Grey,
        FilterKind::Inverted,
    ];

    #[test]
    fn nothing_to_do_is_no_filter() {
        assert_eq!(filter(FilterKind::None, 1.), None);
        for kind in KINDS {
            assert_eq!(filter(kind, 0.), None, "{kind:?}");
        }
    }

    /// Greys are what every eye sees alike: text stays as readable as it was.
    #[test]
    fn a_filter_for_colour_blindness_keeps_greys() {
        let grey = Color::rgb(120, 120, 120);
        for kind in &KINDS[..4] {
            let out = filter(*kind, 1.).unwrap().apply(grey);
            for v in [out.r, out.g, out.b] {
                assert!((v - grey.r).abs() < 0.01, "{kind:?}: {out:?}");
            }
        }
    }

    #[test]
    fn half_strength_is_half_way() {
        let c = Color::rgb(200, 40, 90);
        for kind in KINDS {
            let full = filter(kind, 1.).unwrap();
            let half = filter(kind, 0.5).unwrap();
            let ends = full.matrix.iter().flatten().zip(SAME.iter().flatten());
            for (v, (full, same)) in half.matrix.iter().flatten().zip(ends) {
                assert!((v - (full + same) / 2.).abs() < 1e-9, "{kind:?}");
            }
        }
        let half = filter(FilterKind::Inverted, 0.5).unwrap().apply(c);
        assert!((half.r - 0.5).abs() < 0.01 && (half.g - 0.5).abs() < 0.01);
    }

    #[test]
    fn inverted_and_grey_are_what_they_say() {
        let c = Color::rgb(255, 0, 0);
        assert_eq!(
            filter(FilterKind::Inverted, 1.).unwrap().apply(c),
            Color::rgb(0, 255, 255)
        );
        let grey = filter(FilterKind::Grey, 1.).unwrap().apply(c);
        assert!((grey.r - 0.299).abs() < 1e-6 && grey.r == grey.g && grey.g == grey.b);
    }

    /// Red and green that look alike to an eye that misses one of them come out apart in blue.
    #[test]
    fn a_red_green_filter_tells_red_from_green() {
        for kind in [FilterKind::Protanopia, FilterKind::Deuteranopia] {
            let f = filter(kind, 1.).unwrap();
            let red = f.apply(Color::rgb(200, 60, 60));
            let green = f.apply(Color::rgb(60, 200, 60));
            assert!(red.b - green.b > 0.2, "{kind:?}: {red:?} {green:?}");
        }
    }
}
