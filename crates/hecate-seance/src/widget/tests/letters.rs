//! Letters as pixels, without a terminal. The faces have to be there: the build and the dev shell
//! give them.

use super::super::fallback::Fallback;
use super::super::frame::Deco;
use super::super::glyphs::{Cut, Glyphs, Mask, Room};
use super::super::sprites;
use super::*;

fn glyphs() -> Glyphs {
    haiiro_iced::fonts::load();
    Glyphs::new()
}

fn mask(glyphs: &mut Glyphs, c: char, room: Room) -> Mask {
    let n = glyphs.letter(c, Cut::Regular, room);
    *glyphs.mask(n)
}

fn picture(mask: &Mask) -> String {
    let row = |bits: &u16| format!("{bits:016b}\n").replace('0', ".").replace('1', "#");
    mask.iter().map(row).collect()
}

/// What Cantrip still draws in another way than Seance: dashes that can't be told apart, round corners that
/// aren't round, double and heavy corners with holes and steps in them, and other shades. Seance's are the
/// ones that are right, so a letter goes off this list when Cantrip has it as Seance does.
const NOT_IN_CANTRIP_YET: &str = "┄┅┆┇┊┋┏┓┗┛┡┢┩┪┱┲┹┺╃╄╅╆╎╏═╒╓╔╕╖╗╘╙╚╛╜╝╞╠╡╣╤╥╦╧╨╩╪╫╬╭╮╯╰╴╶╸╺╼╾░▒▓";

/// What is drawn here looks as it does in Scribe and the shell, which have it from Cantrip, and it is the
/// same in each cut.
#[test]
fn drawn_lines_are_the_faces_own() {
    let mut glyphs = glyphs();
    let mut both = 0;
    for c in '\u{2500}'..='\u{259f}' {
        let drawn = sprites::draw(c).unwrap().map(|b| u16::from(b) << 8);
        for cut in Cut::ALL {
            let Some(face) = glyphs.cantrip(c, cut) else {
                continue;
            };
            both += 1;
            let shown = || format!("{cut:?}\n{}\nours\n{}", picture(&face), picture(&drawn));
            if NOT_IN_CANTRIP_YET.contains(c) {
                assert!(
                    face != drawn,
                    "{c} is the same now: take it off the list\n{}",
                    shown()
                );
            } else {
                assert!(face == drawn, "{c} is another one in {}", shown());
            }
        }
    }
    assert_eq!(both, 160 * 4, "how many of them Cantrip has");
}

/// The four cuts are Cantrip's own, in the same cell, and what it doesn't have is never made to look like one.
#[test]
fn each_cut_is_drawn_in_its_own_face() {
    let mut glyphs = glyphs();
    let mut cuts = |c: char| {
        Cut::ALL.map(|cut| {
            let n = glyphs.letter(c, cut, Room::One);
            *glyphs.mask(n)
        })
    };
    for c in ('!'..='~').chain("áéíóöőúüűąćęłńśźżčďěňřšťůžăâîșț".chars()) {
        let drawn = cuts(c);
        for m in drawn {
            assert!(m != [0; 16] && m.iter().all(|row| row & 0xff == 0), "{c}");
        }
        if c.is_alphabetic() {
            for (n, a) in drawn.iter().enumerate() {
                for b in &drawn[n + 1..] {
                    assert!(a != b, "{c} twice\n{}\n{}", picture(a), picture(b));
                }
            }
        }
    }
    // Unifont's, and the lines that go on from cell to cell
    for c in ['ж', 'λ', '│', '┼', '█', '⣿'] {
        let [regular, others @ ..] = cuts(c);
        assert!(others.iter().all(|m| *m == regular), "{c}");
    }
}

/// Every line that leaves a cell goes on in the next at the same pixels.
#[test]
fn lines_meet_across_cells() {
    let bits = |c: char| sprites::draw(c).unwrap();
    let column = |c: char, x: usize| bits(c).map(|row| row >> (7 - x) & 1);
    // light, heavy and double, across and down
    let across = ['─', '━', '═'].map(|c| (column(c, 0), column(c, 7)));
    let down = ['│', '┃', '║'].map(|c| (bits(c)[15], bits(c)[0]));
    let none = [0; 16];
    let dashed = |c: char| matches!(c, '┄'..='┋' | '╌'..='╏');
    for c in ('\u{2500}'..='\u{257f}').filter(|c| !dashed(*c) && !matches!(c, '╱' | '╲' | '╳')) {
        for (x, side) in [(0, "left"), (7, "right")] {
            let edge = column(c, x);
            // a line down the middle never reaches the sides
            assert!(
                edge == none || across.iter().any(|(l, r)| edge == if x == 0 { *r } else { *l }),
                "{c} doesn't meet at its {side}"
            );
        }
        for (y, side) in [(0, "top"), (15, "bottom")] {
            let edge = bits(c)[y];
            assert!(
                edge == 0 || down.iter().any(|(d, u)| edge == if y == 0 { *d } else { *u }),
                "{c} doesn't meet at its {side}"
            );
        }
    }
}

#[test]
fn every_letter_keeps_to_its_room() {
    let mut glyphs = glyphs();
    let right = |m: &Mask| m.iter().any(|row| row & 0xff != 0);
    for c in ' '..='~' {
        let m = mask(&mut glyphs, c, Room::One);
        assert_eq!(m == [0; 16], c == ' ', "{c}");
        assert!(!right(&m), "{c}");
    }
    // Unifont's letters of two
    for c in ['日', '한', '中'] {
        assert!(right(&mask(&mut glyphs, c, Room::Two)), "{c}");
        assert!(
            !right(&mask(&mut glyphs, c, Room::One)),
            "{c} is pressed into one"
        );
    }
    // one that no face has is still seen
    let none = '\u{10fffd}';
    let (one, two) = (
        mask(&mut glyphs, none, Room::One),
        mask(&mut glyphs, none, Room::Two),
    );
    assert!(one != [0; 16] && !right(&one) && right(&two));
    // signs that only have one cell, and are drawn wider than that
    assert!(glyphs.is_broad('✔') && !glyphs.is_broad('é') && !glyphs.is_broad('a'));
}

/// Fonts as fontconfig lists them, from `tests/fonts`. The icon U+F013 is a square in the
/// first and a bar twice as wide as high in the second, which has the other letters alone.
fn with_fonts(names: &[&str]) -> Glyphs {
    haiiro_iced::fonts::load();
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts");
    let lines: String = names
        .iter()
        .map(|name| format!("{folder}/{name}.ttf\t0\n"))
        .collect();
    Glyphs::with(Box::leak(Box::new(Fallback::listed(&lines))))
}

/// The rows and columns a glyph covers, both ends included.
fn covers(mask: &Mask) -> ((usize, usize), (u32, u32)) {
    let rows = |mut ys: Box<dyn Iterator<Item = usize>>| ys.find(|y| mask[*y] != 0).unwrap();
    let all = mask.iter().fold(0, |all, row| all | row);
    (
        (rows(Box::new(0..16)), rows(Box::new((0..16).rev()))),
        (all.leading_zeros(), 15 - all.trailing_zeros()),
    )
}

#[test]
fn icons_come_from_the_computers_fonts() {
    let mut none = with_fonts(&[]);
    let boxed = mask(&mut none, '\u{f013}', Room::Two);
    let mut glyphs = with_fonts(&["gone", "second"]);
    // twice as wide as high: over both cells but for their edges, in the middle of their height
    let icon = mask(&mut glyphs, '\u{f013}', Room::Two);
    assert_ne!(icon, boxed);
    assert_eq!(covers(&icon), ((5, 11), (1, 14)), "\n{}", picture(&icon));
    assert!(glyphs.is_broad('\u{f013}'));
    let small = mask(&mut glyphs, '\u{f013}', Room::One);
    assert_eq!(covers(&small), ((6, 9), (0, 7)), "\n{}", picture(&small));
    // a round end meets the parts of the prompt beside it
    let end = mask(&mut glyphs, '\u{e0b4}', Room::One);
    assert_eq!(covers(&end), ((0, 15), (0, 7)), "\n{}", picture(&end));
    assert!(!glyphs.is_broad('\u{e0b4}'));
    // a letter of a font that is taller than a cell isn't cut off
    let tall = mask(&mut glyphs, '\u{17000}', Room::Two);
    let (rows, _) = covers(&tall);
    assert!(rows.0 <= 1 && rows.1 >= 14, "\n{}", picture(&tall));
    // what no font has is a box still
    assert_eq!(mask(&mut glyphs, '\u{f014}', Room::Two), boxed);
}

#[test]
fn the_first_font_that_has_an_icon_draws_it() {
    let icon = |names: &[&str], c| mask(&mut with_fonts(names), c, Room::Two);
    let (first, second) = (icon(&["first"], '\u{f013}'), icon(&["second"], '\u{f013}'));
    assert_ne!(first, second);
    assert_eq!(icon(&["first", "second"], '\u{f013}'), first);
    assert_eq!(icon(&["second", "first"], '\u{f013}'), second);
    // the first one doesn't have this
    assert_eq!(
        icon(&["first", "second"], '\u{f111}'),
        icon(&["second"], '\u{f111}')
    );
    // and Seance's own faces come before both
    let own = |names| mask(&mut with_fonts(names), 'A', Room::One);
    assert_eq!(own(&["second"]), own(&[]));
}

#[test]
fn marks_go_on_their_letter() {
    let mut glyphs = glyphs();
    let whole = mask(&mut glyphs, 'é', Room::One);
    let n = glyphs.cluster("e\u{301}", Cut::Regular, Room::One);
    assert_eq!(*glyphs.mask(n), whole);
    // there is no single letter for this one
    let plain = mask(&mut glyphs, 'x', Room::One);
    let n = glyphs.cluster("x\u{301}", Cut::Regular, Room::One);
    let marked = *glyphs.mask(n);
    assert!(marked != plain && plain.iter().zip(marked).all(|(p, m)| p & m == *p));
    // which look an emoji should have changes nothing here, and neither does what is joined to it
    let heart = glyphs.letter('❤', Cut::Regular, Room::Two);
    for text in ["❤\u{fe0f}", "❤\u{fe0f}\u{200d}🔥"] {
        let n = glyphs.cluster(text, Cut::Regular, Room::Two);
        assert_eq!(glyphs.mask(n), glyphs.mask(heart), "{text}");
    }
}

#[test]
fn a_program_that_prints_everything_starts_over() {
    let mut glyphs = glyphs();
    for c in ('\u{4e00}'..='\u{9fff}').chain('\u{ac00}'..='\u{d7a3}') {
        glyphs.letter(c, Cut::Regular, Room::Two);
        glyphs.tidy();
    }
    let a = mask(&mut glyphs, 'a', Room::One);
    assert_ne!(a, [0; 16]);
}

/// A cluster that draws nothing is remembered too, and a program can make up as many as it likes.
#[test]
fn letters_that_draw_nothing_dont_pile_up() {
    let mut glyphs = glyphs();
    let marks: Vec<char> = ('\u{fe00}'..='\u{fe0f}').collect();
    let mut most = 0;
    for n in 0..100_000usize {
        let text: String = [0, 4, 8, 12, 16]
            .map(|by| marks[n >> by & 15])
            .into_iter()
            .collect();
        assert_eq!(
            glyphs.cluster(&format!("\u{2800}{text}"), Cut::Regular, Room::One),
            0
        );
        most = most.max(glyphs.weight());
        glyphs.tidy();
    }
    assert!(most <= 20_010, "{most}");
    // and one that is long counts for what it is
    glyphs.cluster(
        &format!("a{}", "\u{301}".repeat(100_000)),
        Cut::Regular,
        Room::One,
    );
    assert!(glyphs.weight() > 5_000);
}

#[test]
fn underlines_are_told_apart() {
    let rows = |bits: u8| -> Vec<u32> {
        let deco = Deco {
            bits,
            ..Deco::default()
        };
        (0..16)
            .map(|y| (0..8).filter(|x| deco.at(*x, y)).count() as u32)
            .collect()
    };
    let kinds = [
        Deco::UNDER,
        Deco::DOUBLE,
        Deco::CURLY,
        Deco::DOTTED,
        Deco::DASHED,
        Deco::STRUCK,
        Deco::OVER,
    ];
    for (n, a) in kinds.iter().enumerate() {
        assert!(rows(*a).iter().sum::<u32>() > 0);
        for b in &kinds[n + 1..] {
            assert_ne!(rows(*a), rows(*b));
        }
    }
}

#[test]
fn a_point_is_in_the_cell_that_is_drawn_there() {
    use haiiro_iced::iced::{Point, Size as Area};
    for zoom in [Zoom::One, Zoom::Two, Zoom::Three] {
        let size = Size::fits(Area::new(900., 700.), zoom);
        let grid = Grid::at(Point::new(5., 7.), zoom);
        for (col, row) in [(0, 0), (3, 2), (size.cols - 1, size.rows - 1)] {
            let cell = grid.cells(row, col..col + 1);
            assert_eq!(grid.cell_at(cell.center(), size), (col, row));
            assert_eq!(grid.cell_at(cell.position(), size), (col, row));
        }
        assert_eq!(grid.cell_at(Point::new(-50., 9999.), size), (0, size.rows - 1));
    }
}

#[test]
fn words_of_a_program_are_shown_as_one_plain_line() {
    assert_eq!(plain("a\nb\x1b[31m\u{202e}c", 20), "a b[31mc");
    // what nobody sees is left out, and what only looks like a blank is one
    let hidden = "g\u{ad}i\u{34f}t\u{fe0f}h\u{e0041}u\u{3164}b\u{180e}.\u{115f}c\u{2066}o\u{fff9}m\u{feff}";
    assert_eq!(plain(hidden, 99), "github.com");
    assert_eq!(plain("a\u{a0}b\u{2800}c\u{3000}d\u{2028}e", 99), "a b c d e");
    assert!(plain("日本 é ⠋ → 👻", 99) == "日本 é ⠋ → 👻");
    assert_eq!(plain("many letters", 4).chars().count(), 4);
}
