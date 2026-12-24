//! What is drawn around the page (the Lectern boards).

use haiiro_iced::iced::widget::{
    Column, Row, center, column, container, opaque, responsive, row, space, stack,
};
use haiiro_iced::iced::{
    self, Alignment, Background, Border, Color, Element, Length, Padding, Point, Size, Vector, alignment,
    padding,
};
use haiiro_iced::pad::{hints, item};
use haiiro_iced::{
    Ink, InkButton, Role, Seg, TextInput, body, by_id, caption, card, draw, keycap, rich, scroll, seg, text,
    text::{width, wrapped},
};
use hecate_lectern::art::{LOCK, TORN, picture};
use hecate_lectern::engine::{self, Choices, Field, FieldKind, Form, Rotation, Target};
use hecate_lectern::viewer::{Colour, Fit};
use hecate_lectern::{Look, Viewer};
use zeroize::Zeroizing;

use super::keys::{Command, Tab};
use super::line::DocumentLine;
use super::pad::{Act, Pane};
use super::state::now;
use super::update::FIELD;
use super::{App, Doc, Message, Mode, Prompt, beside_mark, names, rail, when};

const HEADER: f32 = 30.;
const STATUS: f32 = 28.;
const SIDE: f32 = 16.;
const FACTS: f32 = 300.;
const NOTE: f32 = 300.;
/// The most lines of a list to pick from.
const PICKS: usize = 10;
/// The most fields listed at once, around the one that is being filled in.
const LISTED: usize = 400;

type El<'a> = Element<'a, Message>;

pub fn plain() -> container::Style {
    container::Style::default()
}

pub fn tint(ink: Ink) -> container::Style {
    container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    }
}

pub fn hline<'a>() -> El<'a> {
    container(space().width(Length::Fill).height(1))
        .style(|_| tint(Ink::InkHairline))
        .into()
}

fn vline<'a>() -> El<'a> {
    container(space().width(1).height(Length::Fill))
        .style(|_| tint(Ink::InkHairline))
        .into()
}

fn say<'a>(words: impl Into<String>, ink: Ink) -> El<'a> {
    text(Role::Body, words).ink(ink).into()
}

/// Something that floats, with a bar of a colour at its left and the hard shadow.
fn floating<'a>(content: impl Into<El<'a>>, bar: Ink) -> El<'a> {
    let inner = row![
        container(space().width(3).height(Length::Fill)).style(move |_| tint(bar)),
        container(content).padding([8, 12]).width(Length::Fill),
    ]
    .height(Length::Shrink);
    container(inner)
        .style(|_| container::Style {
            background: Some(Ink::Overlay.color().into()),
            border: Border {
                color: Ink::InkHairline.color(),
                width: 1.,
                radius: 0.into(),
            },
            shadow: iced::Shadow {
                color: Color {
                    a: 0.6,
                    ..Ink::Base.color()
                },
                offset: Vector::new(8., 8.),
                blur_radius: 0.,
            },
            ..container::Style::default()
        })
        .into()
}

/// Something at the bottom of the page area, over its whole width.
fn sheet<'a>(content: impl Into<El<'a>>) -> El<'a> {
    opaque(
        container(content)
            .width(Length::Fill)
            .padding([6., SIDE])
            .style(|_| tint(Ink::Overlay)),
    )
}

/// The part of a site's name that is somebody's: `example.org` of `www.example.org`, and
/// `example.co.uk`. Where that can't be told for sure it is a part too much.
fn owner(site: &str) -> &str {
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = site.rsplit('.');
    let (last, second) = (parts.next().unwrap_or(site), parts.next().unwrap_or_default());
    if site.starts_with('[') || number(last) {
        return site;
    }
    let count = if last.len() == 2 && second.len() <= 3 {
        3
    } else {
        2
    };
    let from = site.rmatch_indices('.').nth(count - 1);
    from.map_or(site, |(at, _)| &site[at + 1..])
}

fn dot<'a>() -> El<'a> {
    say("·", Ink::Muted)
}

/// Keys and what they do, as far as they fit.
fn keys_row<'a>(pairs: impl IntoIterator<Item = (String, String)>, room: f32) -> Row<'a, Message> {
    let mut out = Row::new().spacing(6).align_y(Alignment::Center);
    let mut used = 0.;
    for (i, (keys, words)) in pairs.into_iter().enumerate() {
        let wide = haiiro_iced::text::width(Role::Caption, haiiro_iced::text::cells(&keys))
            + haiiro_iced::text::width(Role::Body, haiiro_iced::text::cells(&words))
            + 40.;
        used += wide;
        if used > room {
            break;
        }
        if i > 0 {
            out = out.push(dot());
        }
        out = out.push(keycap(keys)).push(say(words, Ink::Subtle));
    }
    out
}

/// Something said in the middle of the page area.
fn message<'a>(icon: Option<El<'a>>, head: String, words: Vec<String>, buttons: Vec<El<'a>>) -> El<'a> {
    let mut all = Column::new().spacing(8).align_x(Alignment::Center).max_width(620);
    if let Some(icon) = icon {
        all = all.push(container(icon).padding(padding::bottom(8)));
    }
    all = all.push(text(Role::Body, head).wrap().center());
    for line in words {
        all = all.push(text(Role::Body, line).ink(Ink::Subtle).wrap().center());
    }
    if !buttons.is_empty() {
        let buttons = Row::with_children(buttons).spacing(12).wrap();
        all = all.push(container(buttons).padding(padding::top(12)));
    }
    center(all).padding(16).into()
}

fn megabytes(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
    }
}

/// "continuous · fit width · 160%"
fn look_words(look: Look, zoom: f32) -> String {
    let mut words = vec![if look.pairs {
        "two-up"
    } else if look.continuous {
        "continuous"
    } else {
        "one page"
    }];
    if look.pairs && look.continuous {
        words.push("continuous");
    }
    match look.fit {
        Fit::Width => words.push("fit width"),
        Fit::Page => words.push("fit page"),
        Fit::Zoom(_) => {}
    }
    if look.dark {
        words.push("dark");
    }
    if look.rotation != Rotation::None {
        words.push("turned");
    }
    format!("{} · {:.0}%", words.join(" · "), zoom * 100.)
}

impl App {
    /// The keys of a command as key caps show them.
    pub(super) fn key(&self, section: &str, run: &str) -> Option<String> {
        let want = hecate_keys::Action::parse(run).ok()?;
        let chords = self.keymap.chords(section);
        let chord = chords.iter().find(|c| c.run.first() == Some(&want))?;
        Some(super::keys::cap(&chord.keys_text()))
    }

    /// The keys of these commands and one word for them: `None` when one isn't bound.
    fn does(&self, section: &str, runs: &[&str], words: &str) -> Option<(String, String)> {
        let keys: Option<Vec<String>> = runs.iter().map(|run| self.key(section, run)).collect();
        Some((keys?.join(" "), words.to_owned()))
    }

    pub fn view(&self) -> El<'_> {
        if self.docs.is_empty() {
            return self.recent_view();
        }
        let Some(doc) = self.doc() else {
            return space().into();
        };
        if self.pad.on.is_some() {
            return self.pad_view(doc);
        }
        let page = self.page_area(doc);
        let middle: El<'_> = if self.fullscreen {
            page
        } else {
            let mut parts = Row::new();
            if self.rail_open() {
                parts = parts.push(self.rail_view(doc, rail::WIDTH)).push(vline());
            }
            parts = parts.push(page);
            if let Some(line) = self.line_view(doc) {
                parts = parts.push(line);
            }
            if self.mode == Mode::Form {
                parts = parts.push(vline()).push(self.form_pane(doc));
            } else if self.facts {
                parts = parts.push(vline()).push(self.facts_pane(doc));
            }
            parts.into()
        };
        let mut over = stack![middle];
        if let Some(bottom) = self.bottom() {
            over = over.push(
                container(bottom)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(alignment::Vertical::Bottom),
            );
        }
        if self.fullscreen {
            return over.into();
        }
        let window = column![
            self.header_view(doc),
            hline(),
            over.height(Length::Fill),
            hline(),
            self.status_view(doc),
        ];
        container(window)
            .padding(Padding::from([4., 0.]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| tint(Ink::Surface))
            .into()
    }

    fn header_view<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let (folder, name) = names(&doc.path, &self.dirs.home);
        let path = rich([
            seg("@ ", Ink::Love),
            seg(folder, Ink::Foam),
            seg(name, Ink::Text),
            seg(" »", Ink::Rose),
        ]);
        let mut header = Row::new()
            .push(container(path).width(Length::Fill).height(20).clip(true))
            .spacing(12)
            .align_y(Alignment::Center);
        if self.docs.len() > 1 {
            header = header.push(self.tabs_view());
        }
        container(header)
            .height(HEADER)
            .padding([0., SIDE])
            .align_y(Alignment::Center)
            .into()
    }

    /// The open files: as many as fit in the right half, those around the one in front.
    fn tabs_view(&self) -> El<'_> {
        const CELLS: usize = 22;
        let names: Vec<String> = self
            .docs
            .iter()
            .map(|d| engine::one_line(&d.file_name(), CELLS))
            .collect();
        let wide = |i: usize| haiiro_iced::text::cells(&names[i]) as f32 * 8. + 40.;
        let room = self.size.width / 2.;
        let (mut from, mut to) = (self.at, self.at + 1);
        let mut used = wide(self.at);
        loop {
            let before = used;
            if to < self.docs.len() && used + wide(to) <= room {
                used += wide(to);
                to += 1;
            }
            if from > 0 && used + wide(from - 1) <= room {
                from -= 1;
                used += wide(from);
            }
            if used == before {
                break;
            }
        }
        let tabs = (from..to).map(|i| {
            let on = i == self.at;
            let words = rich([
                seg((i + 1).to_string(), if on { Ink::Text } else { Ink::Muted }),
                seg(format!(" {}", names[i]), if on { Ink::Text } else { Ink::Subtle }),
            ]);
            let part = container(words)
                .padding([1, 8])
                .style(move |_| if on { tint(Ink::Pine) } else { plain() });
            let id = self.docs[i].id;
            (id, card(("file", id), part).on_press(Message::ShowDoc(id)).into())
        });
        // side by side, so not a column by id: a card answers only for its own file
        Row::with_children(tabs.map(|(_, part)| part)).into()
    }

    // ---- the page ----

    fn page_area<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let button = |label: &str, key: Option<String>, command: Command| {
            let label = key.map_or_else(|| label.to_owned(), |k| format!("{label} {k}"));
            InkButton::new(label).on_press(Message::Run(command))
        };
        let close = || -> El<'a> {
            button("close the file", self.key("read", "close"), Command::Close)
                .muted()
                .into()
        };
        if let Some(why) = &doc.missing {
            let icon = picture(&TORN, Ink::Muted);
            return message(
                Some(icon),
                "This file can't be opened.".into(),
                vec![why.clone()],
                vec![close()],
            );
        }
        let Some(viewer) = &doc.viewer else {
            return message(None, "opening…".into(), vec![], vec![]);
        };
        if viewer.locked().is_some() {
            return message(
                Some(picture(&LOCK, Ink::Gold)),
                "This file is locked with a password.".into(),
                vec!["Nothing of it is shown, not even its page count, until it opens.".into()],
                vec![],
            );
        }
        if let Some(error) = viewer.error() {
            return message(
                Some(picture(&TORN, Ink::Muted)),
                "This file can't be opened.".into(),
                vec![error.to_string()],
                vec![close()],
            );
        }
        if viewer.document().is_none() {
            // the stage is there already, so that it knows its size when the pages come
            let words = message(None, "opening…".into(), vec![], vec![]);
            let id = doc.id;
            return stack![viewer.view().map(move |m| Message::Viewer(id, m)), words].into();
        }
        let id = doc.id;
        let stage = viewer.view().map(move |m| Message::Viewer(id, m));
        let mut over = stack![stage];
        let page = viewer.page();
        if viewer.broken(page).is_some() {
            over = over.push(self.broken_view(doc, viewer, page));
        }
        if let Some(banner) = self.banner(doc, viewer) {
            over = over.push(banner);
        }
        if let Mode::Note(id) = self.mode
            && let Some(note) = doc.note(id)
        {
            let at = beside_mark(viewer, note);
            over = over.push(responsive(move |room| self.note_view(doc, note, at, room)));
        }
        over.width(Length::Fill).height(Length::Fill).into()
    }

    fn broken_view<'a>(&'a self, doc: &'a Doc, viewer: &'a Viewer, page: u32) -> El<'a> {
        let name = doc.page_name(page);
        let mut buttons: Vec<El<'a>> = vec![
            InkButton::new(self.with_key("try again", "rotate 1"))
                .pine()
                .on_press(Message::Run(Command::Rotate(1)))
                .into(),
        ];
        if page + 1 < viewer.page_count() {
            let next = format!("skip to {}", doc.page_name(page + 1));
            buttons.push(
                InkButton::new(self.with_key(&next, "turn 1"))
                    .on_press(Message::Run(Command::Turn(1)))
                    .into(),
            );
        }
        buttons.push(
            InkButton::new(self.with_key("close the file", "close"))
                .muted()
                .on_press(Message::Run(Command::Close))
                .into(),
        );
        let words = message(
            Some(picture(&TORN, Ink::Love)),
            format!("Page {name} can't be drawn."),
            vec![
                "The reader is walled off: it can read this file and nothing else, so nothing outside it was touched. It was started again by itself.".into(),
            ],
            buttons,
        );
        let panel = container(words)
            .style(|_| tint(Ink::Surface))
            .height(300)
            .max_width(680);
        center(opaque(panel)).padding(24).into()
    }

    fn with_key(&self, words: &str, run: &str) -> String {
        match self.key("read", run) {
            Some(key) => format!("{words} {key}"),
            None => words.to_owned(),
        }
    }

    /// One line over the top of the page.
    fn banner<'a>(&'a self, doc: &'a Doc, viewer: &'a Viewer) -> Option<El<'a>> {
        let page = viewer.page();
        let (ink, words, right): (Ink, Vec<Seg>, Vec<(String, String)>) = if doc.stale {
            (
                Ink::Gold,
                vec![
                    seg("This file changed on disk. ", Ink::Text),
                    seg("Reading it again drops what you filled in.", Ink::Subtle),
                ],
                self.hints(&[
                    ("read", &["save"], "save a copy first"),
                    ("read", &["rotate 1"], "read it again"),
                ]),
            )
        } else if let Some(error) = viewer.broken(page) {
            let words = match error {
                engine::Error::Stopped(_) => {
                    format!("The page reader stopped on page {}. ", doc.page_name(page))
                }
                other => format!("Page {}: {other}. ", doc.page_name(page)),
            };
            (
                Ink::Love,
                vec![seg(words, Ink::Text), seg("Lectern is still here.", Ink::Subtle)],
                vec![],
            )
        } else if matches!(self.mode, Mode::Note(_)) || (self.mode == Mode::Rail && doc.tab() == Tab::Notes) {
            (
                Ink::Iris,
                vec![
                    seg(
                        "Notes are kept by Lectern, beside your place in the file. ",
                        Ink::Text,
                    ),
                    seg("The file itself is not changed.", Ink::Subtle),
                ],
                self.hints(&[("read", &["save"], "saves a copy with them inside")]),
            )
        } else if let Some(read) = doc.resumed {
            (
                Ink::Foam,
                vec![
                    seg("Opened where you stopped: ", Ink::Text),
                    seg(format!("page {}", doc.page_name(page)), Ink::Foam),
                    seg(format!("  last read {}", when::moment(read, now())), Ink::Muted),
                ],
                self.hints(&[("read", &["goto first"], "the first page")]),
            )
        } else if viewer.is_scan() == Some(true) && doc.scan.is_none_or(|p| p == page) && page == 0 {
            (
                Ink::Gold,
                vec![
                    seg("These pages are pictures of pages. ", Ink::Text),
                    seg("No text to find, select or copy.", Ink::Subtle),
                ],
                vec![],
            )
        } else {
            return None;
        };
        let banner = responsive(move |room| {
            let cells: usize = words.iter().map(|s| haiiro_iced::text::cells(&s.text)).sum();
            let left = room.width - cells as f32 * 8. - 60.;
            let line = row![
                container(space().width(3).height(26)).style(move |_| tint(ink)),
                container(rich(words.clone())).height(20).clip(true),
                space().width(Length::Fill),
                keys_row(right.clone(), left),
            ]
            .spacing(9)
            .padding(padding::right(12))
            .align_y(Alignment::Center);
            container(line)
                .width(Length::Fill)
                .height(26)
                .clip(true)
                .style(|_| tint(Ink::Overlay))
                .into()
        });
        Some(container(banner).height(26).into())
    }

    fn hints(&self, list: &[(&str, &[&str], &str)]) -> Vec<(String, String)> {
        list.iter()
            .filter_map(|(section, runs, words)| self.does(section, runs, words))
            .collect()
    }

    fn note_view<'a>(&'a self, doc: &'a Doc, note: &'a super::Note, at: Option<Point>, room: Size) -> El<'a> {
        let head = caption(format!(
            "note · page {} · {}",
            doc.page_name(note.page),
            when::day(note.made, now())
        ))
        .ink(Ink::Muted);
        let words = if note.note.is_empty() {
            text(Role::Body, "A highlight, without a note.")
                .ink(Ink::Subtle)
                .wrap()
        } else {
            body(note.note.clone()).wrap()
        };
        // a long note scrolls
        let lines = haiiro_iced::text::wrapped(&note.note, ((NOTE - 40.) / 8.) as usize, 0, 400).len();
        let tall = (lines.max(1) as f32 * 20.).min((room.height - 140.).max(40.));
        let words = scroll(container(words).width(Length::Fill)).height(tall);
        let colours = [
            (Colour::Gold, Ink::Gold, "colour gold"),
            (Colour::Foam, Ink::Foam, "colour foam"),
            (Colour::Rose, Ink::Rose, "colour rose"),
        ];
        let mut swatches = Row::new().spacing(6).align_y(Alignment::Center);
        for (colour, ink, run) in colours {
            let on = Colour::from(note.colour) == colour;
            let square = container(space().width(14).height(14)).style(move |_| container::Style {
                border: Border {
                    color: Ink::Text.color(),
                    width: if on { 2. } else { 0. },
                    radius: 0.into(),
                },
                ..tint(ink)
            });
            let mut part = Row::new().spacing(3).align_y(Alignment::Center);
            if let Some(key) = self.key("note", run) {
                part = part.push(caption(key).ink(Ink::Muted));
            }
            swatches = swatches.push(card(run, part.push(square)).on_press(Message::NoteColour(colour)));
        }
        let act = |run: &str, word: &'static str, command: Command| -> El<'a> {
            let mut part = Row::new().spacing(6).align_y(Alignment::Center);
            if let Some(key) = self.key("note", run) {
                part = part.push(keycap(key));
            }
            card(word, part.push(caption(word).ink(Ink::Subtle)))
                .on_press(Message::Run(command))
                .into()
        };
        let foot = row![
            act("note", "edit", Command::Note),
            act("remove", "remove", Command::Remove),
            act("escape", "close", Command::Escape),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let head = row![head, space().width(Length::Fill), swatches].align_y(Alignment::Center);
        let content = column![head, words, foot].spacing(6);
        let panel = container(floating(content, Ink::Iris)).width(NOTE.min(room.width - 16.));
        let tall = tall + 80.;
        let at = at.unwrap_or(Point::new(room.width, room.height / 3.));
        let x = at.x.min(room.width - NOTE - 24.).max(8.);
        let y = at.y.min(room.height - tall - 16.).max(32.);
        container(opaque(panel))
            .padding(Padding {
                left: x,
                top: y,
                ..Padding::ZERO
            })
            .into()
    }

    fn line_view<'a>(&'a self, doc: &'a Doc) -> Option<El<'a>> {
        let viewer = doc.open()?;
        let count = viewer.page_count().max(1) as f32;
        let of = |page: u32| page as f32 / count;
        let chapters = viewer.outline().map(|outline| {
            let top = outline.iter().filter(|i| i.depth == 0);
            top.filter_map(|i| match &i.target {
                Target::Page(to) if to.page > 0 => Some(of(to.page)),
                _ => None,
            })
            .collect()
        });
        Some(
            DocumentLine {
                at: viewer.progress(),
                chapters: chapters.unwrap_or_default(),
                hits: viewer
                    .find()
                    .map(|f| f.hit_pages().map(of).collect())
                    .unwrap_or_default(),
                notes: doc.notes.iter().filter(|n| !n.lost).map(|n| of(n.page)).collect(),
                go: Box::new(Message::Line),
            }
            .into(),
        )
    }

    // ---- the pane at the right ----

    fn facts_pane<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let mut all = Column::new().spacing(2);
        all = all.push(text(Role::Body, doc.file_name()).wrap());
        let kind = format!("pdf document · {}", megabytes(doc.bytes));
        all = all.push(caption(kind).ink(Ink::Muted));
        let head =
            |words: &str| container(text(Role::Label, words).ink(Ink::Muted)).padding(padding::top(14));
        let fact = |name: &'static str, value: String| -> El<'a> {
            row![
                text(Role::Body, name).ink(Ink::Muted).width(88),
                text(Role::Body, value).ink(Ink::Text).wrap().width(Length::Fill),
            ]
            .spacing(8)
            .into()
        };
        if let Some(viewer) = doc.open()
            && let Some(info) = viewer.info()
        {
            all = all.push(head("document"));
            let given = [
                ("title", &info.title),
                ("author", &info.author),
                ("subject", &info.subject),
                ("made with", &info.creator),
            ];
            for (name, value) in given {
                if let Some(value) = value {
                    all = all.push(fact(name, value.clone()));
                }
            }
            for (name, date) in [("made", &info.created), ("changed", &info.modified)] {
                if let Some(date) = date {
                    all = all.push(fact(name, when::from_pdf(date)));
                }
            }
            let (w, h) = viewer.millimetres(viewer.page());
            all = all
                .push(fact("pages", viewer.page_count().to_string()))
                .push(fact("page", format!("{w:.0} × {h:.0} mm")));
            if let Some(version) = info.version {
                all = all.push(fact("pdf", format!("{}.{}", version / 10, version % 10)));
            }
            all = all.push(head("shown"));
            all = all.push(fact("as", look_words(viewer.look(), viewer.zoom())));
            all = all.push(head("inside"));
            let scripts = match info.scripts {
                0 => "none".to_owned(),
                n => format!("{n}, never run"),
            };
            all = all.push(fact("scripts", scripts));
            let links = viewer.page_items(viewer.page()).map_or(0, |i| i.links.len());
            all = all.push(fact("links", format!("{links} on this page")));
            let form = match info.form {
                Form::None => "none".to_owned(),
                _ if viewer.is_fillable() => match viewer.filled().1 {
                    1 => "1 field".to_owned(),
                    n => format!("{n} fields"),
                },
                Form::Fields => "nothing to fill in".to_owned(),
                Form::Xfa => "of a kind only Adobe's programs show".to_owned(),
            };
            all = all.push(fact("form", form));
            all = all.push(fact(
                "locked",
                if info.encrypted { "yes, opened" } else { "no" }.to_owned(),
            ));
            if info.signatures > 0 {
                all = all.push(fact(
                    "signed",
                    format!("{} times, not checked here", info.signatures),
                ));
            }
            if info.attachments > 0 {
                all = all.push(fact(
                    "files",
                    format!("{} attached, not opened here", info.attachments),
                ));
            }
            let asks: Vec<&str> = [(info.may_print, "printed"), (info.may_copy, "copied")]
                .into_iter()
                .filter_map(|(may, what)| (!may).then_some(what))
                .collect();
            if !asks.is_empty() {
                all = all.push(fact("asks", format!("not to be {}", asks.join(" or "))));
            }
        }
        all = all.push(head("yours"));
        let marks: String = doc
            .marks
            .keys()
            .map(char::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        all = all.push(fact("notes", doc.notes.len().to_string()));
        all = all.push(fact(
            "marks",
            if marks.is_empty() { "none".into() } else { marks },
        ));
        let hides = self.key("read", "facts").map(|k| format!("{k} hides this."));
        all =
            all.push(container(caption(hides.unwrap_or_default()).ink(Ink::Muted)).padding(padding::top(14)));
        container(scroll(container(all).width(Length::Fill).padding([12, 16])).height(Length::Fill))
            .width(FACTS)
            .into()
    }

    fn form_pane<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let Some(viewer) = doc.open() else {
            return space().into();
        };
        let (filled, all) = viewer.filled();
        let current = viewer.field().map(|(page, f)| (page, f.id));
        let pages = viewer.page_count();
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let about = format!(
            "a form · {pages} page{} · {all} field{}",
            s(pages as usize),
            s(all)
        );
        let label = |f: &Field| f.title().to_owned();
        // the button of each group that is on
        let mut on: std::collections::HashMap<&str, &Field> = Default::default();
        for (_, field) in viewer.fields() {
            if matches!(field.kind, FieldKind::Radio { .. }) && field.is_filled() {
                on.entry(&field.name).or_insert(field);
            }
        }
        let mut listed: Vec<(u32, &Field)> = vec![];
        let mut groups = std::collections::HashSet::new();
        let mut not_here = vec![];
        for (page, field) in viewer.fields() {
            if matches!(field.kind, FieldKind::Signature) {
                not_here.push((label(field), "print it and sign"));
                continue;
            }
            if !field.is_open() {
                continue;
            }
            let radio = matches!(field.kind, FieldKind::Radio { .. });
            if !radio || groups.insert(&field.name) {
                listed.push((page, field));
            }
        }
        let group = viewer
            .field()
            .filter(|(_, f)| matches!(f.kind, FieldKind::Radio { .. }));
        let at = listed.iter().position(|(page, f)| {
            current == Some((*page, f.id)) || group.is_some_and(|(_, g)| g.name == f.name)
        });
        let from = at
            .unwrap_or(0)
            .saturating_sub(LISTED / 2)
            .min(listed.len().saturating_sub(LISTED));
        let below = listed.len().saturating_sub(from + LISTED);
        let mut rows: Vec<((u32, u32), El<'a>)> = vec![];
        for (page, field) in listed.into_iter().skip(from).take(LISTED) {
            let radio = matches!(field.kind, FieldKind::Radio { .. });
            // one line for the buttons of a group: the one that is on, or that the reader is at
            let group = |f: &Field| f.name == field.name;
            let shown = if radio {
                on.get(field.name.as_str()).copied().unwrap_or(field)
            } else {
                field
            };
            let on = if radio {
                viewer.field().is_some_and(|(_, f)| group(f))
            } else {
                current == Some((page, field.id))
            };
            let (value, ink) = value_words(shown);
            let line = row![
                text(Role::Body, if on { "»" } else { " " })
                    .ink(Ink::Rose)
                    .width(8),
                text(Role::Body, label(field))
                    .ink(Ink::Muted)
                    .truncate()
                    .width(110),
                text(Role::Body, value).ink(ink).truncate().width(Length::Fill),
            ]
            .spacing(6);
            let line = container(line)
                .padding([2, 8])
                .style(move |_| if on { tint(Ink::Overlay) } else { plain() });
            let id = (page, field.id);
            let press = Message::Field(page, field.id);
            rows.push((id, card(("field", id), line).on_press(press).into()));
        }
        let head = |words: String| container(text(Role::Label, words).ink(Ink::Muted)).padding([8, 16]);
        let mut list = Column::new()
            .push(
                container(column![
                    text(Role::Body, doc.file_name()).wrap(),
                    caption(about).ink(Ink::Muted)
                ])
                .padding(Padding::from([12., 16.])),
            )
            .push(head(format!("fields · {filled} of {all} filled")));
        if from > 0 {
            list = list.push(head(format!("{from} more before")));
        }
        list = list.push(by_id(rows).width(Length::Fill));
        if below > 0 {
            list = list.push(head(format!("{below} more after")));
        }
        if viewer.has_more_fields() {
            let says = "This form is too long: the fields on its last pages aren't here.";
            list = list.push(container(caption(says).ink(Ink::Gold).wrap()).padding([8, 16]));
        }
        if !not_here.is_empty() {
            list = list.push(head("not filled here".into()));
            for (name, why) in not_here.into_iter().take(LISTED) {
                let line = row![
                    text(Role::Body, name).ink(Ink::Muted).truncate().width(110),
                    text(Role::Body, why).ink(Ink::Gold).wrap().width(Length::Fill),
                ];
                list = list.push(container(line.spacing(6)).padding(Padding::from([2., 22.])));
            }
        }
        let foot = "Nothing is sent anywhere. A form's own scripts never run, so a field the file would work out stays as you typed it.";
        container(column![
            scroll(list).height(Length::Fill),
            container(caption(foot).ink(Ink::Muted).wrap()).padding([12, 16]),
        ])
        .width(FACTS)
        .into()
    }

    // ---- over the bottom of the window ----

    /// What is asked, or what the keys do now, over the bottom of the page area.
    fn bottom(&self) -> Option<El<'_>> {
        if self.help {
            return Some(self.help_view());
        }
        if self.is_locked() && self.prompt.is_none() {
            return self.doc().map(|d| self.password_view(d));
        }
        match &self.prompt {
            Some(prompt) => Some(self.prompt_view(prompt)),
            None => match self.mode {
                Mode::Select => Some(sheet(self.hint_line(&[
                    ("select", &["copy"], "copy"),
                    ("select", &["highlight"], "highlight"),
                    ("select", &["note"], "write a note on it"),
                    ("select", &["find selection"], "find this"),
                    (
                        "select",
                        &["anchor"],
                        if self.anchored { "let go" } else { "begin here" },
                    ),
                    ("select", &["extend char -1", "extend char 1"], "by letter"),
                    ("select", &["extend word -1", "extend word 1"], "by word"),
                    ("select", &["extend line 1", "extend line -1"], "by line"),
                ]))),
                Mode::Link => self.links_view(),
                _ => None,
            },
        }
    }

    fn hint_line<'a>(&self, list: &[(&str, &[&str], &str)]) -> El<'a> {
        keys_row(self.hints(list), self.size.width - 2. * SIDE).into()
    }

    /// The links on screen, with where they lead.
    fn links_view(&self) -> Option<El<'_>> {
        let (doc, viewer) = self.front()?;
        let hints = viewer.hints();
        const MOST: usize = 8;
        let mut list = Column::new().spacing(2);
        for hint in hints
            .iter()
            .filter(|h| h.label.starts_with(&self.typed))
            .take(MOST)
        {
            let (to, ink) = match &hint.target {
                Target::Page(to) => (format!("page {}", doc.page_name(to.page)), Ink::Subtle),
                Target::Web(address) => (address.clone(), Ink::Foam),
                Target::Refused(to) => (format!("{to}  not opened from here"), Ink::Love),
                Target::Nowhere => continue,
            };
            let words = viewer.text(hint.page).and_then(|t| {
                let (x, y) = (
                    (hint.rect.left + hint.rect.right) / 2.,
                    (hint.rect.top + hint.rect.bottom) / 2.,
                );
                let from = t.position_at(hint.rect.left + 1., y)?;
                let to = t.position_at(hint.rect.right - 1., y).filter(|to| *to > from)?;
                t.char_at(x, y)?;
                Some(engine::one_line(&t.text(from..to), 40))
            });
            let line = row![
                container(text(Role::Body, hint.label.clone()).ink(Ink::Base))
                    .padding([0, 4])
                    .style(|_| tint(Ink::Gold)),
                say(words.unwrap_or_default(), Ink::Text),
                text(Role::Body, to).ink(ink).truncate().width(Length::Fill),
            ]
            .spacing(10);
            list = list.push(line);
        }
        if hints.len() > MOST {
            list = list.push(say(format!("and {} more", hints.len() - MOST), Ink::Muted));
        }
        Some(sheet(list))
    }

    /// The field at the bottom: a label, what is typed, and what comes after it.
    fn field<'a>(
        &self,
        label: &'static str,
        ink: Ink,
        value: &str,
        change: impl FnOnce(TextInput<'a, Message>) -> TextInput<'a, Message>,
    ) -> Row<'a, Message> {
        let input = TextInput::new(value)
            .boxed()
            .id(FIELD)
            .on_input(|s| Message::Typed(Zeroizing::new(s)))
            .on_submit(Message::Submit)
            .width(Length::Fixed((self.size.width * 0.4).clamp(200., 460.)));
        row![say(label, ink), change(input)]
            .spacing(12)
            .align_y(Alignment::Center)
    }

    fn password_view<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let wrong = doc.wrong;
        let mut first = self.field("password", Ink::Gold, &doc.password, |i| i.secret().bad(wrong));
        if wrong {
            first = first.push(say("wrong password, try again", Ink::Love));
        }
        let hints = [("enter", "open"), ("esc", "close the file")];
        let second = row![
            keys_row(owned(&hints), self.size.width),
            dot(),
            say("asked each time, never kept", Ink::Muted),
        ]
        .spacing(6);
        let mut all = Column::new();
        if wrong {
            all = all.push(container(space().width(Length::Fill).height(2)).style(|_| tint(Ink::Love)));
        }
        all.push(sheet(column![first, second].spacing(6))).into()
    }

    fn prompt_view<'a>(&'a self, prompt: &'a Prompt) -> El<'a> {
        let room = self.size.width - 2. * SIDE;
        match prompt {
            Prompt::Find(words) => {
                let find = self.viewer().and_then(Viewer::find);
                let mut first = self.field("find", Ink::Gold, words, |i| i.max_len(200));
                let toggle = |label: &'static str, on: bool, message: Message| {
                    card(label, haiiro_iced::chip(label, on)).on_press(message)
                };
                first = first
                    .push(toggle("case", self.options.match_case, Message::Case))
                    .push(toggle("whole word", self.options.whole_words, Message::Word));
                if let Some(find) = find {
                    let so_far = if find.is_done() { "" } else { "…" };
                    let words = match (find.total(), find.at().and_then(|h| find.row_of(h))) {
                        (0, _) if !find.is_done() => "looking…".to_owned(),
                        (0, _) => "not in this file".to_owned(),
                        (total, Some(row)) => format!("{} of {total}{so_far}", row + 1),
                        (total, None) => format!("{total}{so_far}"),
                    };
                    first = first.push(say(words, Ink::Gold));
                }
                let mut keys = self.hints(&[("find", &["next 1", "next -1"], "next, previous")]);
                keys.push(("enter".into(), "keep the marks and read on".into()));
                keys.extend(self.hints(&[("find", &["escape"], "clear")]));
                sheet(column![first.wrap().vertical_spacing(6), keys_row(keys, room)].spacing(6))
            }
            Prompt::Save { name, error, saving } => {
                let mut first = self.field("save a copy as", Ink::Gold, name, |i| i.bad(error.is_some()));
                if *saving {
                    first = first.push(say("writing…", Ink::Muted));
                } else if let Some(error) = error {
                    first = first.push(
                        text(Role::Body, error.clone())
                            .ink(Ink::Love)
                            .truncate()
                            .width(Length::Fill),
                    );
                }
                let hints = [("enter", "save"), ("esc", "don't")];
                let second = row![
                    keys_row(owned(&hints), room),
                    dot(),
                    say("beside the file, or type a path", Ink::Muted),
                ]
                .spacing(6);
                sheet(column![first, second].spacing(6))
            }
            Prompt::Note { words, .. } => {
                let wide = Length::Fixed((self.size.width - 120.).clamp(200., 900.));
                let first = self.field("note", Ink::Iris, words, |i| i.width(wide));
                let hints = [("enter", "keep it"), ("esc", "leave it as it was")];
                sheet(column![first, keys_row(owned(&hints), room)].spacing(6))
            }
            Prompt::Field {
                value,
                secret,
                lines,
                longest,
                ..
            } => {
                let name = self
                    .viewer()
                    .and_then(Viewer::field)
                    .map(|(_, f)| f.title().to_owned());
                let name = engine::one_line(&name.unwrap_or_default(), 40);
                let wide = Length::Fixed((self.size.width * 0.5).clamp(200., 640.));
                let mut input = if *lines {
                    TextInput::area(value, 4)
                } else {
                    TextInput::new(value).boxed().on_submit(Message::Submit)
                }
                .id(FIELD)
                .width(wide)
                .on_input(|s| Message::Typed(Zeroizing::new(s)));
                if *secret {
                    input = input.secret();
                }
                if let Some(longest) = longest {
                    input = input.max_len(*longest);
                }
                let first = row![say(name, Ink::Gold), input]
                    .spacing(12)
                    .align_y(Alignment::Center);
                let hints: &[(&str, &str)] = if *lines {
                    // enter is a new line there
                    &[
                        ("tab", "fill it in, and on to the next"),
                        ("esc", "leave it as it was"),
                    ]
                } else {
                    &[
                        ("enter", "fill it in"),
                        ("tab", "and on to the next"),
                        ("esc", "leave it as it was"),
                    ]
                };
                sheet(column![first.wrap().vertical_spacing(6), keys_row(owned(hints), room)].spacing(6))
            }
            Prompt::Pick {
                options, at, many, ..
            } => self.pick_view(options, *at, *many),
            Prompt::Address(address) => self.address_view(address),
        }
    }

    /// Where a link leads. The person decides by this, so nothing of it is cut off in silence: the
    /// site's name is shown whole, broken wherever a line ends, and the address can be scrolled.
    fn address_view<'a>(&'a self, address: &'a str) -> El<'a> {
        let room = self.size.width - 2. * SIDE;
        let line = Role::Body.line_box();
        // the scrollbar takes some
        let cols = ((room - 16.) / width(Role::Body, 1)).max(8.) as usize;
        let site = engine::site_of(address).map(|site| {
            // the end of the name says whose it is
            let end = site.len() - owner(site).len();
            let mut at = 0;
            let lines = wrapped(site, cols, 0, usize::MAX).into_iter().map(|words| {
                let before = end.saturating_sub(at).min(words.len());
                at += words.len();
                let (before, after) = words.split_at(before);
                rich([
                    seg(before.to_owned(), Ink::Muted),
                    seg(after.to_owned(), Ink::Gold),
                ])
            });
            Column::with_children(lines)
        });
        let lines = wrapped(address, cols, 0, usize::MAX);
        let tall = lines.len() as f32 * line;
        let whole = lines
            .into_iter()
            .map(|words| text(Role::Body, words).ink(Ink::Foam).into());
        let names = site.as_ref().map_or(0., |_| {
            line * (1.
                + wrapped(engine::site_of(address).unwrap_or_default(), cols, 0, usize::MAX).len() as f32)
        });
        let left = (self.size.height - names - 8. * line).clamp(line, 8. * line);
        let hints = [
            ("enter", "open it in the browser"),
            ("y", "copy it"),
            ("esc", "don't"),
        ];
        let buttons = row![
            InkButton::new("open").pine().on_press(Message::Answer(true)),
            InkButton::new("don't").muted().on_press(Message::Answer(false)),
            keys_row(owned(&hints), room - 160.),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let mut all = Column::new().spacing(6);
        all = match site {
            Some(site) => all
                .push(say("This link leaves the file. It goes to this site:", Ink::Text))
                .push(site)
                .push(say("at this address:", Ink::Text)),
            None => all.push(say("This link leaves the file. It goes to:", Ink::Text)),
        };
        let whole = Column::with_children(whole).width(Length::Fill);
        sheet(all.push(scroll(whole).height(tall.min(left))).push(buttons))
    }

    fn pick_view<'a>(&'a self, options: &'a Choices, at: usize, many: bool) -> El<'a> {
        let chosen: Vec<u32> = match self.viewer().and_then(Viewer::field) {
            Some((_, field)) => match &field.kind {
                FieldKind::List { chosen, .. } => chosen.clone(),
                _ => vec![],
            },
            None => vec![],
        };
        let from = at
            .saturating_sub(PICKS / 2)
            .min(options.len().saturating_sub(PICKS));
        let rows = options
            .iter()
            .enumerate()
            .skip(from)
            .take(PICKS)
            .map(|(i, option)| {
                let on = i == at;
                let taken = chosen.contains(&(i as u32));
                let words = row![
                    text(Role::Body, if on { "»" } else { " " }).ink(Ink::Rose),
                    text(Role::Body, engine::one_line(option, 200))
                        .ink(if taken { Ink::Foam } else { Ink::Text })
                        .truncate()
                        .width(Length::Fill),
                ]
                .spacing(8);
                let line = container(words)
                    .padding([2, 6])
                    .style(move |_| if on { tint(Ink::HighlightMed) } else { plain() });
                (i, card(("option", i), line).on_press(Message::Picked(i)).into())
            });
        let hints = [
            ("j k", "move"),
            (
                "enter",
                if many {
                    "take it, or leave it out"
                } else {
                    "take it"
                },
            ),
            ("esc", "done"),
        ];
        let count = format!("{} of {}", (at + 1).min(options.len()), options.len());
        let foot = row![
            keys_row(owned(&hints), self.size.width - 160.),
            say(count, Ink::Muted)
        ]
        .spacing(12);
        sheet(column![by_id(rows).width(Length::Fill), foot].spacing(6))
    }

    // ---- the status line ----

    /// "4 · the pines": the chapter that is read.
    fn chapter_words(&self, doc: &Doc) -> Option<String> {
        let outline = doc.viewer.as_ref()?.outline()?;
        let mut at = doc.chapter?;
        // the one at the top level around it
        while outline[at].depth > 0 {
            at = (0..at).rev().find(|i| outline[*i].depth < outline[at].depth)?;
        }
        Some(engine::one_line(&outline[at].title, 40))
    }

    fn status_view<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let locked = self.is_locked();
        let (mode, ink) = match (&self.prompt, self.mode) {
            _ if locked => ("LOCK", Ink::Muted),
            (Some(Prompt::Find(_)), _) => ("FIND", Ink::Pine),
            (_, Mode::Read | Mode::Rail) => ("READ", Ink::Pine),
            (_, Mode::Select) => ("VIS", Ink::Iris),
            (_, Mode::Link) => ("LINK", Ink::Gold),
            (_, Mode::Note(_)) => ("NOTE", Ink::Gold),
            (_, Mode::Form) => ("FORM", Ink::Gold),
        };
        let chip = container(text(Role::Body, mode).ink(ink.on()))
            .padding([1, 8])
            .style(move |_| tint(ink));

        let mut left: Vec<Seg> = vec![];
        let mut position = "—".to_owned();
        if locked {
            left.push(seg(doc.file_name(), Ink::Text));
            left.push(seg(format!("  {}", megabytes(doc.bytes)), Ink::Subtle));
        } else if let Some(viewer) = doc.open() {
            position = position_words(doc, viewer);
            if let Some(chapter) = self.chapter_words(doc) {
                left.push(seg(chapter, Ink::Text));
                left.push(seg("  ", Ink::Text));
            }
            left.extend(self.status_words(doc, viewer));
        }
        let left_cells: usize = left.iter().map(|s| haiiro_iced::text::cells(&s.text)).sum();
        let room = self.size.width
            - 2. * SIDE
            - (mode.len() + left_cells + haiiro_iced::text::cells(&position)) as f32 * 8.
            - 80.;

        let right: El<'a> = if let Some(notice) = &self.notice {
            text(Role::Body, notice.text.clone())
                .ink(notice.ink)
                .truncate()
                .right()
                .width(Length::Fill)
                .into()
        } else if self.is_waiting() {
            say(self.waiting_words(), Ink::Gold)
        } else {
            keys_row(self.status_hints(viewer_has_form(doc)), room).into()
        };
        let line = row![
            chip,
            container(rich(left)).height(20).clip(true),
            container(right).align_right(Length::Fill).height(20).clip(true),
            say(position, Ink::Text),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        container(line)
            .height(STATUS)
            .padding([0., SIDE])
            .align_y(Alignment::Center)
            .into()
    }

    /// A key was pressed that wants more.
    fn is_waiting(&self) -> bool {
        !self.count.is_empty() || !self.pending.is_empty() || self.letter.is_some() || !self.typed.is_empty()
    }

    fn waiting_words(&self) -> String {
        if let Some(sets) = self.letter {
            let words = if sets {
                "a letter for the mark…"
            } else {
                "a mark's letter…"
            };
            return words.to_owned();
        }
        if !self.count.is_empty() {
            let key = self.key("read", "goto").unwrap_or_default();
            return format!("{} … {key} goes to that page", self.count);
        }
        if !self.typed.is_empty() {
            return format!("{} …", self.typed);
        }
        let keys: Vec<String> = self
            .pending
            .iter()
            .map(|k| super::keys::cap(&k.to_string()))
            .collect();
        format!("{} …", keys.join(" "))
    }

    fn status_words(&self, doc: &Doc, viewer: &Viewer) -> Vec<Seg> {
        let page = viewer.page();
        if matches!(self.prompt, Some(Prompt::Find(_))) {
            let pages = viewer.find().map_or(0, |f| f.pages());
            let s = if pages == 1 { " has it" } else { "s have it" };
            return vec![seg(format!("{pages} page{s}"), Ink::Subtle)];
        }
        match self.mode {
            Mode::Select => {
                if let Some((chars, lines)) = viewer.selected_size().filter(|(c, _)| *c > 0) {
                    let s = |n: usize| if n == 1 { "" } else { "s" };
                    let words = format!("{chars} character{} · {lines} line{}", s(chars), s(lines));
                    return vec![seg(words, Ink::Iris)];
                }
                let words = if self.anchored {
                    "nothing marked yet"
                } else {
                    "move to where it begins"
                };
                return vec![seg(words, Ink::Subtle)];
            }
            Mode::Link => {
                let n = viewer.hints().len();
                let s = if n == 1 { "" } else { "s" };
                return vec![seg(format!("{n} link{s} here"), Ink::Subtle)];
            }
            Mode::Note(_) => {
                let n = doc.notes.iter().filter(|n| n.page == page && !n.lost).count();
                return vec![seg(format!("{n} on this page"), Ink::Subtle)];
            }
            Mode::Form => {
                let Some((_, field)) = viewer.field() else {
                    return vec![];
                };
                let name = engine::one_line(field.title(), 40);
                let (filled, all) = viewer.filled();
                return vec![
                    seg(name, Ink::Text),
                    seg(format!("  {filled} of {all} filled"), Ink::Subtle),
                ];
            }
            Mode::Read | Mode::Rail => {}
        }
        if viewer.broken(page).is_some() {
            let n = viewer.broken_pages();
            let s = if n == 1 { "" } else { "s" };
            return vec![seg(format!("{n} page{s} can't be drawn"), Ink::Love)];
        }
        if let Some(find) = viewer.find() {
            if find.is_done() && find.total() == 0 {
                let words = engine::one_line(&find.text, 30);
                return vec![seg(format!("{words} isn't in this file"), Ink::Gold)];
            }
            let row = find.at().and_then(|h| find.row_of(h)).map_or(0, |r| r + 1);
            return vec![seg(
                format!(
                    "{row} of {} for {}",
                    find.total(),
                    engine::one_line(&find.text, 30)
                ),
                Ink::Gold,
            )];
        }
        vec![seg(look_words(viewer.look(), viewer.zoom()), Ink::Subtle)]
    }

    fn status_hints(&self, form: bool) -> Vec<(String, String)> {
        if self.is_locked() || self.prompt.is_some() {
            return vec![];
        }
        match self.mode {
            Mode::Rail => {
                let tab = self.doc().map(Doc::tab);
                let mut all = self.hints(&[
                    ("rail", &["arrow 1", "arrow -1"], "move"),
                    ("rail", &["go"], "go there"),
                    ("rail", &["go --stay"], "look, and stay"),
                ]);
                let more: (&str, &[&str], &str) = match tab {
                    Some(Tab::Contents) => ("rail", &["unfold -1", "unfold 1"], "fold"),
                    Some(Tab::Pages) => ("rail", &["unfold -1", "unfold 1"], "one page"),
                    Some(Tab::Notes) => ("rail", &["remove"], "remove"),
                    _ => ("rail", &["find"], "change it"),
                };
                all.extend(self.hints(&[more]));
                all.extend(self.hints(&[("rail", &["escape"], "the page")]));
                all
            }
            Mode::Select => self.hints(&[("select", &["escape"], "done")]),
            Mode::Link => self.hints(&[
                ("link", &["back"], "back to here afterwards"),
                ("link", &["escape"], "none"),
            ]),
            Mode::Note(_) => self.hints(&[
                ("note", &["rail notes"], "the list"),
                ("note", &["next 1", "next -1"], "next, previous"),
                ("note", &["note"], "edit"),
                ("note", &["escape"], "close it"),
            ]),
            Mode::Form => self.hints(&[
                ("form", &["field 1"], "next field"),
                ("form", &["tick"], "tick"),
                ("form", &["pick"], "fill in"),
                ("form", &["save"], "save a filled copy"),
                ("form", &["print"], "print"),
                ("form", &["escape"], "back to reading"),
            ]),
            Mode::Read if self.viewer().is_none() => {
                let mut all = self.hints(&[("read", &["close"], "close it")]);
                if self.docs.len() > 1 {
                    all.extend(self.hints(&[("read", &["tab 1"], "the next file")]));
                }
                all
            }
            Mode::Read if self.is_finding() => self.hints(&[
                ("read", &["next 1", "next -1"], "next, previous"),
                ("read", &["find"], "change it"),
                ("read", &["escape"], "clear"),
            ]),
            Mode::Read => {
                let mut all = vec![];
                if form {
                    all.extend(self.hints(&[("read", &["fill"], "fill in the form")]));
                }
                all.extend(self.hints(&[
                    ("read", &["scroll 1", "scroll -1"], "scroll"),
                    ("read", &["screen 1", "screen -1"], "a screen"),
                    ("read", &["rail contents"], "contents"),
                    ("read", &["find"], "find"),
                    ("read", &["pairs"], "two-up"),
                ]));
                // this one is there whatever else fits
                let help = self.hints(&[("read", &["help"], "every key")]);
                all.splice(all.len().min(1)..all.len().min(1), help);
                all
            }
        }
    }

    // ---- every key ----

    fn help_view(&self) -> El<'_> {
        type Line = (&'static str, &'static [&'static str], &'static str);
        const COLUMNS: [(&str, &[Line]); 4] = [
            (
                "moving",
                &[
                    ("read", &["scroll 1", "scroll -1"], "scroll"),
                    ("read", &["screen 1", "screen -1"], "a screen"),
                    ("read", &["screen 0.5", "screen -0.5"], "half a screen"),
                    ("read", &["turn -1", "turn 1"], "previous, next page"),
                    ("read", &["goto first", "goto"], "first, last page"),
                    ("read", &["goto"], "after a number: that page"),
                    ("read", &["back", "forward"], "back from a jump, forward"),
                    ("read", &["mark"], "set a mark, then a letter"),
                    ("read", &["jump"], "go to a mark"),
                    ("read", &["rail contents"], "the contents"),
                    ("read", &["rail pages"], "the pages, small"),
                ],
            ),
            (
                "the view",
                &[
                    ("read", &["zoom 1", "zoom -1"], "zoom"),
                    ("read", &["fit width"], "fit the width"),
                    ("read", &["fit page"], "fit the page"),
                    ("read", &["fit actual"], "the paper's own size"),
                    ("read", &["pairs"], "two pages side by side"),
                    ("read", &["continuous"], "one column, or page by page"),
                    ("read", &["rotate 1", "rotate -1"], "rotate"),
                    ("read", &["dark"], "dark pages"),
                    ("read", &["fullscreen"], "fullscreen"),
                    ("read", &["facts"], "the facts"),
                ],
            ),
            (
                "find and select",
                &[
                    ("read", &["find"], "find"),
                    ("read", &["next 1", "next -1"], "next, previous match"),
                    ("read", &["select"], "select text"),
                    ("read", &["select all"], "all of the page"),
                    ("read", &["copy"], "copy"),
                    ("read", &["highlight"], "highlight"),
                    ("select", &["note"], "write a note on it"),
                    ("read", &["rail notes"], "the notes"),
                    ("read", &["links"], "follow a link"),
                ],
            ),
            (
                "the file",
                &[
                    ("read", &["fill"], "fill in the form"),
                    ("read", &["save"], "save a copy with all of it"),
                    ("read", &["print"], "print"),
                    ("read", &["open_with"], "open with..."),
                    ("read", &["reveal"], "show it in the file manager"),
                    ("read", &["tab 1", "tab -1"], "next, previous open file"),
                    ("read", &["close"], "close"),
                    ("read", &["quit"], "close every file"),
                    ("read", &["help"], "this"),
                ],
            ),
        ];
        let wide = self.size.width - 2. * SIDE;
        let per_row = if wide >= 1080. {
            4
        } else if wide >= 560. {
            2
        } else {
            1
        };
        let mut all = Column::new().spacing(14);
        for part in COLUMNS.chunks(per_row) {
            let mut row = Row::new().spacing(24);
            for (name, lines) in part {
                let mut column = Column::new().spacing(3).width(Length::Fill);
                column = column.push(text(Role::Label, *name).ink(Ink::Muted));
                for (section, runs, words) in *lines {
                    let Some((keys, words)) = self.does(section, runs, words) else {
                        continue;
                    };
                    let line = row![
                        text(Role::Body, keys).ink(Ink::Gold).width(80),
                        text(Role::Body, words).truncate().width(Length::Fill),
                    ];
                    column = column.push(line.spacing(6));
                }
                row = row.push(column);
            }
            all = all.push(row);
        }
        // the longest column, for each row of them
        let lines = 11 * 4usize.div_ceil(per_row);
        let tall = (lines as f32 * 23. + 40.).min(self.size.height - 100.);
        opaque(
            column![
                container(space().width(Length::Fill).height(2)).style(|_| tint(Ink::Pine)),
                container(scroll(container(all).padding(padding::right(12))).height(tall))
                    .width(Length::Fill)
                    .padding([12., SIDE])
                    .style(|_| tint(Ink::Overlay)),
            ]
            .width(Length::Fill),
        )
    }

    // ---- without a file ----

    fn recent_view(&self) -> El<'_> {
        let rows = self.recent.iter().enumerate().map(|(i, entry)| {
            let on = i == self.recent_at;
            let (folder, name) = names(&entry.path, &self.dirs.home);
            let words = rich([seg(folder, Ink::Subtle), seg(name, Ink::Text)]);
            let line = row![
                text(Role::Body, if on { "»" } else { " " })
                    .ink(Ink::Rose)
                    .width(8),
                container(words).width(Length::Fill).height(20).clip(true),
                say(format!("page {}", entry.place.page + 1), Ink::Muted),
                say(when::day(entry.read, now()), Ink::Muted),
            ]
            .spacing(12);
            let line = container(line)
                .padding([3, 8])
                .style(move |_| if on { tint(Ink::Overlay) } else { plain() });
            let row: El<'_> = card(&entry.id, line).on_press(Message::OpenRecent(i)).into();
            (entry.id.clone(), row)
        });
        let head = row![
            say("@", Ink::Love),
            say("what you read last", Ink::Text),
            say("»", Ink::Rose)
        ]
        .spacing(8);
        let middle: El<'_> = if self.recent.is_empty() {
            message(
                None,
                "Nothing is open.".into(),
                vec!["Open a PDF from Satchel, or drop one on this window. It comes back here, where you stopped.".into()],
                vec![],
            )
        } else {
            scroll(container(by_id(rows).width(Length::Fill)).padding(8))
                .height(Length::Fill)
                .into()
        };
        let hints = if self.recent.is_empty() {
            self.hints(&[("rail", &["escape"], "close")])
        } else {
            self.hints(&[
                ("rail", &["arrow 1", "arrow -1"], "move"),
                ("rail", &["go"], "open"),
                ("rail", &["escape"], "close"),
            ])
        };
        let status = container(keys_row(hints, self.size.width - 40.))
            .align_right(Length::Fill)
            .height(STATUS)
            .padding([0., SIDE])
            .align_y(Alignment::Center);
        container(column![
            container(head)
                .height(HEADER)
                .padding([0., SIDE])
                .align_y(Alignment::Center),
            hline(),
            container(middle).height(Length::Fill),
            hline(),
            status,
        ])
        .style(|_| tint(Ink::Surface))
        .into()
    }

    // ---- by pad ----

    fn pad_view<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let kind = self.pad.on.unwrap_or_default();
        let mut parts = Row::new().push(self.page_area(doc));
        if self.mode == Mode::Form {
            parts = parts.push(vline()).push(self.form_pane(doc));
        } else if self.facts {
            parts = parts.push(vline()).push(self.facts_pane(doc));
        } else if let Some(line) = self.line_view(doc) {
            parts = parts.push(line);
        }
        let mut over = stack![parts];
        if let Some(bottom) = self.bottom().filter(|_| self.mode != Mode::Link) {
            over = over.push(
                container(bottom)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(alignment::Vertical::Bottom),
            );
        }
        if matches!(
            &self.pad.pane,
            Some(Pane::Contents | Pane::Actions(_) | Pane::Digits(..))
        ) {
            over = over.push(
                haiiro_iced::dither::veil(true)
                    .width(Length::Fill)
                    .height(Length::Fill),
            );
        }
        match &self.pad.pane {
            Some(Pane::Contents) => over = over.push(self.pad_contents_view(doc)),
            Some(Pane::Actions(at)) => over = over.push(self.pad_actions_view(*at)),
            Some(Pane::Digits(digits, at)) => over = over.push(self.pad_digits_view(doc, digits, *at)),
            Some(Pane::Links(at)) => {
                if let Some(viewer) = doc.open()
                    && let Some(hint) = viewer.hints().get(*at)
                {
                    let on = viewer.rect_on_stage(hint.page, hint.rect);
                    let on = draw::expand(on, 4.);
                    let ring =
                        container(space().width(on.width).height(on.height)).style(|_| container::Style {
                            border: Border {
                                color: Ink::Rose.color(),
                                width: 3.,
                                radius: 0.into(),
                            },
                            ..container::Style::default()
                        });
                    over = over.push(container(ring).padding(Padding {
                        left: on.x.max(0.),
                        top: on.y.max(0.),
                        ..Padding::ZERO
                    }));
                }
            }
            None => {}
        }
        let mut window = Column::new().push(over.height(Length::Fill));
        if self.pad.hints_shown() || self.prompt.is_some() || self.is_locked() || self.notice.is_some() {
            window = window.push(self.pad_strip(doc, kind));
        }
        container(window).style(|_| tint(Ink::Surface)).into()
    }

    fn pad_strip<'a>(&'a self, doc: &'a Doc, kind: haiiro_iced::pad::Kind) -> El<'a> {
        let acts = haiiro_iced::pad::Actions::new();
        let acts = match (&self.pad.pane, &self.prompt, self.mode) {
            _ if self.is_locked() => acts.a("open").b("close the file"),
            (_, Some(Prompt::Address(_)), _) => acts.a("open it in the browser").b("don't"),
            (_, Some(Prompt::Pick { .. }), _) => acts.moves("move").a("take it").b("done"),
            (_, Some(_), _) => acts.a("done").b("leave it"),
            (Some(Pane::Contents), ..) => acts
                .tabs("lists")
                .moves("move, fold")
                .a("go there")
                .y("actions")
                .b("back to the page"),
            (Some(Pane::Actions(_)), ..) => acts
                .a("choose")
                .moves("change a setting in place")
                .b("back to the page"),
            (Some(Pane::Digits(..)), ..) => acts.moves("change the digit, next digit").a("go").b("back"),
            (Some(Pane::Links(_)), ..) => acts.moves("next link").a("follow it").b("none"),
            (None, _, Mode::Form) => acts
                .moves("next field")
                .a("fill in")
                .x("save a copy")
                .b("back to reading"),
            (None, _, Mode::Note(_)) => acts.a("edit").b("close it"),
            _ => acts
                .moves("scroll")
                .tabs("a page")
                .triggers("zoom")
                .a("links")
                .x("contents")
                .y("actions")
                .b("close"),
        };
        let mut left = vec![seg(engine::one_line(&doc.file_name(), 32), Ink::Text)];
        if let Some(viewer) = doc.open() {
            let words = format!("  {} of {}", doc.page_name(viewer.page()), viewer.page_count());
            left.push(seg(words, Ink::Subtle));
            let chapter = doc
                .chapter
                .zip(viewer.outline())
                .and_then(|(at, all)| all.get(at));
            if let Some(chapter) = chapter {
                let title = engine::one_line(&chapter.title, 32);
                left.push(seg(format!(" · {title}"), Ink::Subtle));
            }
        }
        let right: El<'a> = match &self.notice {
            Some(notice) => text(Role::Body, notice.text.clone())
                .ink(notice.ink)
                .truncate()
                .into(),
            None => hints(&acts, kind),
        };
        let line = row![
            container(rich(left)).height(20).clip(true),
            container(right).align_right(Length::Fill).clip(true),
        ]
        .spacing(24)
        .align_y(Alignment::Center);
        container(line)
            .height(52)
            .padding([0, 24])
            .align_y(Alignment::Center)
            .style(|_| tint(Ink::Surface))
            .into()
    }

    fn pad_window<'a>(&self, content: impl Into<El<'a>>, label: String, wide: f32) -> El<'a> {
        let window = haiiro_iced::Frame::new()
            .label(label)
            .width(Length::Fill)
            .push(content);
        let window = container(window).width(wide.min(self.size.width - 32.));
        center(opaque(window)).padding(16).into()
    }

    fn pad_contents_view<'a>(&'a self, doc: &'a Doc) -> El<'a> {
        let wide: f32 = 640.;
        let tall = (self.size.height - 160.).clamp(200., 720.);
        let list = container(self.rail_view(doc, wide.min(self.size.width - 32.) - 40.)).height(tall);
        self.pad_window(list, format!("lectern: {}", doc.file_name()), wide)
    }

    fn pad_actions_view(&self, at: usize) -> El<'_> {
        let rows = self
            .pad_actions()
            .into_iter()
            .enumerate()
            .map(|(i, (act, beside))| {
                let words = if act == Act::Page {
                    "go to a page"
                } else {
                    act.words()
                };
                let line = row![
                    text(Role::ValueLg, words).width(Length::Fill),
                    caption(beside).ink(Ink::Muted),
                ]
                .align_y(Alignment::Center);
                let line = container(line).padding([8, 16]).width(Length::Fill);
                let part = item(format!("act-{i}"), line)
                    .on_a(Message::PadAct(i))
                    .focused(i == at)
                    .look(haiiro_iced::pad::Look::Row);
                (i, part.into())
            });
        self.pad_window(by_id(rows).width(Length::Fill), "lectern: actions".into(), 520.)
    }

    fn pad_digits_view<'a>(&'a self, doc: &'a Doc, digits: &[u8], at: usize) -> El<'a> {
        let count = doc.viewer.as_ref().map_or(1, Viewer::page_count);
        let boxes = digits.iter().enumerate().map(|(i, digit)| -> El<'a> {
            let on = i == at;
            let ink = if on { Ink::Text } else { Ink::Muted };
            let digit = column![
                text(Role::Body, "▲").ink(ink),
                text(Role::Nav, digit.to_string()),
                text(Role::Body, "▼").ink(ink),
            ]
            .spacing(6)
            .align_x(Alignment::Center);
            container(digit)
                .center_x(64)
                .padding([10, 0])
                .style(move |_| container::Style {
                    border: Border {
                        color: if on { Ink::Rose } else { Ink::InkHairline }.color(),
                        width: if on { 2. } else { 1. },
                        radius: 0.into(),
                    },
                    ..tint(if on { Ink::Overlay } else { Ink::Base })
                })
                .into()
        });
        let named = super::pad::named(digits, count);
        let words = match named {
            Some(page) => {
                let outline = doc.viewer.as_ref().and_then(Viewer::outline);
                let at = super::chapter(outline, page - 1);
                let name = at.and_then(|i| Some(engine::one_line(&outline?.get(i)?.title, 40)));
                (name.unwrap_or_else(|| format!("page {page}")), Ink::Foam)
            }
            None => (format!("the last page is {count}"), Ink::Gold),
        };
        let line = Row::with_children(boxes)
            .push(say(format!("of {count}"), Ink::Subtle))
            .spacing(12)
            .align_y(Alignment::Center);
        let all = column![line, say(words.0, words.1)]
            .spacing(16)
            .padding(16)
            .width(Length::Fill)
            .align_x(Alignment::Center);
        self.pad_window(all, "lectern: go to a page".into(), 520.)
    }
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, w)| ((*k).to_owned(), (*w).to_owned()))
        .collect()
}

fn viewer_has_form(doc: &Doc) -> bool {
    doc.open().is_some_and(Viewer::is_fillable)
}

/// "148/312", or both pages of a pair.
fn position_words(doc: &Doc, viewer: &Viewer) -> String {
    let shown = viewer.shown_pages();
    let first = doc.page_name(shown.start);
    let last = shown.end.saturating_sub(1);
    if last > shown.start {
        return format!("{first}—{}/{}", doc.page_name(last), viewer.page_count());
    }
    format!("{first}/{}", viewer.page_count())
}

/// What is in a field, for the list of them.
fn value_words(field: &Field) -> (String, Ink) {
    let some = |value: &str| match value.trim() {
        "" => ("empty".to_owned(), Ink::Subtle),
        value => (engine::one_line(value, 60), Ink::Text),
    };
    match &field.kind {
        FieldKind::Text {
            value, secret: true, ..
        } => some(&"•".repeat(value.chars().count().min(12))),
        FieldKind::Text { value, .. } | FieldKind::Choice { value, .. } => some(value),
        FieldKind::Check { on } => (if *on { "yes" } else { "no" }.to_owned(), Ink::Text),
        FieldKind::Radio { on: true, value } => some(value),
        FieldKind::Radio { .. } => some(""),
        FieldKind::List { options, chosen, .. } => {
            let all: Vec<&str> = chosen.iter().filter_map(|c| options.get(*c)).collect();
            some(&all.join(", "))
        }
        FieldKind::Button | FieldKind::Signature => some(""),
    }
}
