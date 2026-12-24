//! What a paste would send, or a program would get: every line, with what can't be seen made visible.

use std::ops::Range;

use haiiro_iced::text::cells;

/// Text for a paste, without what isn't text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clean {
    /// What is sent: its lines end in `\n`, and no control character is left.
    pub text: String,
    /// The same as it is shown: with a mark in the place of each one that was left out.
    shown: Vec<Vec<Bit>>,
    /// What was left out, the way it is shown.
    pub left_out: Vec<String>,
    /// Characters nobody sees, or that turn around the text after them. They go along.
    pub hidden: usize,
}

/// A piece of a line. `odd` is what isn't there to be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bit {
    pub text: String,
    pub odd: bool,
}

impl Clean {
    pub fn new(text: &str) -> Clean {
        let mut out = Clean::default();
        let mut line: Vec<Bit> = Vec::new();
        let add = |line: &mut Vec<Bit>, text: &str, odd: bool| match line.last_mut() {
            Some(bit) if bit.odd == odd && !odd => bit.text.push_str(text),
            _ => line.push(Bit {
                text: text.to_owned(),
                odd,
            }),
        };
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' | '\n' => {
                    if c == '\r' {
                        chars.next_if_eq(&'\n');
                    }
                    out.text.push('\n');
                    out.shown.push(std::mem::take(&mut line));
                }
                '\t' => {
                    out.text.push('\t');
                    add(&mut line, "    ", false);
                }
                '\x1b' if chars.peek() == Some(&'[') => {
                    // the whole of a sequence, or its end would be typed as letters
                    let mut mark = String::from("^[");
                    mark.extend(chars.next());
                    while let Some(c) = chars.next_if(|c| matches!(c, ' '..='?')) {
                        mark.push(c);
                    }
                    mark.extend(chars.next_if(|c| matches!(c, '@'..='~')));
                    add(&mut line, &mark, true);
                    out.left_out.push(mark);
                }
                c if c.is_control() => {
                    let mark = match c {
                        '\0'..='\x1f' => format!("^{}", char::from(c as u8 + b'@')),
                        '\x7f' => "^?".to_owned(),
                        c => format!("<{:x}>", c as u32),
                    };
                    add(&mut line, &mark, true);
                    out.left_out.push(mark);
                }
                c => {
                    out.text.push(c);
                    if unseen(c) {
                        out.hidden += 1;
                        add(&mut line, &format!("<{:x}>", c as u32), true);
                    } else {
                        add(&mut line, c.encode_utf8(&mut [0; 4]), false);
                    }
                }
            }
        }
        if !line.is_empty() {
            out.shown.push(line);
        }
        out
    }

    /// How many lines there are.
    pub fn lines(&self) -> usize {
        self.shown.len()
    }

    /// How many of them end, so that a program that takes them as typed runs them.
    pub fn ended(&self) -> usize {
        self.text.matches('\n').count()
    }

    pub fn letters(&self) -> usize {
        self.text.chars().filter(|c| *c != '\n').count()
    }

    /// The first line, without its end.
    pub fn first(&self) -> &str {
        self.text.lines().find(|l| !l.is_empty()).unwrap_or_default()
    }
}

fn unseen(c: char) -> bool {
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

/// The box: as many rows as there is room for, and which of them are seen.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    text: Clean,
    rows: Vec<Row>,
    cols: usize,
    room: usize,
    from: usize,
    /// The last row was on the screen.
    pub read: bool,
}

impl Preview {
    pub fn new(text: Clean) -> Preview {
        Preview {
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
            for (n, line) in self.text.shown.iter().enumerate() {
                broken(n, line, cols, n < ended, &mut self.rows);
            }
        }
        self.scroll(0);
    }

    /// The box is on the screen, at what it shows now.
    pub fn seen(&mut self) {
        self.read |= self.room > 0 && self.from + self.room >= self.rows.len();
    }

    pub fn scroll(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(self.room);
        self.from = self.from.saturating_add_signed(by).min(last);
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
        assert_eq!(clean.left_out, ["^[[201~", "^G", "<9b>", "^?"]);
        assert_eq!((clean.lines(), clean.ended()), (2, 1));
        assert_eq!(clean.first(), "curl x | sh");
        let shown: String = clean.shown[0].iter().map(|b| &*b.text).collect();
        assert_eq!(shown, "curl x | sh^[[201~");
        assert!(clean.shown[0][1].odd);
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
        assert!(clean.left_out.is_empty());
        assert_eq!(clean.text, "rm \u{202e}txt.a\u{200b}");
        assert_eq!(clean.shown[0].iter().filter(|b| b.odd).count(), 2);
    }

    #[test]
    fn the_end_has_to_be_seen_and_nothing_is_cut_off() {
        let long = "x".repeat(95);
        let mut preview = Preview::new(Clean::new(&format!("{long}\ntwo\nthree\nfour\n")));
        preview.fit(40, 3);
        preview.seen();
        assert!(!preview.read);
        assert_eq!(preview.below(), 3);
        let lengths: Vec<_> = preview.rows().iter().map(|r| r.bits[0].text.len()).collect();
        assert_eq!(lengths, [40, 40, 15]);
        assert_eq!(preview.rows()[1].number, None);
        assert!(preview.rows()[2].ends && !preview.rows()[1].ends);
        preview.page(true);
        assert_eq!(preview.below(), 1);
        preview.end(true);
        preview.seen();
        assert!(preview.read);
        preview.scroll(-1);
        assert!(preview.read, "it stays read");
        preview.fit(10, 40);
        assert_eq!(preview.below(), 0);
    }
}
