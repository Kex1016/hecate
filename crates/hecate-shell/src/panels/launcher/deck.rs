//! Where the cards lie: which rows are cards and which the line under them, who sits where, and
//! which of them fit on the screen. Nothing here draws.

use super::matching::Mode;
use super::sources::{Act, Group, flatten};

/// The rows of a query on the table, as indices into the flat list.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Table {
    /// The cards, left to right.
    pub cards: Vec<usize>,
    /// The words under them: files and the web, next to a plain search's cards.
    pub line: Vec<usize>,
    /// The card in hand until another is chosen.
    pub first: Option<usize>,
}

impl Table {
    pub fn seat(&self, row: usize) -> Option<usize> {
        self.cards.iter().position(|r| *r == row)
    }
}

pub fn table(mode: Mode, groups: &[Group]) -> Table {
    let flat = flatten(groups);
    let all = 0..flat.len();
    let row = |i: &usize| flat[*i].1;
    match mode {
        Mode::Search => {
            let words = |i: &usize| matches!(row(i).act, Act::File(_) | Act::Url(_));
            let (mut line, mut cards): (Vec<usize>, Vec<usize>) = all.partition(words);
            if cards.is_empty() {
                std::mem::swap(&mut line, &mut cards);
            }
            // an app's own actions are dealt beside it, and the other cards wait
            if let Some(app) = cards.iter().position(|i| row(i).unfolded) {
                let own = cards[app + 1..].iter().take_while(|i| row(i).nested).count();
                cards = cards[app..=app + own].to_vec();
                return Table {
                    first: cards.first().copied(),
                    cards,
                    line,
                };
            }
            Table {
                first: cards.first().copied(),
                cards: spread(&cards),
                line,
            }
        }
        Mode::Files => {
            let cards: Vec<usize> = all.collect();
            Table {
                first: cards.first().copied(),
                cards: spread(&cards),
                line: vec![],
            }
        }
        // the pins lie to the left of the newest copy
        Mode::Clipboard => Table {
            first: all.clone().find(|i| !row(i).pinned).or(all.clone().next()),
            cards: all.collect(),
            line: vec![],
        },
        _ => Table {
            first: all.clone().next(),
            cards: all.collect(),
            line: vec![],
        },
    }
}

/// The best in the middle, and the others to its left and right in turn.
fn spread(ranked: &[usize]) -> Vec<usize> {
    let n = ranked.len();
    // with an even number the right side has one more
    let middle = n.saturating_sub(1) / 2;
    let seat = |rank: usize| {
        let away = rank.div_ceil(2);
        let left = (rank % 2 == 1) == (n % 2 == 1);
        if left { middle - away } else { middle + away }
    };
    let mut out = vec![0; n];
    for (rank, row) in ranked.iter().enumerate() {
        out[seat(rank)] = *row;
    }
    out
}

/// The `room` seats in view, with `chosen` in the middle unless that leaves a place empty.
pub fn in_view(cards: usize, chosen: usize, room: usize) -> std::ops::Range<usize> {
    let room = room.clamp(1, cards.max(1));
    let start = chosen.saturating_sub(room / 2).min(cards.saturating_sub(room));
    start..(start + room).min(cards)
}

/// The sizes of everything on the table, for a screen of this size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub big: (f32, f32),
    pub small: (f32, f32),
    /// The sides of the pictures on them.
    pub icons: (f32, f32),
    pub titles: (f32, f32),
    /// The frame is counted in these: two outside, two between, one inside, four of shadow.
    pub unit: f32,
    /// Between two cards.
    pub gap: f32,
    /// Cards beside each other, the big one included.
    pub room: usize,
    /// How wide a card with words on it can be.
    pub wide: f32,
    /// The screen's edge to the prompt, the prompt to the cards, the cards to what they say.
    pub gaps: (f32, f32, f32),
    /// The prefixes along the foot: a card's size, and their distance from the edge.
    pub suits: Option<((f32, f32), f32)>,
    /// The words for what is chosen, twice the size of the rest.
    pub caption: bool,
}

impl Default for Fit {
    fn default() -> Self {
        fit(1920., 1080.)
    }
}

/// A deck's back beside the cards, with the gap to it.
pub const BACK: f32 = 2. / 3.;

pub fn fit(width: f32, height: f32) -> Fit {
    let mut f = if height >= 1000. && width >= 1200. {
        Fit {
            big: (320., 520.),
            small: (240., 400.),
            icons: (192., 96.),
            titles: (64., 40.),
            unit: 4.,
            gap: 32.,
            room: 0,
            wide: 480.,
            gaps: (110., 71., 26.),
            suits: Some(((104., 112.), 52.)),
            caption: true,
        }
    } else if height >= 700. && width >= 1000. {
        Fit {
            big: (240., 352.),
            small: (176., 272.),
            icons: (128., 64.),
            titles: (48., 32.),
            unit: 3.,
            gap: 24.,
            room: 0,
            wide: 400.,
            gaps: (60., 24., 24.),
            suits: Some(((92., 84.), 20.)),
            caption: true,
        }
    } else {
        Fit {
            big: (176., 216.),
            small: (144., 184.),
            icons: (64., 32.),
            titles: (32., 28.),
            unit: 2.,
            gap: 16.,
            room: 0,
            wide: 272.,
            gaps: (42., 10., 12.),
            suits: (height >= 500. && width >= 720.).then_some(((84., 72.), 14.)),
            caption: false,
        }
    };
    // the deck's back may lie on both sides
    let backs = 2. * (f.small.0 * BACK + f.gap + 4. * f.unit);
    let left = width - 2. * f.gap - backs - f.big.0;
    let beside = (left / (f.small.0 + f.gap)).floor().max(0.) as usize;
    f.room = (1 + beside).min(7);
    // the same number on both sides
    f.room -= (f.room + 1) % 2;
    f.wide = f.wide.min((width - 3. * f.gap) / 2.);
    f
}

/// Emoji on the table: small cards in lines, each group on a line of its own.
pub const COLUMNS: usize = 6;

/// The lines of the emoji table: the rows of each.
pub fn lines(groups: &[Group]) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    for g in groups {
        let end = start + g.rows.len();
        while start < end {
            let to = (start + COLUMNS).min(end);
            out.push(start..to);
            start = to;
        }
    }
    out
}

/// A line up or down from `row`, in the same column where the line is long enough.
pub fn over(lines: &[std::ops::Range<usize>], row: usize, by: i64) -> usize {
    let Some(at) = lines.iter().position(|l| l.contains(&row)) else {
        return row;
    };
    let to = (at as i64 + by).clamp(0, lines.len() as i64 - 1) as usize;
    if to == at {
        return row;
    }
    let column = row - lines[at].start;
    (lines[to].start + column).min(lines[to].end - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_sits_in_the_middle() {
        let of = |n: usize| spread(&(0..n).collect::<Vec<_>>());
        assert!(of(0).is_empty());
        assert_eq!(of(1), [0]);
        assert_eq!(of(2), [0, 1]);
        assert_eq!(of(3), [1, 0, 2]);
        assert_eq!(of(4), [2, 0, 1, 3]);
        assert_eq!(of(5), [3, 1, 0, 2, 4]);
        assert_eq!(of(8), [6, 4, 2, 0, 1, 3, 5, 7]);
    }

    #[test]
    fn the_chosen_card_is_always_in_view() {
        for cards in 1..12 {
            for chosen in 0..cards {
                for room in [1, 3, 5, 7] {
                    let v = in_view(cards, chosen, room);
                    assert!(v.contains(&chosen), "{cards} {chosen} {room}: {v:?}");
                    assert_eq!(v.len(), room.min(cards));
                    assert!(v.end <= cards);
                }
            }
        }
        assert_eq!(in_view(9, 4, 5), 2..7);
        assert_eq!(in_view(9, 0, 5), 0..5);
        assert_eq!(in_view(0, 0, 5), 0..0);
    }

    /// The board's screen, his, and the small ones with larger text.
    #[test]
    fn the_table_fits_the_screen() {
        for (w, h, room) in [
            (1920., 1080., 5),
            (2560., 1080., 7),
            (1280., 720., 3),
            (1366., 768., 3),
            (960., 540., 3),
            (683., 384., 1),
        ] {
            let f = fit(w, h);
            assert_eq!(f.room, room, "{w}x{h}");
            let cards = f.big.0 + (f.room - 1) as f32 * (f.small.0 + f.gap);
            let backs = 2. * (f.small.0 * BACK + f.gap + 4. * f.unit);
            assert!(cards + backs <= w, "{w}x{h}: {cards} and {backs}");
            assert!(2. * f.wide + f.gap <= w);
            let caption = if f.caption { 37. + 14. } else { 0. };
            let foot = f.suits.map_or(0., |((_, h), edge)| h + edge + 12.);
            let ask = if f.big.1 > 500. { 55. } else { 37. };
            // the keys and the line of files under them
            let used = f.gaps.0 + ask + f.gaps.1 + f.big.1 + f.gaps.2 + caption + 18. + 32. + foot;
            assert!(used <= h, "{w}x{h}: {used}");
        }
    }

    #[test]
    fn up_and_down_keep_the_column() {
        // recent: 8, all: 7
        let lines = [0..6, 6..8, 8..14, 14..15];
        assert_eq!(over(&lines, 5, 1), 7);
        assert_eq!(over(&lines, 1, 1), 7);
        assert_eq!(over(&lines, 7, 1), 9);
        assert_eq!(over(&lines, 9, 1), 14);
        assert_eq!(over(&lines, 14, 1), 14);
        assert_eq!(over(&lines, 0, -1), 0);
        assert_eq!(over(&lines, 9, -5), 1);
    }
}
