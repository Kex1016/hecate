//! InputCapture pointer barriers: which ones the portal may set, and when the pointer crosses
//! one. Pure geometry over the outputs' logical rectangles (the portal's "zones").
//!
//! The portal's rule (`org.freedesktop.portal.InputCapture.SetPointerBarriers`): a barrier sits
//! on the top (horizontal) or left (vertical) edge of its pixels and spans them inclusively, so
//! `x1=0..x2=1` is two pixels wide. It must lie on the outer boundary of the union of the zones
//! and inside one zone. With two 1920x1080 outputs side by side, the left screen's left edge is
//! `x=0, y=0..1079` and the right screen's right edge `x=3840, y=0..1079`.

use hecate_ipc::Barrier;

/// An output's logical rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zone {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Zone {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

fn inside_any(zones: &[Zone], x: i32, y: i32) -> bool {
    zones.iter().any(|z| z.contains(x, y))
}

/// Whether the portal may set `b` against `zones`: horizontal or vertical, in one zone, on
/// that zone's edge, with nothing on the far side of it along its whole length.
pub fn valid(b: &Barrier, zones: &[Zone]) -> bool {
    let lo = |a: i32, b: i32| (a.min(b), a.max(b));
    if b.id == 0 {
        return false;
    }
    if b.x1 == b.x2 {
        // vertical: on a zone's left edge (x) or right edge (x + w), the pixels to its right or
        // left inside the zone, and no zone on the other side
        let x = b.x1;
        let (y1, y2) = lo(b.y1, b.y2);
        zones.iter().any(|z| {
            let span = y1 >= z.y && y2 < z.y + z.h;
            let left = x == z.x && (y1..=y2).all(|y| !inside_any(zones, x - 1, y));
            let right = x == z.x + z.w && (y1..=y2).all(|y| !inside_any(zones, x, y));
            span && (left || right)
        })
    } else if b.y1 == b.y2 {
        let y = b.y1;
        let (x1, x2) = lo(b.x1, b.x2);
        zones.iter().any(|z| {
            let span = x1 >= z.x && x2 < z.x + z.w;
            let top = y == z.y && (x1..=x2).all(|x| !inside_any(zones, x, y - 1));
            let bottom = y == z.y + z.h && (x1..=x2).all(|x| !inside_any(zones, x, y));
            span && (top || bottom)
        })
    } else {
        false
    }
}

/// The barrier the pointer crosses moving from `from` to `to` (`to` not yet clamped to the
/// outputs), and where. A vertical barrier at `x` is crossed when the move goes from one side
/// of `x` to the other, at a height inside its span; the same for horizontal ones.
pub fn crossed(barriers: &[Barrier], from: (f64, f64), to: (f64, f64)) -> Option<(u32, (f64, f64))> {
    let (fx, fy) = from;
    let (tx, ty) = to;
    for b in barriers {
        if b.x1 == b.x2 {
            let x = b.x1 as f64;
            let over = (fx >= x && tx < x) || (fx < x && tx >= x);
            if !over || tx == fx {
                continue;
            }
            let t = (x - fx) / (tx - fx);
            let y = fy + (ty - fy) * t;
            let (y1, y2) = (b.y1.min(b.y2) as f64, b.y1.max(b.y2) as f64 + 1.);
            if y >= y1 && y < y2 {
                return Some((b.id, (x, y)));
            }
        } else if b.y1 == b.y2 {
            let y = b.y1 as f64;
            let over = (fy >= y && ty < y) || (fy < y && ty >= y);
            if !over || ty == fy {
                continue;
            }
            let t = (y - fy) / (ty - fy);
            let x = fx + (tx - fx) * t;
            let (x1, x2) = (b.x1.min(b.x2) as f64, b.x1.max(b.x2) as f64 + 1.);
            if x >= x1 && x < x2 {
                return Some((b.id, (x, y)));
            }
        }
    }
    None
}

/// A barrier's place in words for logs: `left edge x=0, y 0..1079`.
pub fn describe(b: &Barrier) -> String {
    if b.x1 == b.x2 {
        format!("x={} y {}..{}", b.x1, b.y1.min(b.y2), b.y1.max(b.y2))
    } else {
        format!("y={} x {}..{}", b.y1, b.x1.min(b.x2), b.x1.max(b.x2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(id: u32, x1: i32, y1: i32, x2: i32, y2: i32) -> Barrier {
        Barrier { id, x1, y1, x2, y2 }
    }

    /// The spec's example: two 1920x1080 outputs side by side.
    fn two() -> Vec<Zone> {
        vec![
            Zone {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            Zone {
                x: 1920,
                y: 0,
                w: 1920,
                h: 1080,
            },
        ]
    }

    #[test]
    fn the_specs_examples_are_valid() {
        let z = two();
        for b in [
            bar(1, 0, 0, 1919, 0),
            bar(2, 0, 1080, 1919, 1080),
            bar(3, 1920, 0, 3839, 0),
            bar(4, 1920, 1080, 3839, 1080),
            bar(5, 0, 0, 0, 1079),
            bar(6, 3840, 0, 3840, 1079),
            // part of an edge, and given backwards
            bar(7, 0, 500, 0, 100),
        ] {
            assert!(valid(&b, &z), "{b:?}");
        }
    }

    #[test]
    fn inner_diagonal_spanning_and_zero_id_barriers_are_refused() {
        let z = two();
        for b in [
            // the edge between the two outputs
            bar(1, 1920, 0, 1920, 1079),
            // diagonal
            bar(2, 0, 0, 10, 10),
            // across both outputs
            bar(3, 0, 0, 3839, 0),
            // past the bottom of the output
            bar(4, 0, 0, 0, 1080),
            // not on an edge
            bar(5, 100, 0, 100, 1079),
            // barrier ids are non-zero
            bar(0, 0, 0, 0, 1079),
        ] {
            assert!(!valid(&b, &z), "{b:?}");
        }
    }

    #[test]
    fn an_edge_half_covered_by_a_neighbour_is_only_free_where_nothing_is() {
        // a short output to the right of a tall one: the tall one's right edge is outer
        // below the short one only
        let z = vec![
            Zone {
                x: 0,
                y: 0,
                w: 1000,
                h: 1000,
            },
            Zone {
                x: 1000,
                y: 0,
                w: 800,
                h: 600,
            },
        ];
        assert!(!valid(&bar(1, 1000, 0, 1000, 999), &z));
        assert!(valid(&bar(1, 1000, 600, 1000, 999), &z));
        assert!(!valid(&bar(1, 1000, 599, 1000, 999), &z));
    }

    #[test]
    fn crossing_a_left_or_right_edge() {
        let bs = [bar(5, 0, 0, 0, 1079), bar(6, 3840, 0, 3840, 1079)];
        // pointer clamped at x=0 pushes further left
        assert_eq!(crossed(&bs, (0., 500.), (-4., 500.)), Some((5, (0., 500.))));
        // right edge: the pointer can't be further right than 3839
        assert_eq!(crossed(&bs, (3839., 10.), (3841., 12.)), Some((6, (3840., 11.))));
        // moving inside the outputs crosses nothing
        assert_eq!(crossed(&bs, (10., 10.), (3., 10.)), None);
        // outside the barrier's span
        let short = [bar(7, 0, 100, 0, 200)];
        assert_eq!(crossed(&short, (0., 50.), (-3., 50.)), None);
        assert_eq!(crossed(&short, (0., 200.5), (-3., 200.5)), Some((7, (0., 200.5))));
        assert_eq!(crossed(&short, (0., 201.), (-3., 201.)), None);
    }

    #[test]
    fn crossing_a_top_or_bottom_edge() {
        let bs = [bar(1, 0, 0, 1919, 0), bar(2, 0, 1080, 1919, 1080)];
        assert_eq!(crossed(&bs, (10., 0.), (10., -1.)), Some((1, (10., 0.))));
        assert_eq!(crossed(&bs, (10., 1079.), (10., 1081.)).map(|c| c.0), Some(2));
        assert_eq!(crossed(&bs, (10., 5.), (11., 6.)), None);
    }
}
