//! What is drawn over the grid: a status line for each mode, the find line, the questions, the menu.

use std::time::Duration;

use haiiro_iced::iced::widget::{Column, Row, container, row, space};
use haiiro_iced::iced::{Alignment, Background, Element, Length};
use haiiro_iced::text::cells;
use haiiro_iced::{Ink, Role, Seg, deco, draw, hr, keycap, press, rich, seg, text};

use super::ask::{About, Ask, Who, through};
use super::links::{Link, Opens, Target, opens};
use super::preview::Preview;
use super::reader::{Current, Found, Seen, Step};
use super::stage::{Bar, Stage};
use super::{Answered, Chip, Command, Hand, Look, Message, Mode, Offer, Own, count};
use crate::foot::{self, Answer, Question, Status};
use crate::widget::{self, CommandState, Frame, Grid, Pointer, Term, Zoom, plain};

/// The most columns a line of the box has, so that it fits the window a question is asked in by pad.
const COLS: usize = 84;
/// A row of the box.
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

/// The columns and rows there are for what a question is about.
pub fn room(frame: &Frame) -> (usize, usize) {
    let (width, height) = frame.size.cell();
    let wide = f32::from(frame.size.cols) * f32::from(width);
    let high = f32::from(frame.size.rows) * f32::from(height);
    // the margins of the window by pad, of the box in it, and the numbers
    let cols = ((wide - 48. - 56. - 20.) / 8.) as usize;
    // the words, the answers and the status line
    let rows = ((high - 160.) / ROW).max(1.) as usize;
    (cols.saturating_sub(5).clamp(4, COLS), rows.min(12))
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
                (format!("open {}", plain(host, 40)), "in your browser")
            }
            Target::File { path, line, .. } => {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                let name = plain(&name, 40);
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

    fn link_line(&self) -> Status {
        let line = Status::new("LINK").ink(Ink::Foam);
        let Some(state) = &self.links else { return line };
        if !state.ready {
            return line.left("looking for links", Ink::Subtle);
        }
        let line = match state
            .picked
            .and_then(|at| state.links.get(at).zip(state.labels.get(at)))
        {
            Some((link, label)) => {
                let line = line
                    .left(label, Ink::Gold)
                    .left(plain(&link.target.address(), 300), Ink::Text)
                    .left(where_to(&link.target), Ink::Subtle);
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
        line.key("esc", "back").right(count(state.links.len(), "link"))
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
    fn ask_link<'a>(&self) -> Option<Element<'a, Message>> {
        let state = self.links.as_ref()?;
        let link = self.picked().filter(|l| l.tricks)?;
        let words = [
            seg("the words say ", Ink::Text),
            seg(plain(&link.words, 120), Ink::Foam),
            seg(", the link goes to ", Ink::Text),
            seg(plain(&link.target.address(), 300), Ink::Gold),
        ];
        let label = state.labels.get(state.picked?).cloned().unwrap_or_default();
        let id = state.id;
        let mut ask = Question::new(label, words).answer(Answer::other(
            "copy the address",
            "y",
            Message::Own(Own::Follow(id, false)),
        ));
        if link.target.opens() {
            let yes = Answer::yes("open it anyway", "enter", Message::Own(Own::Follow(id, true)));
            ask = ask.answer(yes.awake(self.arm.part()));
        }
        Some(ask.view())
    }

    // --- questions

    fn question<'a>(&self, ask: &Ask, look: Look) -> Question<'a, Message> {
        let id = ask.id;
        let say = |answer| Message::Own(Own::Answer(id, answer));
        let text = ask.preview.text();
        let awake = if look.pad.is_some() {
            look.held
        } else {
            self.arm.part()
        };
        let unread = !ask.preview.read;
        let yes = |words: String| {
            if unread {
                Answer::yes("show the rest", "enter", Message::Own(Own::Page(id, 1)))
            } else {
                let by_pad = format!("hold to {words}");
                Answer::yes(words, "enter", say(Answered::Yes))
                    .awake(awake)
                    .pad(by_pad)
            }
        };
        let mut more = Vec::new();
        if unread && ask.preview.below() > 0 {
            more.push(seg(
                format!("{} below: ", count(ask.preview.below(), "more row")),
                Ink::Gold,
            ));
            more.push(seg("read to the end before it can go on", Ink::Subtle));
        }
        let mut odd = Vec::new();
        if !text.left_out.is_empty() {
            let n = text.left_out.len();
            let is = if n == 1 { "is" } else { "are" };
            odd.push(seg(
                format!("{} {is} left out: ", count(n, "control character")),
                Ink::Love,
            ));
            odd.push(seg(plain(&text.left_out.join(" "), 40), Ink::Text));
            odd.push(seg(
                "  a program could read more into it than you see",
                Ink::Subtle,
            ));
        } else if text.hidden > 0 {
            let words = format!("{} can't be seen: ", count(text.hidden, "character"));
            odd.push(seg(words, Ink::Love));
            odd.push(seg("they are marked above, and go along", Ink::Subtle));
        }
        let mut under = Column::new().spacing(4);
        let has = !(more.is_empty() && odd.is_empty());
        for line in [more, odd].into_iter().filter(|l| !l.is_empty()) {
            under = under.push(rich(line));
        }
        let box_ = foot::sunken(shown(&ask.preview));
        let question = match &ask.about {
            About::Paste { runs, .. } => {
                let lines = text.lines();
                let mut words = vec![seg(format!("{} into ", count(lines, "line")), Ink::Text)];
                words.extend(who(&ask.who));
                words.push(seg("?", Ink::Text));
                let mut question = Question::new("paste", words)
                    .body(box_)
                    .answer(Answer::safe("don't paste", "esc", say(Answered::Safe)))
                    .answer(yes(format!("paste {}", count(lines, "line"))));
                if *runs {
                    question = question.note(match (lines, text.ended()) {
                        (1, _) => "it takes it as if you typed it, so it runs as it lands".to_owned(),
                        (all, ended) if all == ended => {
                            "it takes each line as if you typed it, so all of them run as they land"
                                .to_owned()
                        }
                        (_, 1) => "it takes each line as if you typed it, so one of them runs as it lands"
                            .to_owned(),
                        (_, ended) => format!(
                            "it takes each line as if you typed it, so {} of them run as they land",
                            thousands(ended as u64)
                        ),
                    });
                }
                if lines > 1 && !unread {
                    question = question.answer(
                        Answer::other("only the first line", "1", say(Answered::Other(0)))
                            .awake(self.arm.part()),
                    );
                }
                question
            }
            About::Read { primary, offer } => {
                let mut words = who(&ask.who);
                let what = if *primary {
                    "what is selected"
                } else {
                    "your clipboard"
                };
                words.push(seg(format!(" asks to read {what}"), Ink::Text));
                let question = Question::new("clipboard", words)
                    .note(if ask.who.host.is_some() {
                        "a program on another machine would get what is on it now"
                    } else if through(&ask.who.name) {
                        "whatever runs behind it would get what is on it now"
                    } else {
                        "it would get what is on it now"
                    })
                    .answer(Answer::safe("no", "esc", say(Answered::Safe)));
                if !matches!(offer, Some(Offer::Text(_))) {
                    let looking = text_line("looking at what is there");
                    question.body(foot::sunken(looking))
                } else {
                    let mut question = question.body(box_).answer(yes("hand it over".to_owned()));
                    if ask.who.known && !unread {
                        let words = format!("while this {} runs", plain(&ask.who.name, 20));
                        question = question.answer(
                            Answer::other(words, "a", say(Answered::Other(0))).awake(self.arm.part()),
                        );
                    }
                    question
                        .aside("there is no \"always\" · a password that its app marked is never handed over")
                }
            }
            About::Write { primary } => {
                let mut words = who(&ask.who);
                let what = if *primary {
                    "what a middle click pastes"
                } else {
                    "your clipboard"
                };
                words.push(seg(format!(" asks to change {what}"), Ink::Text));
                Question::new("clipboard", words)
                    .note("this would be on it")
                    .body(box_)
                    .answer(Answer::safe("no", "esc", say(Answered::Safe)))
                    .answer(yes("let it copy".to_owned()))
            }
        };
        if has { question.more(under) } else { question }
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

    // --- all of it

    /// The terminal with everything of Seance's over it. It fills the space there is.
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
            let shown = Some((ask.id, Message::Own(Own::Shown(ask.id))));
            let question = self.question(ask, look);
            if let Some(kind) = look.pad {
                let grid = Stage::new(grid, look.zoom).free(look.foot).shown(shown);
                return haiiro_iced::iced::widget::stack![grid, question.by_pad(kind)].into();
            }
            return Stage::new(grid, look.zoom)
                .free(look.foot)
                .foot(Some(under([question.view(), Self::question_line(ask).view()])))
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
            let line = line.left(plain(&link.target.address(), 300), ink);
            line.left("ctrl click", Ink::Subtle).view()
        });
        let short = said.or(hovered);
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
                lines.extend(self.ask_link());
                lines.push(short.unwrap_or_else(|| self.link_line().view()));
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
        let shown = self
            .links
            .as_ref()
            .filter(|l| l.picked.is_some())
            .map(|l| (l.id, Message::Own(Own::Shown(l.id))));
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
