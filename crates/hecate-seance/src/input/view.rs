//! What is drawn over the grid: a status line for each mode, the find line, the questions, the menu.

use std::time::Duration;

use haiiro_iced::iced::widget::{Column, Row, container, row, space};
use haiiro_iced::iced::{Alignment, Background, Element, Length};
use haiiro_iced::text::{cells, wrapped};
use haiiro_iced::{Ink, Role, Seg, deco, draw, hr, keycap, press, rich, seg, text};

use super::ask::{About, Ask, Who, through};
use super::links::{self, Link, Opens, Target, opens};
use super::preview::Preview;
use super::reader::{Current, Found, Seen, Step};
use super::stage::{Bar, Stage};
use super::suggest::Around;
use super::{Answered, Chip, Command, Hand, Look, Message, Mode, Own, count};
use crate::foot::{self, Answer, Kinds, Question, Status};
use crate::suggest::view as list;
use crate::widget::{self, CommandState, Frame, Grid, Pointer, Term, Zoom, plain};

/// The most columns a line of the box has, so that it fits the window a question is asked in by pad.
const COLS: usize = 84;
/// A row of text, in the box and beside it.
const ROW: f32 = 18.;
/// How much of a line that is typed in is seen.
const FIELD: usize = 62;

/// The rows the foot of a mode covers.
pub fn cover(mode: Mode, zoom: Zoom) -> u16 {
    let foot = match mode {
        Mode::Prompt => return 0,
        Mode::Find => foot::STATUS + 48.,
        _ => foot::STATUS,
    };
    let grid = Grid::at(haiiro_iced::iced::Point::ORIGIN, zoom);
    // there is at least as much margin under the grid as over it
    ((foot - grid.origin.y) / grid.cell.height).ceil().max(0.) as u16
}

/// How wide the foot is, in letters.
fn wide(frame: &Frame) -> usize {
    let (width, _) = frame.size.cell();
    // the margins, of which the window has as much again beside the grid
    (usize::from(frame.size.cols) * usize::from(width) / 8).saturating_sub(1)
}

fn high(frame: &Frame) -> f32 {
    let (_, height) = frame.size.cell();
    f32::from(frame.size.rows) * f32::from(height)
}

// --- addresses

/// An address that is cut only where it doesn't matter: `most` letters of what is before and after the
/// host or the name.
fn address(target: &Target, most: usize, core: Ink) -> Vec<Seg> {
    let links::Parts {
        before,
        host,
        core: name,
        after,
    } = target.parts();
    let (all, most) = (before.chars().count(), most.max(16));
    let before = if all > most {
        let end: String = before.chars().skip(all + 1 - most).collect();
        format!("…{end}")
    } else {
        before
    };
    let mut out = vec![
        seg(before, Ink::Subtle),
        seg(host, Ink::Subtle),
        seg(name, core),
        seg(plain(&after, most), Ink::Subtle),
    ];
    out.retain(|s| !s.text.is_empty());
    out
}

fn long(segs: &[Seg]) -> usize {
    segs.iter().map(|s| cells(&s.text)).sum()
}

/// Broken wherever a line ends, so that nothing is ever past an edge.
fn broken(segs: &[Seg], cols: usize) -> Vec<Vec<Seg>> {
    let (mut out, mut line, mut used) = (Vec::new(), Vec::<Seg>::new(), 0);
    for s in segs {
        let mut part = String::new();
        for c in s.text.chars() {
            let wide = cells(c.encode_utf8(&mut [0; 4]));
            if used + wide > cols.max(2) {
                line.push(Seg {
                    text: std::mem::take(&mut part),
                    ..s.clone()
                });
                out.push(std::mem::take(&mut line));
                used = 0;
            }
            part.push(c);
            used += wide;
        }
        line.push(Seg {
            text: part,
            ..s.clone()
        });
    }
    out.push(line);
    out
}

fn lines<'a>(rows: Vec<Vec<Seg>>) -> Element<'a, Message> {
    Column::with_children(rows.into_iter().map(rich)).into()
}

/// What is said about where a link goes besides its address, in letters: the mode, the label, what opens
/// it and the number of links.
const BESIDE: usize = 50;

/// The address on rows of its own, when there is no room for it beside the rest.
pub fn on_rows(frame: &Frame, target: &Target, core: Ink, beside: usize) -> Option<Vec<Vec<Seg>>> {
    let cols = wide(frame);
    let whole = address(target, 2 * cols, core);
    (long(&whole) + beside > cols).then(|| broken(&whole, cols.saturating_sub(4)))
}

/// Said instead of an address that can't be shown.
const SMALL: &str = "the window is too small to show where this goes";

/// Whether all of the host, or of the name, can be shown.
pub fn fits(frame: &Frame, link: &Link) -> bool {
    let rows = on_rows(frame, &link.target, Ink::Text, BESIDE).map_or(0, |rows| rows.len());
    // the question about a trick: its words and its answers
    let more = if link.tricks { 150. } else { foot::STATUS };
    rows as f32 * ROW + more <= high(frame) + 8.
}

// --- the room for a question

/// What a question says, before it is drawn.
struct Asked {
    about: &'static str,
    words: Vec<Seg>,
    note: String,
    /// What is below, and what can't be seen.
    more: Vec<Vec<Seg>>,
    answers: Vec<(Kinds, String, &'static str, Answered)>,
    aside: &'static str,
}

/// What is left out in a small window, the least important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Trim {
    Nothing,
    Notes,
    Status,
    /// What can't be seen is still marked in the box.
    More,
    /// Not even the text and the answers fit: nothing can be asked but to make the window larger.
    All,
}

impl Asked {
    fn trim(&mut self, trim: Trim) {
        if trim >= Trim::Notes {
            self.note.clear();
            self.aside = "";
        }
        if trim >= Trim::More {
            self.more.clear();
        }
    }

    /// How high it is without its box, as [`Question::view`] lays it out.
    fn height(&self, cols: usize) -> f32 {
        let text = |segs: &[Seg]| segs.iter().map(|s| s.text.as_str()).collect::<String>();
        let rows = |text: &str, cols: usize| wrapped(text, cols.max(1), 0, 99).len().max(1);
        let from = cells(self.about) + 1;
        let inside = cols.saturating_sub(from);
        let mut words = format!("{} {}", self.about, text(&self.words));
        if !self.note.is_empty() {
            words += &format!("  {}", self.note);
        }
        let mut high = 3. + 16. + rows(&words, cols) as f32 * ROW;
        // the box: the space over it, and its margins
        high += 6. + 8.;
        if !self.more.is_empty() {
            let all: usize = self.more.iter().map(|m| rows(&text(m), inside)).sum();
            high += 6. + all as f32 * ROW + 4. * (self.more.len() - 1) as f32;
        }
        let answers = self
            .answers
            .iter()
            .map(|(_, words, key, _)| cells(words) + cells(key) + 3)
            .chain((!self.aside.is_empty()).then(|| cells(self.aside)));
        let (mut lines, mut used) = (1, 0);
        for wide in answers {
            if used > 0 && used + 1 + wide > inside {
                lines += 1;
                used = 0;
            }
            used += wide + usize::from(used > 0);
        }
        high + 6. + lines as f32 * ROW + 8. * (lines - 1) as f32
    }
}

/// The columns and rows there are for what a question is about, and what is left out for that.
fn plan(frame: &Frame, ask: &Ask) -> (usize, usize, Trim) {
    let (cols, high) = (wide(frame), high(frame));
    let room = |trim: Trim| {
        let height = |unread| {
            let mut asked = asked(ask, unread);
            asked.trim(trim);
            asked.height(cols)
        };
        // the last resort also takes the margins of the grid, above and below it
        let status = match trim {
            Trim::Nothing | Trim::Notes => foot::STATUS,
            Trim::Status => 0.,
            Trim::More | Trim::All => -16.,
        };
        ((high - status - height(true).max(height(false))) / ROW).max(0.) as usize
    };
    let trims = [Trim::Nothing, Trim::Notes, Trim::Status];
    let trim = trims.into_iter().find(|trim| room(*trim) >= 3);
    let trim = trim.unwrap_or(if room(Trim::More) > 0 {
        Trim::More
    } else {
        Trim::All
    });
    // the margins of the window by pad, of the box in it, and the numbers
    let inside = cols.saturating_sub(15 + 5);
    (inside.clamp(4, COLS), room(trim).clamp(1, 12), trim)
}

/// Makes the box as large as there is room for.
pub fn fit(frame: &Frame, ask: &mut Ask) {
    let (cols, rows, _) = plan(frame, ask);
    ask.preview.fit(cols, rows);
}

fn asked(ask: &Ask, unread: bool) -> Asked {
    let text = ask.preview.text();
    let mut more = Vec::new();
    if unread {
        let below = ask.preview.below();
        if below > 0 {
            more.push(vec![
                seg(format!("{} below: ", count(below, "more row")), Ink::Gold),
                seg("read to the end before it can go on", Ink::Subtle),
            ]);
        }
    }
    if text.left_out > 0 {
        let is = if text.left_out == 1 { "is" } else { "are" };
        let what = count(text.left_out, "control character");
        more.push(vec![
            seg(format!("{what} {is} left out: "), Ink::Love),
            seg(plain(&text.marks.join(" "), 40), Ink::Text),
            seg("  a program could read more into it than you see", Ink::Subtle),
        ]);
    } else if text.hidden > 0 {
        let words = format!("{} can't be seen: ", count(text.hidden, "character"));
        more.push(vec![
            seg(words, Ink::Love),
            seg("they are marked above, and go along", Ink::Subtle),
        ]);
    }
    let yes = |words: String| {
        if unread {
            (Kinds::Yes, "show the rest".to_owned(), "enter", Answered::Yes)
        } else {
            (Kinds::Yes, words, "enter", Answered::Yes)
        }
    };
    let safe = |words: &str| (Kinds::Safe, words.to_owned(), "esc", Answered::Safe);
    let mut out = Asked {
        about: "clipboard",
        words: who(&ask.who),
        note: String::new(),
        more,
        answers: Vec::new(),
        aside: "",
    };
    match &ask.about {
        About::Paste { runs, .. } => {
            let lines = text.lines();
            out.about = "paste";
            out.words
                .insert(0, seg(format!("{} into ", count(lines, "line")), Ink::Text));
            out.words.push(seg("?", Ink::Text));
            if *runs {
                out.note = match (lines, text.ended()) {
                    (1, _) => "it takes it as if you typed it, so it runs as it lands".to_owned(),
                    (all, ended) if all == ended => {
                        "it takes each line as if you typed it, so all of them run as they land".to_owned()
                    }
                    (_, 1) => {
                        "it takes each line as if you typed it, so one of them runs as it lands".to_owned()
                    }
                    (_, ended) => format!(
                        "it takes each line as if you typed it, so {} of them run as they land",
                        thousands(ended as u64)
                    ),
                };
            }
            out.answers = vec![
                safe("don't paste"),
                yes(format!("paste {}", count(lines, "line"))),
            ];
            if lines > 1 && !unread {
                let first = "only the first line".to_owned();
                out.answers.push((Kinds::Other, first, "1", Answered::Other(0)));
            }
        }
        About::Read { primary, offer } => {
            let what = if *primary {
                "what is selected"
            } else {
                "your clipboard"
            };
            out.words.push(seg(format!(" asks to read {what}"), Ink::Text));
            out.note = if ask.who.host.is_some() {
                "a program on another machine would get what is on it now"
            } else if through(&ask.who.name) {
                "whatever runs behind it would get what is on it now"
            } else {
                "it would get what is on it now"
            }
            .to_owned();
            out.answers.push(safe("no"));
            if offer.is_some() {
                out.answers.push(yes("hand it over".to_owned()));
                if ask.who.known && !unread {
                    let words = format!("while this {} runs", plain(&ask.who.name, 20));
                    out.answers.push((Kinds::Other, words, "a", Answered::Other(0)));
                }
                out.aside = "there is no \"always\" · a password that its app marked is never handed over";
            }
        }
        About::Write { primary } => {
            let what = if *primary {
                "what a middle click pastes"
            } else {
                "your clipboard"
            };
            out.words.push(seg(format!(" asks to change {what}"), Ink::Text));
            out.note = "this would be on it".to_owned();
            out.answers = vec![safe("no"), yes("let it copy".to_owned())];
        }
    }
    out
}

pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn took(time: Duration) -> String {
    match time.as_secs() {
        0 => format!("{} ms", time.as_millis()),
        s @ 1..60 => format!("{s} s"),
        s @ 60..3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// A program and the machine it is on.
pub fn named(who: &Who) -> String {
    let name = plain(&who.name, 40);
    match &who.host {
        Some(host) => format!("{name} on {}", plain(host, 60)),
        None => name,
    }
}

fn who(who: &Who) -> Vec<Seg> {
    let mut out = vec![seg(plain(&who.name, 40), Ink::Iris)];
    if let Some(host) = &who.host {
        out.extend([seg(" on ", Ink::Text), seg(plain(host, 60), Ink::Iris)]);
    }
    out
}

// --- the menu

/// What an entry of the menu does.
pub enum Does {
    Run(Command),
    /// Copies what the command printed that begins in this row, by its lasting number.
    CopyOutput(u64),
    Open(Link),
}

pub struct Item {
    pub key: &'static str,
    pub words: String,
    note: String,
    pub on: bool,
    /// A line above it.
    apart: bool,
    pub does: Does,
}

pub fn items(menu: &super::Menu, seen: &Seen) -> Vec<Item> {
    let selected = seen.selected.is_some();
    let item = |key, words: &str, on, does| Item {
        key,
        words: words.to_owned(),
        note: String::new(),
        on,
        apart: false,
        does,
    };
    let mut out = vec![
        item(
            "y",
            "copy",
            selected,
            Does::Run(Command::Copy { one_line: false }),
        ),
        item(
            "Y",
            "copy as one line",
            selected,
            Does::Run(Command::Copy { one_line: true }),
        ),
    ];
    if let Some((row, lines)) = menu.output {
        out.push(Item {
            note: count(lines as usize, "line"),
            ..item("", "copy this command's output", true, Does::CopyOutput(row))
        });
    }
    out.push(Item {
        apart: true,
        ..item("p", "paste", true, Does::Run(Command::Paste { selection: false }))
    });
    out.push(item(
        "*",
        "find this",
        selected,
        Does::Run(Command::FindSelection),
    ));
    if let Some(link) = &menu.link {
        let (words, note) = match &link.target {
            Target::Web(url) => {
                let host = url::Url::parse(url).ok();
                let host = host.as_ref().and_then(|u| u.host_str()).unwrap_or(url);
                (format!("open {}", ends(host)), "in your browser")
            }
            Target::File { path, line, .. } => {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                let name = ends(&name);
                let words = match line {
                    Some(line) => format!("open {name} at line {line}"),
                    None => format!("open {name}"),
                };
                (words, where_to(&link.target))
            }
            Target::Other(_) => return out,
        };
        out.push(Item {
            note: note.to_owned(),
            ..item("", &words, true, Does::Open(link.clone()))
        });
    }
    out
}

/// The end of a name, which says whose it is, or what kind of file.
fn ends(name: &str) -> String {
    let name = plain(name, usize::MAX);
    match name.chars().count() {
        all if all > 40 => format!("…{}", name.chars().skip(all - 39).collect::<String>()),
        _ => name,
    }
}

fn where_to(target: &Target) -> &'static str {
    match target {
        Target::Web(_) => "opens in your browser",
        Target::File { path, line, .. } if opens(path, *line) == Opens::Editor => "opens in your editor",
        Target::File { .. } => "opens in its app",
        Target::Other(_) => "copied, not opened",
    }
}

fn menu<'a>(menu: &super::Menu, seen: &Seen) -> Element<'a, Message> {
    let mut rows = Column::new();
    let all = items(menu, seen);
    let widest = |i: &Item| cells(&i.words) + if i.note.is_empty() { 0 } else { cells(&i.note) + 1 };
    let wide = all.iter().map(widest).max().unwrap_or(0) as f32 * 8. + 80.;
    let first = all.iter().position(|i| i.on).unwrap_or(0);
    let on = if all.get(menu.on).is_some_and(|i| i.on) {
        menu.on
    } else {
        first
    };
    for (n, item) in all.into_iter().enumerate() {
        if item.apart {
            rows = rows.push(container(hr()).padding([4., 0.]));
        }
        let ink = if item.on { Ink::Text } else { Ink::Muted };
        let mark = if n == on { "» " } else { "  " };
        let mut words = vec![seg(mark, Ink::Rose), seg(item.words, ink)];
        if !item.note.is_empty() {
            words.push(seg(format!(" {}", item.note), Ink::Subtle));
        }
        let mut line = Row::new()
            .push(rich(words))
            .push(space().width(Length::Fill))
            .align_y(Alignment::Center);
        if !item.key.is_empty() {
            line = line.push(keycap(item.key));
        }
        let line = press(line)
            .on_press_maybe(item.on.then_some(Message::Own(Own::Menu(menu.id, n))))
            .disabled(!item.on)
            .focusable(false)
            .padding([2., 8.])
            .width(wide)
            .height(24.)
            .paint(move |r, at, s| {
                if s.hovered || n == on {
                    draw::rect(r, at, Ink::HighlightMed);
                }
            });
        rows = rows.push(line);
    }
    deco(rows)
        .padding([4., 1.])
        .under(|r, at| {
            draw::rect(r, at, Ink::Overlay);
            draw::outline(r, at, 1., Ink::HighlightHigh);
        })
        .into()
}

// --- status lines

impl Hand {
    fn scroll_line(&self, frame: &Frame, seen: &Seen) -> Status {
        let mut line = Status::new("SCRL");
        if let Some(Current {
            text,
            state,
            took: time,
            lines,
        }) = &seen.command
        {
            line = line.left(plain(text, 60), Ink::Text);
            line = match state {
                CommandState::Running => line.left("still runs", Ink::Gold),
                s if s.failed() => line.left("failed", Ink::Love),
                CommandState::Ended(_) => line,
            };
            line = line.left(
                format!("{} · {}", took(*time), count(*lines as usize, "line")),
                Ink::Subtle,
            );
        }
        if let Some(found) = seen.found.as_ref().filter(|f| f.count > 0) {
            line = line.left(nth(found), Ink::Gold).key("n N", "older, newer");
        }
        line.key("[ ]", "commands")
            .key("o", "its output")
            .key("v", "select")
            .key("/", "find")
            .key("f", "links")
            .key("esc", "back")
            .right(back(frame))
    }

    fn select_line(&self, frame: &Frame, seen: &Seen) -> Status {
        let mut line = Status::new("VIS").ink(Ink::Iris);
        if let Some(s) = seen.selected {
            let what = format!("{} · {}", count(s.lines, "line"), count(s.letters, "character"));
            line = line.left(what, Ink::Text);
        }
        line.key("y", "copy")
            .key("V", "lines")
            .key("ctrl v", "a block")
            .key("*", "find this")
            .key("esc", "back")
            .right(back(frame))
    }

    fn find_line(&self, frame: &Frame, seen: &Seen) -> Status {
        let line = Status::new("FIND");
        let Some(found) = &seen.found else { return line };
        let some = if found.full { "more than " } else { "" };
        let all = thousands(found.count as u64);
        let line = line.left(
            format!("{some}{all} in {}", count(found.lines as usize, "line")),
            Ink::Text,
        );
        let line = match found.commands {
            _ if !found.done => line.left("still looking", Ink::Subtle),
            0 => line,
            1 => line.left("1 command has it", Ink::Subtle),
            n => line.left(format!("{} commands have it", thousands(n as u64)), Ink::Subtle),
        };
        let line = if frame.alternate {
            line.note("found as you type · on the screen of the program", Ink::Subtle)
        } else {
            line.note("found as you type · newest first", Ink::Subtle)
        };
        line.right(back(frame))
    }

    fn link_line<'a>(&self, frame: &Frame) -> Vec<Element<'a, Message>> {
        let line = Status::new("LINK").ink(Ink::Foam);
        let Some(state) = &self.links else {
            return vec![line.view()];
        };
        if !state.ready {
            return vec![line.left("looking for links", Ink::Subtle).view()];
        }
        let mut out = Vec::new();
        let line = match state
            .picked
            .and_then(|at| state.links.get(at).zip(state.labels.get(at)))
        {
            Some((link, label)) => {
                let mut line = line.left(label, Ink::Gold);
                if !fits(frame, link) {
                    let line = line.left(SMALL, Ink::Love).key("esc", "back");
                    return vec![line.key("y", "copy the address").view()];
                }
                // the question over it has the address, too
                if !link.tricks {
                    match on_rows(frame, &link.target, Ink::Text, BESIDE) {
                        Some(rows) => out.push(over(rows)),
                        None => line = whole(line, &link.target, Ink::Text),
                    }
                }
                let line = line.left(where_to(&link.target), Ink::Subtle);
                match (link.tricks, link.target.opens()) {
                    // the question over it has the keys
                    (true, _) => line,
                    (_, true) => line.key("enter", "open").key("y", "copy the address"),
                    _ => line.key("y", "copy the address"),
                }
            }
            None => {
                let line = if state.typed.is_empty() {
                    line
                } else {
                    line.left(&state.typed, Ink::Gold)
                };
                line.key("a-z", "pick")
            }
        };
        let line = line.key("esc", "back").right(count(state.links.len(), "link"));
        out.push(line.view());
        out
    }

    /// The line that asks what to find.
    fn ask_find<'a>(&self, seen: &Seen) -> Element<'a, Message> {
        let typed = &self.line.text;
        // the end that is typed at stays in view
        let mut from = 0;
        while cells(&typed[from..self.line.at]) + 1 > FIELD {
            from = haiiro_iced::edit::next_boundary(typed, from);
        }
        let caret = container(space().width(8).height(16)).style(|_| container::Style {
            background: Some(Background::Color(Ink::Text.color())),
            ..container::Style::default()
        });
        let field = row![
            text(Role::Body, typed[from..self.line.at].to_owned()),
            caret,
            text(Role::Body, typed[self.line.at..].to_owned()),
        ]
        .align_y(Alignment::Center);
        let field = deco(container(field).clip(true).width(Length::Fill))
            .width(Length::FillPortion(3))
            .max_width(520.)
            .padding([2., 8.])
            .under(|r, at| {
                draw::rect(r, at, Ink::HighlightLow);
                draw::outline(r, at, 1., Ink::Foam);
            });
        let chip = |words: &str, chip, on| {
            press(haiiro_iced::chip(words, on))
                .focusable(false)
                .on_press(Message::Own(Own::Run(Command::Toggle(chip))))
        };
        let state = match &seen.found {
            _ if typed.is_empty() => text(Role::Body, "").ink(Ink::Subtle),
            Some(Found { wrong: Some(why), .. }) => text(Role::Body, plain(why, 60)).ink(Ink::Love),
            Some(found) if found.count > 0 => text(Role::Body, nth(found)).ink(Ink::Gold),
            Some(found) if found.done => text(Role::Body, "not found").ink(Ink::Love),
            _ => text(Role::Body, "looking").ink(Ink::Subtle),
        };
        let keys = [
            ("↑ ↓", "older, newer"),
            ("enter", "keep the marks and scroll"),
            ("esc", "clear"),
        ];
        let keys = keys.map(|(k, does)| (k.to_owned(), does.to_owned()));
        let hints = haiiro_iced::iced::widget::responsive(move |room| foot::key_hints(&keys, room.width));
        let line = row![
            text(Role::Body, "find").ink(Ink::Gold),
            field,
            chip("regex", Chip::Regex, self.query.regex),
            chip("case", Chip::Case, self.query.case),
            chip("whole word", Chip::Word, self.query.word),
            state,
            container(hints).height(20).width(Length::FillPortion(2)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        deco(line)
            .width(Length::Fill)
            .padding(haiiro_iced::iced::Padding {
                top: 11.,
                right: 10.,
                bottom: 8.,
                left: 10.,
            })
            .under(|r, at| draw::rect(r, haiiro_iced::iced::Rectangle { height: 3., ..at }, Ink::Gold))
            .into()
    }

    /// The question about a link that says one place and goes to another.
    fn ask_link<'a>(&self, frame: &Frame) -> Option<Element<'a, Message>> {
        let state = self.links.as_ref()?;
        let link = self.picked().filter(|l| l.tricks)?;
        let mut words = vec![
            seg("the words say ", Ink::Text),
            seg(plain(&link.words, 60), Ink::Foam),
            seg(", the link goes to ", Ink::Text),
        ];
        let label = state.labels.get(state.picked?).cloned().unwrap_or_default();
        let rows = on_rows(frame, &link.target, Ink::Gold, long(&words) + 4);
        if rows.is_none() {
            words.extend(address(&link.target, 2 * wide(frame), Ink::Gold));
        }
        let id = state.id;
        let mut ask = Question::new(label, words).answer(Answer::other(
            "copy the address",
            "y",
            Message::Own(Own::Follow(id, false)),
        ));
        if link.target.opens() && fits(frame, link) {
            let yes = Answer::yes("open it anyway", "enter", Message::Own(Own::Follow(id, true)));
            ask = ask.answer(yes.awake(self.arm.part()));
        }
        if let Some(rows) = rows {
            ask = ask.body(lines(rows));
        }
        Some(ask.view())
    }

    // --- questions

    fn question<'a>(&self, ask: &Ask, look: Look, trim: Trim) -> Question<'a, Message> {
        let id = ask.id;
        let awake = if look.pad.is_some() {
            look.held
        } else {
            self.arm.part()
        };
        let unread = !ask.preview.read;
        let mut asked = asked(ask, unread);
        asked.trim(trim);
        let looking = matches!(ask.about, About::Read { offer: None, .. });
        let box_ = if looking {
            foot::sunken(text_line("looking at what is there"))
        } else {
            foot::sunken(shown(&ask.preview))
        };
        let mut question = Question::new(asked.about, asked.words)
            .note(asked.note)
            .body(box_)
            .aside(asked.aside);
        for (kind, words, key, answer) in asked.answers {
            let say = Message::Own(Own::Answer(id, answer));
            question = question.answer(match kind {
                Kinds::Safe => Answer::safe(words, key, say),
                Kinds::Yes if unread => Answer::yes(words, key, Message::Own(Own::Page(id, 1))),
                Kinds::Yes => {
                    let by_pad = format!("hold to {words}");
                    Answer::yes(words, key, say).awake(awake).pad(by_pad)
                }
                Kinds::Other => Answer::other(words, key, say).awake(self.arm.part()),
            });
        }
        if asked.more.is_empty() {
            return question;
        }
        let more = asked.more.into_iter().map(rich);
        question.more(Column::with_children(more).spacing(4))
    }

    fn question_line(ask: &Ask) -> Status {
        let text = ask.preview.text();
        let what = format!(
            "{} · {}",
            count(text.lines(), "line"),
            count(text.letters(), "character")
        );
        match &ask.about {
            About::Paste { selection, runs } => {
                let from = if *selection {
                    "from what is selected"
                } else {
                    "from the clipboard"
                };
                let line = Status::new("PASTE").ink(Ink::Gold);
                let line = line.left(what, Ink::Text).left(from, Ink::Subtle);
                line.note(
                    if *runs {
                        "this program did not ask for a paste to be marked as one"
                    } else {
                        "several lines always ask: that is a setting"
                    },
                    Ink::Subtle,
                )
            }
            About::Read { offer, .. } => {
                let line = Status::new("CLIP").ink(Ink::Gold);
                let line = if offer.is_some() {
                    line.left(what, Ink::Text)
                } else {
                    line
                };
                line.note("the program waits; it gets nothing until you answer", Ink::Subtle)
            }
            About::Write { .. } => Status::new("CLIP")
                .ink(Ink::Gold)
                .left(what, Ink::Text)
                .note("nothing is copied until you answer", Ink::Subtle),
        }
    }

    fn question_foot<'a>(&self, frame: &Frame, ask: &Ask, look: Look) -> Element<'a, Message> {
        let (.., trim) = plan(frame, ask);
        if trim == Trim::All {
            let say = Message::Own(Own::Answer(ask.id, Answered::Safe));
            let small = seg("make the window larger", Ink::Text);
            return under([Question::new("?", vec![small])
                .answer(Answer::safe("no", "esc", say))
                .view()]);
        }
        let mut parts = vec![self.question(ask, look, trim).view()];
        if trim < Trim::Status {
            parts.push(Self::question_line(ask).view());
        }
        under(parts)
    }

    #[cfg(test)]
    pub fn foot_of_question<'a>(&self, term: &Term, look: Look) -> Element<'a, Message> {
        self.question_foot(&term.frame(), &self.asks[0], look)
    }

    // --- all of it

    /// The terminal with everything of Seance's over it. It fills the space there is.
    /// The suggestions, to lie right over [`Hand::view`] and as large. It is there without any, too: it
    /// has to see whether a finger or the mouse was used last.
    pub fn suggestions<'a>(&'a self, around: Around<'a>) -> Element<'a, Message> {
        let shown = self.suggested();
        let (col, row) = shown.map_or((0, 0), |shown| shown.cursor);
        let enter = self.suggest.as_ref().map(|s| s.settings.enter);
        list::view(shown.map(|s| s.list.clone()), |act| {
            Message::Own(Own::Suggest(act))
        })
        .zoom(around.zoom)
        .cursor(col, row)
        .lift(around.lift)
        .covered(around.covered)
        .pad(around.pad)
        .enter(enter.unwrap_or_default())
        .home(around.home)
        .into()
    }

    /// The foot in [`Hand::view`] says something at the prompt, which covers the last rows.
    pub fn says(&self) -> bool {
        self.mode == Mode::Prompt && (self.said.is_some() || self.hover.is_some())
    }

    pub fn view<'a>(&'a self, term: &'a Term, look: Look) -> Element<'a, Message> {
        let frame = term.frame();
        let seen = frame.guest::<Seen>().cloned().unwrap_or_default();
        let link = self.hover.is_some();
        let pointer = if link {
            Pointer::Fixed(haiiro_iced::iced::mouse::Interaction::Pointer)
        } else if self.mode == Mode::Prompt {
            Pointer::Asked
        } else {
            Pointer::Fixed(haiiro_iced::iced::mouse::Interaction::Text)
        };
        let grid = widget::view(term, Message::Input)
            .focused(look.focused)
            .zoom(look.zoom)
            .scale(look.scale)
            .moves(self.ctrl)
            .pointer(pointer);
        let cursor = frame.cursor.as_ref().map(|c| c.row);
        if let Some(ask) = self.asks.front() {
            let part = ask.preview.part();
            let shown = Some(((ask.id, part), Message::Own(Own::Shown(ask.id, part))));
            if let Some(kind) = look.pad {
                let question = self.question(ask, look, Trim::Nothing);
                let grid = Stage::new(grid, look.zoom).free(look.foot).shown(shown);
                return haiiro_iced::iced::widget::stack![grid, question.by_pad(kind)].into();
            }
            // what doesn't fit isn't seen, so there is no yes to it
            let shown = shown.filter(|_| plan(&frame, ask).2 != Trim::All);
            return Stage::new(grid, look.zoom)
                .free(look.foot)
                .foot(Some(self.question_foot(&frame, ask, look)))
                .must(cursor)
                .shown(shown)
                .into();
        }
        let said = self.said.as_ref().map(|said| {
            let ink = if said.bad { Ink::Love } else { Ink::Pine };
            let line = Status::new(said.word).ink(ink);
            line.left(plain(&said.text, 300), Ink::Text).view()
        });
        let hovered = self.hover.as_ref().map(|link| {
            let line = Status::new("LINK").ink(Ink::Foam);
            let ink = if link.tricks { Ink::Gold } else { Ink::Text };
            let how = "ctrl click";
            if !fits(&frame, link) {
                return line.left(SMALL, Ink::Love).view();
            }
            match on_rows(&frame, &link.target, ink, BESIDE) {
                Some(rows) => under([over(rows), line.left(how, Ink::Subtle).view()]),
                None => whole(line, &link.target, ink).left(how, Ink::Subtle).view(),
            }
        });
        // A program can have something said all the time, by copying: that never takes the place of an address.
        let short = hovered.or(said);
        let bare = look.pad.is_some();
        let (foot, must) = match self.mode {
            Mode::Prompt => (short.map(|line| under([line])), cursor),
            Mode::Find => {
                let line = short.unwrap_or_else(|| self.find_line(&frame, &seen).view());
                let row = seen.found.as_ref().and_then(|f| f.row).or(seen.place).or(cursor);
                (Some(under([self.ask_find(&seen), line])), row)
            }
            Mode::Scroll { .. } | Mode::Select => {
                let line = short.or_else(|| {
                    let line = if self.mode == Mode::Select {
                        self.select_line(&frame, &seen)
                    } else {
                        self.scroll_line(&frame, &seen)
                    };
                    (!bare).then(|| line.view())
                });
                (line.map(|line| under([line])), seen.place)
            }
            Mode::Links => {
                let mut lines: Vec<Element<'_, Message>> = Vec::new();
                lines.extend(self.ask_link(&frame));
                match short.filter(|_| self.picked().is_none()) {
                    Some(line) => lines.push(line),
                    None => lines.extend(self.link_line(&frame)),
                }
                (Some(under(lines)), seen.lowest)
            }
        };
        let reading = matches!(self.mode, Mode::Scroll { .. } | Mode::Find | Mode::Select);
        let scroll = frame.scroll;
        let all = scroll.total.max(1) as f32;
        let bar = (reading && scroll.total > u64::from(scroll.rows)).then(|| Bar {
            view: scroll.top as f32 / all..(scroll.top + u64::from(scroll.rows)) as f32 / all,
            cuts: seen.cuts.clone(),
            marks: seen.found_at.clone(),
        });
        let new = (seen.new > 0 && reading).then(|| new_lines(seen.new));
        let picked = self.links.as_ref().and_then(|l| Some((l.id, l.part()?)));
        let aimed = self.hover.as_ref().map(|_| (self.aimed.0, (0, 0)));
        let shown = picked
            .or(aimed)
            .map(|(id, link)| ((id, link), Message::Own(Own::Shown(id, link))));
        Stage::new(grid, look.zoom)
            .free(look.foot)
            .foot(foot)
            .words(new)
            .menu(
                self.menu
                    .as_ref()
                    .filter(|m| m.waits == 0)
                    .map(|m| ((m.spot.col, m.spot.row), menu(m, &seen))),
            )
            .must(must)
            .block(
                seen.block
                    .clone()
                    .filter(|_| matches!(self.mode, Mode::Scroll { .. })),
            )
            .bar(bar, |to| Message::Own(Own::Track(to)))
            .shown(shown)
            .into()
    }
}

fn nth(found: &Found) -> String {
    let some = if found.full { "more than " } else { "" };
    let all = thousands(found.count as u64);
    match found.nth {
        Some(n) => format!("{} of {some}{all}", thousands(n as u64)),
        None => format!("{some}{all}"),
    }
}

fn back(frame: &Frame) -> String {
    match frame.scroll.below() {
        0 => "newest line".to_owned(),
        n => format!("{} back", thousands(n)),
    }
}

fn text_line<'a>(words: &str) -> Element<'a, Message> {
    text(Role::Body, words).ink(Ink::Subtle).into()
}

fn new_lines<'a>(new: u64) -> Element<'a, Message> {
    let words = format!("↓ {}", count(new as usize, "new line"));
    press(text(Role::Body, words))
        .focusable(false)
        .padding([0., 8.])
        .fg(|_| Ink::Surface.color())
        .paint(|r, at, _| draw::rect(r, at, Ink::Gold))
        .on_press(Message::Own(Own::Run(Command::Step(Step::Newest))))
        .into()
}

/// An address on the status line, all in one.
fn whole(line: Status, target: &Target, ink: Ink) -> Status {
    let words: String = address(target, usize::MAX, ink)
        .into_iter()
        .map(|s| s.text)
        .collect();
    line.left(words, ink)
}

/// Rows over a status line.
fn over<'a>(rows: Vec<Vec<Seg>>) -> Element<'a, Message> {
    Column::new()
        .push(hr())
        .push(container(lines(rows)).padding([6, 10]))
        .into()
}

/// The foot, from the top down.
fn under<'a>(parts: impl IntoIterator<Item = Element<'a, Message>>) -> Element<'a, Message> {
    deco(Column::with_children(parts))
        .width(Length::Fill)
        .under(|r, at| draw::rect(r, at, Ink::Surface))
        .into()
}

/// The box: the lines with their numbers, and what can't be seen in love.
fn shown<'a>(preview: &Preview) -> Element<'a, Message> {
    let mut out = Column::new();
    for row in preview.rows() {
        let number = row.number.map_or_else(String::new, |n| n.to_string());
        let mut line = Row::new()
            .push(text(Role::Body, format!("{number:>3}  ")).ink(Ink::Muted))
            .align_y(Alignment::Center)
            .height(ROW);
        for bit in &row.bits {
            let words = text(Role::Body, bit.text.clone());
            line = if bit.odd {
                let mark = deco(words.ink(Ink::Surface)).under(|r, at| draw::rect(r, at, Ink::Love));
                line.push(mark)
            } else {
                line.push(words)
            };
        }
        if row.ends {
            line = line.push(text(Role::Body, "¬").ink(Ink::Muted));
        }
        out = out.push(line);
    }
    out.into()
}
