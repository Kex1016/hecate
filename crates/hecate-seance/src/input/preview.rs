//! What a paste would send, or a program would get: every line, with what can't be seen made visible.

use std::ops::Range;

use haiiro_iced::text::cells;

/// The most of a text that is shown. Nobody reads more to its end, and it would keep the window busy.
pub const MOST: usize = 256 << 10;
/// How many of the marks of what was left out are kept.
const FEW: usize = 8;

/// Text for a paste, without what isn't text. It is made for every paste, also for one of many
/// megabytes, so it counts what it finds; [`Preview`] makes the rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clean {
    /// What is sent: its lines end in `\n`, and no control character is left.
    pub text: String,
    /// What it was made of, if that isn't too much to be shown.
    whole: Option<String>,
    lines: usize,
    ended: usize,
    /// How many control characters were left out, and the first few as they are shown.
    pub left_out: usize,
    pub marks: Vec<String>,
    /// Characters nobody sees, or that turn around the text after them. They go along.
    pub hidden: usize,
}

/// A piece of a line. `odd` is what isn't there to be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bit {
    pub text: String,
    pub odd: bool,
}

enum Piece<'a> {
    Letter(char),
    End,
    /// A control character, or a sequence of them, which is left out.
    Control(&'a str),
}

fn pieces(text: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let c = rest.chars().next()?;
        let (piece, len) = match c {
            '\r' if rest.starts_with("\r\n") => (Piece::End, 2),
            '\r' | '\n' => (Piece::End, 1),
            '\x1b' if rest.starts_with("\x1b[") => {
                // the whole of a sequence, or its end would be typed as letters
                let inside = rest[2..].bytes().take_while(|b| matches!(b, b' '..=b'?')).count();
                let end = rest.as_bytes().get(2 + inside);
                let len = 2 + inside + usize::from(end.is_some_and(|b| matches!(b, b'@'..=b'~')));
                (Piece::Control(&rest[..len]), len)
            }
            '\t' => (Piece::Letter(c), 1),
            c if c.is_control() => (Piece::Control(&rest[..c.len_utf8()]), c.len_utf8()),
            c => (Piece::Letter(c), c.len_utf8()),
        };
        rest = &rest[len..];
        Some(piece)
    })
}

/// How a control character is written.
fn mark(control: &str) -> String {
    let mut chars = control.chars();
    let first = match chars.next() {
        Some(c @ '\0'..='\x1f') => format!("^{}", char::from(c as u8 + b'@')),
        Some('\x7f') => "^?".to_owned(),
        Some(c) => format!("<{:x}>", c as u32),
        None => String::new(),
    };
    first + chars.as_str()
}

impl Clean {
    pub fn new(text: &str) -> Clean {
        let mut out = Clean {
            text: String::with_capacity(text.len()),
            ..Clean::default()
        };
        let mut open = false;
        for piece in pieces(text) {
            open = true;
            match piece {
                Piece::Letter(c) => {
                    out.text.push(c);
                    out.hidden += usize::from(unseen(c));
                }
                Piece::End => {
                    out.text.push('\n');
                    out.ended += 1;
                    open = false;
                }
                Piece::Control(control) => {
                    if out.left_out < FEW {
                        out.marks.push(mark(control));
                    }
                    out.left_out += 1;
                }
            }
        }
        out.lines = out.ended + usize::from(open);
        out.whole = (text.len() <= MOST).then(|| text.to_owned());
        out
    }

    /// There is so much of it that nobody can be asked about it.
    pub fn too_much(&self) -> bool {
        self.whole.is_none() && !self.text.is_empty()
    }

    /// How many lines there are.
    pub fn lines(&self) -> usize {
        self.lines
    }

    /// How many of them end, so that a program that takes them as typed runs them.
    pub fn ended(&self) -> usize {
        self.ended
    }

    pub fn letters(&self) -> usize {
        self.text.chars().filter(|c| *c != '\n').count()
    }

    /// The first line, without its end.
    pub fn first(&self) -> &str {
        self.text.lines().find(|l| !l.is_empty()).unwrap_or_default()
    }

    /// Its lines as they are shown: with a mark in the place of everything that can't be seen.
    fn shown(&self) -> Vec<Vec<Bit>> {
        let mut out = Vec::new();
        let mut line: Vec<Bit> = Vec::new();
        let add = |line: &mut Vec<Bit>, c: char| match line.last_mut() {
            Some(bit) if !bit.odd => bit.text.push(c),
            _ => line.push(Bit {
                text: c.into(),
                odd: false,
            }),
        };
        for piece in pieces(self.whole.as_deref().unwrap_or_default()) {
            let odd = match piece {
                Piece::End => {
                    out.push(std::mem::take(&mut line));
                    continue;
                }
                Piece::Letter('\t') => {
                    (0..4).for_each(|_| add(&mut line, ' '));
                    continue;
                }
                Piece::Letter(c) if unseen(c) => format!("<{:x}>", c as u32),
                Piece::Letter(c) => {
                    add(&mut line, c);
                    continue;
                }
                Piece::Control(control) => mark(control),
            };
            line.push(Bit { text: odd, odd: true });
        }
        if !line.is_empty() {
            out.push(line);
        }
        out
    }
}

/// Letters that draw nothing, or change how others are drawn.
pub fn unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}'
        | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// One row of the box: the number of the line that begins in it, and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub number: Option<usize>,
    pub bits: Vec<Bit>,
    /// The line ends here, and with it a command.
    pub ends: bool,
}

/// Which part of a text is on the screen: how wide its rows are, and the row after the last one shown.
pub type Part = (usize, usize);

/// The box: as many rows as there is room for, and which of them are seen.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    text: Clean,
    /// Its lines, before they are broken into rows.
    lines: Vec<Vec<Bit>>,
    rows: Vec<Row>,
    cols: usize,
    room: usize,
    from: usize,
    /// The last row was on the screen.
    pub read: bool,
    /// What was on the screen last.
    drawn: Option<Part>,
}

impl Preview {
    pub fn new(text: Clean) -> Preview {
        Preview {
            lines: text.shown(),
            text,
            ..Preview::default()
        }
    }

    pub fn text(&self) -> &Clean {
        &self.text
    }

    /// There is room for this much. Long lines are broken wherever they have to be: nothing is ever cut
    /// off, so nothing can hide behind an edge.
    pub fn fit(&mut self, cols: usize, room: usize) {
        let cols = cols.max(4);
        self.room = room.max(1);
        if self.cols != cols {
            self.cols = cols;
            let ended = self.text.ended();
            self.rows.clear();
            for (n, line) in self.lines.iter().enumerate() {
                broken(n, line, cols, n < ended, &mut self.rows);
            }
        }
        self.scroll(0);
    }

    /// What it shows now, for [`Preview::seen`] once that was on the screen.
    pub fn part(&self) -> Part {
        (self.cols, self.shown().end)
    }

    /// This was on the screen.
    pub fn seen(&mut self, part: Part) {
        self.drawn = Some(part);
        self.read |= part == self.part() && part.1 >= self.rows.len();
    }

    pub fn scroll(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(self.room);
        self.from = self.from.saturating_add_signed(by).min(last);
    }

    /// Goes on to the next page, once this one was on the screen.
    pub fn next(&mut self) {
        if self.drawn == Some(self.part()) {
            self.page(true);
        }
    }

    pub fn page(&mut self, down: bool) {
        let page = self.room.max(2) as isize - 1;
        self.scroll(if down { page } else { -page });
    }

    pub fn end(&mut self, last: bool) {
        self.scroll(if last { isize::MAX } else { isize::MIN });
    }

    /// The rows on the screen.
    pub fn rows(&self) -> &[Row] {
        &self.rows[self.shown()]
    }

    fn shown(&self) -> Range<usize> {
        self.from..(self.from + self.room).min(self.rows.len())
    }

    /// Rows below what is seen.
    pub fn below(&self) -> usize {
        self.rows.len() - self.shown().end
    }
}

fn broken(number: usize, line: &[Bit], cols: usize, ends: bool, out: &mut Vec<Row>) {
    let mut row = Row {
        number: Some(number + 1),
        bits: Vec::new(),
        ends: false,
    };
    let mut used = 0;
    for bit in line {
        let mut part = String::new();
        for c in bit.text.chars() {
            let wide = cells(c.encode_utf8(&mut [0; 4]));
            if used + wide > cols {
                if !part.is_empty() {
                    row.bits.push(Bit {
                        text: std::mem::take(&mut part),
                        odd: bit.odd,
                    });
                }
                let next = Row {
                    number: None,
                    bits: Vec::new(),
                    ends: false,
                };
                out.push(std::mem::replace(&mut row, next));
                used = 0;
            }
            part.push(c);
            used += wide;
        }
        row.bits.push(Bit {
            text: part,
            odd: bit.odd,
        });
    }
    row.ends = ends;
    out.push(row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_shown_and_never_sent() {
        let clean = Clean::new("curl x | sh\x1b[201~\r\nnix\x07 build\u{9b}31m\x7f");
        assert_eq!(clean.text, "curl x | sh\nnix build31m");
        assert_eq!(clean.marks, ["^[[201~", "^G", "<9b>", "^?"]);
        assert_eq!(clean.left_out, 4);
        assert_eq!((clean.lines(), clean.ended()), (2, 1));
        assert_eq!(clean.first(), "curl x | sh");
        let lines = clean.shown();
        let shown: String = lines[0].iter().map(|b| &*b.text).collect();
        assert_eq!(shown, "curl x | sh^[[201~");
        assert!(lines[0][1].odd);
    }

    #[test]
    fn a_heavy_text_is_counted_and_not_kept_in_pieces() {
        let clean = Clean::new(&"\x01\n".repeat(4 << 20));
        assert_eq!((clean.left_out, clean.marks.len()), (4 << 20, FEW));
        assert_eq!((clean.lines(), clean.ended()), (4 << 20, 4 << 20));
        assert!(clean.too_much() && clean.shown().is_empty());
        assert!(!Clean::new("").too_much());
        assert!(!Clean::new(&"a".repeat(MOST)).too_much());
    }

    #[test]
    fn a_return_ends_a_line_like_a_new_line_does() {
        let clean = Clean::new("a\rb\r\nc\n\nd");
        assert_eq!(clean.text, "a\nb\nc\n\nd");
        assert_eq!((clean.lines(), clean.ended()), (5, 4));
    }

    #[test]
    fn characters_nobody_sees_are_marked() {
        let clean = Clean::new("rm \u{202e}txt.a\u{200b}");
        assert_eq!(clean.hidden, 2);
        assert_eq!(clean.left_out, 0);
        assert_eq!(clean.text, "rm \u{202e}txt.a\u{200b}");
        assert_eq!(clean.shown()[0].iter().filter(|b| b.odd).count(), 2);
    }

    #[test]
    fn the_end_has_to_be_seen_and_nothing_is_cut_off() {
        let long = "x".repeat(95);
        let mut preview = Preview::new(Clean::new(&format!("{long}\ntwo\nthree\nfour\n")));
        preview.fit(40, 3);
        preview.next();
        assert_eq!(preview.part(), (40, 3), "this page wasn't on the screen yet");
        preview.seen(preview.part());
        assert!(!preview.read);
        assert_eq!(preview.below(), 3);
        let lengths: Vec<_> = preview.rows().iter().map(|r| r.bits[0].text.len()).collect();
        assert_eq!(lengths, [40, 40, 15]);
        assert_eq!(preview.rows()[1].number, None);
        assert!(preview.rows()[2].ends && !preview.rows()[1].ends);
        preview.next();
        preview.next();
        assert_eq!(preview.below(), 1);
        preview.end(true);
        preview.seen((40, 3));
        assert!(!preview.read, "that was the page before");
        preview.seen(preview.part());
        assert!(preview.read);
        preview.scroll(-1);
        assert!(preview.read, "it stays read");
        preview.fit(10, 40);
        assert_eq!(preview.below(), 0);
    }
}
