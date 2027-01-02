//! Lines, blocks and dots that have to meet between cells. They are bits like every glyph here, so they
//! meet at each size, and they are there without a font. Cantrip has the lines and blocks too, for what is
//! drawn outside a terminal, and there they have to be these, bit for bit, in all four cuts.

/// The rows of a cell; the topmost bit is the leftmost pixel.
pub(super) type Bits = [u8; 16];

/// The arms of U+2500 to U+257F: left, right, up, down. 1 is light, 2 heavy, 3 double. The dashed ones,
/// the round corners and the diagonals are further down.
#[rustfmt::skip]
const ARMS: [u16; 128] = [
    0x1100, 0x2200, 0x0011, 0x0022, 0x1100, 0x2200, 0x0011, 0x0022,
    0x1100, 0x2200, 0x0011, 0x0022, 0x0101, 0x0201, 0x0102, 0x0202,
    0x1001, 0x2001, 0x1002, 0x2002, 0x0110, 0x0210, 0x0120, 0x0220,
    0x1010, 0x2010, 0x1020, 0x2020, 0x0111, 0x0211, 0x0121, 0x0112,
    0x0122, 0x0221, 0x0212, 0x0222, 0x1011, 0x2011, 0x1021, 0x1012,
    0x1022, 0x2021, 0x2012, 0x2022, 0x1101, 0x2101, 0x1201, 0x2201,
    0x1102, 0x2102, 0x1202, 0x2202, 0x1110, 0x2110, 0x1210, 0x2210,
    0x1120, 0x2120, 0x1220, 0x2220, 0x1111, 0x2111, 0x1211, 0x2211,
    0x1121, 0x1112, 0x1122, 0x2121, 0x1221, 0x2112, 0x1212, 0x2221,
    0x2212, 0x2122, 0x1222, 0x2222, 0x1100, 0x2200, 0x0011, 0x0022,
    0x3300, 0x0033, 0x0301, 0x0103, 0x0303, 0x3001, 0x1003, 0x3003,
    0x0310, 0x0130, 0x0330, 0x3010, 0x1030, 0x3030, 0x0311, 0x0133,
    0x0333, 0x3011, 0x1033, 0x3033, 0x3301, 0x1103, 0x3303, 0x3310,
    0x1130, 0x3330, 0x3311, 0x1133, 0x3333, 0x0101, 0x1001, 0x1010,
    0x0110, 0x0000, 0x0000, 0x0000, 0x1000, 0x0010, 0x0100, 0x0001,
    0x2000, 0x0020, 0x0200, 0x0002, 0x1200, 0x0012, 0x2100, 0x0021,
];

/// What Seance draws by itself, if this is one of those.
pub(super) fn draw(c: char) -> Option<Bits> {
    let n = u32::from(c);
    Some(match n {
        0x2500..=0x257f => lines(n - 0x2500),
        0x2580..=0x259f => blocks(n - 0x2580),
        0x2800..=0x28ff => braille(n - 0x2800),
        0xe0b0..=0xe0b3 => arrow(n - 0xe0b0),
        0x1fb00..=0x1fb3b => sextant(n - 0x1fb00),
        _ => return None,
    })
}

/// The pixels from column `from` up to `to`.
fn span(from: usize, to: usize) -> u8 {
    (from..to).fold(0, |bits, x| bits | 0x80 >> x)
}

fn lines(n: u32) -> Bits {
    let mut out = [0u8; 16];
    match n {
        0x6d..=0x70 => {
            // round corners: the line's way, cut across the corner by a pixel
            let arms = ARMS[n as usize];
            let (right, down) = (arms & 0x0f00 != 0, arms & 0x000f != 0);
            out[7] = if right { span(5, 8) } else { span(0, 3) };
            let bend = if right { span(3, 6) } else { span(2, 5) };
            for (y, row) in out.iter_mut().enumerate() {
                if y == if down { 8 } else { 6 } {
                    *row = bend;
                } else if (down && y > 8) || (!down && y < 6) {
                    *row = span(3, 5);
                }
            }
            return out;
        }
        0x71..=0x73 => {
            for (y, row) in out.iter_mut().enumerate() {
                let x = y / 2;
                if n != 0x71 {
                    *row |= 0x80 >> x;
                }
                if n != 0x72 {
                    *row |= 1 << x;
                }
            }
            return out;
        }
        _ => {}
    }
    let arms = ARMS[n as usize];
    let [left, right, up, down] = [arms >> 12 & 15, arms >> 8 & 15, arms >> 4 & 15, arms & 15];
    // where a line of this weight is across its way
    let cols = |w: u16| if w == 2 { (2, 6) } else { (3, 5) };
    let rows = |w: u16| if w == 2 { (6, 9) } else { (7, 8) };
    let mut fill = |ys: std::ops::Range<usize>, xs: (usize, usize), on: bool| {
        for row in &mut out[ys] {
            if on {
                *row |= span(xs.0, xs.1);
            } else {
                *row &= !span(xs.0, xs.1);
            }
        }
    };

    // Double lines first: a broad band to the far side of the middle, with a channel cut out.
    let double_v = up == 3 || down == 3;
    let double_h = left == 3 || right == 3;
    let pick = |double: bool, yes: usize, no: usize| if double { yes } else { no };
    let band = (
        (0, pick(double_v, 7, 5)),
        (pick(double_v, 2, 3), 8),
        0..8,
        pick(double_h, 5, 7)..16,
    );
    // It stops at a single line it ends on, and runs on where it goes through.
    let (through_h, through_v) = (left == 3 && right == 3, up == 3 && down == 3);
    let channel = (
        (0, pick(double_v || through_h, 5, 3)),
        (pick(double_v || through_h, 4, 5), 8),
        0..pick(through_v, 8, 7),
        pick(double_h, 6, 8)..16,
    );
    for (on, (to_left, to_right, above, below)) in [(true, band), (false, channel)] {
        let (ys, xs) = if on { (5..8, (2, 7)) } else { (6..7, (4, 5)) };
        if left == 3 {
            fill(ys.clone(), to_left, on);
        }
        if right == 3 {
            fill(ys, to_right, on);
        }
        if up == 3 {
            fill(above, xs, on);
        }
        if down == 3 {
            fill(below, xs, on);
        }
    }

    let v = cols(up.max(down));
    let h = rows(left.max(right));
    // A single line ends at the near side of a double one that passes by, else at its far side.
    let single = |w: u16| w == 1 || w == 2;
    if single(left) {
        let to = if up == 3 && down == 3 && right == 0 {
            3
        } else if double_v {
            7
        } else if up + down > 0 {
            v.1
        } else {
            4
        };
        fill(rows(left).0..rows(left).1, (0, to), true);
    }
    if single(right) {
        let from = if up == 3 && down == 3 && left == 0 {
            5
        } else if double_v {
            2
        } else if up + down > 0 {
            v.0
        } else {
            4
        };
        fill(rows(right).0..rows(right).1, (from, 8), true);
    }
    if single(up) {
        let to = if left == 3 && right == 3 && down == 0 {
            6
        } else if double_h {
            8
        } else {
            h.1
        };
        fill(0..to, cols(up), true);
    }
    if single(down) {
        let from = if left == 3 && right == 3 && up == 0 {
            7
        } else if double_h {
            5
        } else {
            h.0
        };
        fill(from..16, cols(down), true);
    }

    let (across, along): (u8, fn(usize) -> bool) = match n {
        0x04..=0x07 => (0b1101_1010, |y| y % 5 < 3),
        0x08..=0x0b => (0b1010_1010, |y| y % 4 < 2),
        0x4c..=0x4f => (0b1110_1110, |y| y % 8 < 6),
        _ => return out,
    };
    for (y, row) in out.iter_mut().enumerate() {
        if left > 0 {
            *row &= across;
        } else if !along(y) {
            *row = 0;
        }
    }
    out
}

fn blocks(n: u32) -> Bits {
    const UPPER_LEFT: u32 = 1;
    const UPPER_RIGHT: u32 = 2;
    const LOWER_LEFT: u32 = 4;
    const LOWER_RIGHT: u32 = 8;
    let rows = |from: usize, to: usize, bits: u8| {
        std::array::from_fn(|y| if (from..to).contains(&y) { bits } else { 0 })
    };
    let quarters = |which: u32| {
        std::array::from_fn(|y| {
            let (left, right) = if y < 8 {
                (UPPER_LEFT, UPPER_RIGHT)
            } else {
                (LOWER_LEFT, LOWER_RIGHT)
            };
            let half = |bit, bits| if which & bit != 0 { bits } else { 0 };
            half(left, 0xf0) | half(right, 0x0f)
        })
    };
    let every_other = |a: u8, b: u8| std::array::from_fn(|y| if y % 2 == 0 { a } else { b });
    match n {
        0x00 => rows(0, 8, 0xff),
        0x01..=0x08 => rows(16 - 2 * n as usize, 16, 0xff),
        0x09..=0x0f => rows(0, 16, span(0, 16 - n as usize)),
        0x10 => rows(0, 16, 0x0f),
        0x11 => every_other(0x11, 0x44),
        0x12 => every_other(0x55, 0xaa),
        0x13 => every_other(0xdd, 0x77),
        0x14 => rows(0, 2, 0xff),
        0x15 => rows(0, 16, 0x01),
        0x16 => quarters(LOWER_LEFT),
        0x17 => quarters(LOWER_RIGHT),
        0x18 => quarters(UPPER_LEFT),
        0x19 => quarters(UPPER_LEFT | LOWER_LEFT | LOWER_RIGHT),
        0x1a => quarters(UPPER_LEFT | LOWER_RIGHT),
        0x1b => quarters(UPPER_LEFT | UPPER_RIGHT | LOWER_LEFT),
        0x1c => quarters(UPPER_LEFT | UPPER_RIGHT | LOWER_RIGHT),
        0x1d => quarters(UPPER_RIGHT),
        0x1e => quarters(UPPER_RIGHT | LOWER_LEFT),
        _ => quarters(UPPER_RIGHT | LOWER_LEFT | LOWER_RIGHT),
    }
}

/// Two columns of four dots, two pixels each.
fn braille(n: u32) -> Bits {
    // the first three rows go down the left, then the right; the fourth came later
    const DOTS: [[u32; 2]; 4] = [[0, 3], [1, 4], [2, 5], [6, 7]];
    std::array::from_fn(|y| {
        if !(1..3).contains(&(y % 4)) {
            return 0;
        }
        let [left, right] = DOTS[y / 4];
        let dot = |bit: u32, bits: u8| if n >> bit & 1 != 0 { bits } else { 0 };
        dot(left, 0b0110_0000) | dot(right, 0b0000_0110)
    })
}

/// The arrows prompts are built of, as high as the row: full, its edge, and both the other way.
fn arrow(n: u32) -> Bits {
    std::array::from_fn(|y| {
        let wide = if y < 8 { y + 1 } else { 16 - y };
        let bits = if n.is_multiple_of(2) {
            span(0, wide)
        } else {
            span(wide - 1, wide)
        };
        if n < 2 { bits } else { bits.reverse_bits() }
    })
}

/// Two by three blocks. The ones that are blocks already (none, the halves, all) have no place here.
fn sextant(n: u32) -> Bits {
    let mut which = n + 1;
    which += u32::from(which >= 0b01_0101);
    which += u32::from(which >= 0b10_1010);
    std::array::from_fn(|y| {
        let row = if y < 5 {
            0
        } else if y < 11 {
            1
        } else {
            2
        };
        let half = |bit: u32, bits| if which >> bit & 1 != 0 { bits } else { 0 };
        half(row * 2, 0xf0) | half(row * 2 + 1, 0x0f)
    })
}
