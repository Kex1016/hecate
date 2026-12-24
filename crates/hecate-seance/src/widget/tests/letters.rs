//! Letters as pixels, without a terminal. The three faces have to be there: the build and the dev shell
//! give them.

use super::super::frame::Deco;
use super::super::glyphs::{Glyphs, Mask, Room};
use super::super::sprites;
use super::*;

fn glyphs() -> Glyphs {
    haiiro_iced::fonts::load();
    Glyphs::new()
}

fn mask(glyphs: &mut Glyphs, c: char, room: Room) -> Mask {
    let n = glyphs.letter(c, room);
    *glyphs.mask(n)
}

fn picture(mask: &Mask) -> String {
    let row = |bits: &u16| format!("{bits:016b}\n").replace('0', ".").replace('1', "#");
    mask.iter().map(row).collect()
}

/// What we draw meets what the face has only if it is the same where the face has it too.
#[test]
fn drawn_lines_are_the_faces_own() {
    let mut glyphs = glyphs();
    let mut both = 0;
    // The face's upper and lower half are seven rows and nine, where pictures made of them need
    // squares, and its low blocks float above the cell's edge.
    for c in ('\u{2500}'..='\u{257f}').chain(['█', '▌', '▐', '░', '▒', '▓']) {
        let drawn = sprites::draw(c).unwrap().map(|b| u16::from(b) << 8);
        let Some(face) = glyphs.vga(c) else { continue };
        both += 1;
        assert!(
            face == drawn,
            "{c}\nthe face\n{}\nours\n{}",
            picture(&face),
            picture(&drawn)
        );
    }
    // the ones of code page 437
    assert!(both >= 46, "the face has {both} of them");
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

#[test]
fn marks_go_on_their_letter() {
    let mut glyphs = glyphs();
    let whole = mask(&mut glyphs, 'é', Room::One);
    let n = glyphs.cluster("e\u{301}", Room::One);
    assert_eq!(*glyphs.mask(n), whole);
    // there is no single letter for this one
    let plain = mask(&mut glyphs, 'x', Room::One);
    let n = glyphs.cluster("x\u{301}", Room::One);
    let marked = *glyphs.mask(n);
    assert!(marked != plain && plain.iter().zip(marked).all(|(p, m)| p & m == *p));
    // which look an emoji should have changes nothing here, and neither does what is joined to it
    let heart = glyphs.letter('❤', Room::Two);
    for text in ["❤\u{fe0f}", "❤\u{fe0f}\u{200d}🔥"] {
        let n = glyphs.cluster(text, Room::Two);
        assert_eq!(glyphs.mask(n), glyphs.mask(heart), "{text}");
    }
}

#[test]
fn a_program_that_prints_everything_starts_over() {
    let mut glyphs = glyphs();
    for c in ('\u{4e00}'..='\u{9fff}').chain('\u{ac00}'..='\u{d7a3}') {
        glyphs.letter(c, Room::Two);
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
        assert_eq!(glyphs.cluster(&format!("\u{2800}{text}"), Room::One), 0);
        most = most.max(glyphs.weight());
        glyphs.tidy();
    }
    assert!(most <= 20_010, "{most}");
    // and one that is long counts for what it is
    glyphs.cluster(&format!("a{}", "\u{301}".repeat(100_000)), Room::One);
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
    assert_eq!(rows(Deco::LEANS).iter().sum::<u32>(), 0);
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
