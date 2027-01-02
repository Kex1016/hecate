//! Drawing Settings › privacy: "in use now" over the apps and what the chosen one may, and under
//! them the clipboard's history and the recent files. A question covers the page until it is
//! answered.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, LINE, Role};
use haiiro_iced::{Ink, InkButton, by_id, caption, deco, draw, scroll, segmented, spin, text};
use iced::advanced::widget::Id;
use iced::advanced::widget::operation::{Operation, Outcome, Scrollable, scrollable::AbsoluteOffset};
use iced::widget::{Column, Space, column, container, row, stack};
use iced::{Alignment, Element, Length, Padding, Rectangle, Task, Vector};

use super::super::PAGE_SCROLL;
use super::super::view::PAGE_CURSOR;
use super::apps::{Act, App, Grant, Holds};
use super::*;
use crate::panels::bar::fmt::{self, Now};

/// The ids every page has, so that entering the page shows the row the keys were left on.
const SCROLL: &str = PAGE_SCROLL;
const CURSOR: &str = PAGE_CURSOR;

/// The list of apps.
const LIST: f32 = 280.;
/// The columns of what an app may: the words, since when, the key.
const MAY: f32 = 180.;
const SINCE: f32 = 64.;
const KEY: f32 = 88.;

type El<'a> = Element<'a, Msg>;

pub fn page<'a>(s: &'a State, settings: &'a Settings, ctx: &'a Ctx) -> El<'a> {
    let apps = s.apps(ctx);
    let uses = s.uses(ctx);
    let at = s.at(uses.len(), &apps);
    let lit = |c: Cursor| at == c && has_keys(settings);

    // Each part has its place whatever the others show, and the lines go by id: programs come and
    // go while a button is held down.
    let mut all = Column::new().width(Length::Fill).push(match &s.error {
        Some(e) => narrate(e.clone(), true),
        None => Space::new().into(),
    });
    all = all.push(head(
        "in use now",
        Some("the bar shows the same marks".into()),
        true,
    ));
    if uses.is_empty() {
        all = all.push(hair(
            text(Role::Body, "Nothing listens, watches or records right now.")
                .ink(Ink::Subtle)
                .wrap()
                .width(Length::Fill),
        ));
    } else {
        let lines = uses.into_iter().enumerate().map(|(i, line)| {
            let here = at == Cursor::Use(i);
            let id = line.id();
            (id, marked(here, lit(Cursor::Use(i)), line.view(false, Msg::End)))
        });
        all = all.push(by_id(lines).width(Length::Fill));
    }

    let held: El<'a> = match &s.known {
        None => narrate("Asking what apps were allowed.".into(), false),
        Some(Err(e)) => narrate(format!("What apps were allowed can't be read: {e}"), true),
        Some(Ok(known)) => {
            let mut block = Column::new().width(Length::Fill);
            if let Some(why) = &known.partial {
                block = block.push(narrate(
                    format!(
                        "Crossroads can't be asked, so remembered shares and shortcuts may be missing: {why}"
                    ),
                    true,
                ));
            }
            let chosen = s.chosen(&apps);
            let left = list(s, &apps, chosen, at, settings);
            let right = chosen.map(|a| detail(a, at, settings));
            // with larger text the two don't fit side by side
            let cols: El<'a> = if large() {
                column![left].push(right).spacing(14.).into()
            } else {
                let mut cols = row![container(left).width(LIST)].spacing(28.);
                if let Some(right) = right {
                    cols = cols.push(container(right).width(Length::Fill));
                }
                cols.into()
            };
            block.push(cols).into()
        }
    };
    all = all
        .push(container(held).padding(Padding::ZERO.top(10.)))
        .push(clipboard(s, settings, at))
        .push(recent(s, settings, at));

    let body: El<'a> = scroll(container(all).padding(Padding {
        right: 10.,
        ..Padding::ZERO
    }))
    .id(SCROLL)
    .height(Length::Fill)
    .into();
    match &s.ask {
        Some(ask) => stack![body, question(ask)].height(Length::Fill).into(),
        None => body,
    }
}

/// Larger text: the page is narrow, so what stands side by side goes one under the other.
fn large() -> bool {
    haiiro_iced::access::scale() > 1.
}

fn head<'a>(words: &str, note: Option<String>, first: bool) -> El<'a> {
    row![
        haiiro_iced::shell::heading(words, first),
        container(
            caption(note.unwrap_or_default())
                .ink(Ink::InkMuted)
                .truncate()
                .right()
                .width(Length::Fill)
        )
        .padding(Padding::ZERO.bottom(8.)),
    ]
    .align_y(Alignment::End)
    .into()
}

fn narrate<'a>(words: String, failed: bool) -> El<'a> {
    container(haiiro_iced::shell::narration(words, failed))
        .padding([4., 8.])
        .into()
}

/// A row under a hairline.
fn hair<'a>(inside: impl Into<El<'a>>) -> El<'a> {
    deco(inside.into())
        .width(Length::Fill)
        .padding(8.)
        .under(|r, b| draw::hline(r, b.x, b.y, b.width, Ink::InkHairline))
        .into()
}

/// A row with its `»` and, while the keys are on it, its band.
fn marked<'a>(here: bool, lit: bool, inside: impl Into<El<'a>>) -> El<'a> {
    let marker = text(Role::Body, if lit { "»" } else { "" })
        .ink(Ink::Rose)
        .width(CH);
    let line = deco(
        row![marker, inside.into()]
            .spacing(10.)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([3., 8.])
    .under(move |r, b| {
        if lit {
            draw::rect(r, b, Ink::Overlay);
        }
        draw::hline(r, b.x, b.y, b.width, Ink::InkHairline);
    });
    let mut boxed = container(line);
    if here {
        boxed = boxed.id(CURSOR);
    }
    boxed.into()
}

/// The words after a name that say what it holds.
fn marks<'a>(h: Holds) -> El<'a> {
    let words = [
        (h.mic, "mic"),
        (h.camera, "cam"),
        (h.screen, "scr"),
        (h.keys, "k"),
        (h.background, "bg"),
    ]
    .into_iter()
    .filter_map(|(on, w)| on.then_some(w))
    .collect::<Vec<_>>()
    .join(" ");
    let remote = if h.remote { "● " } else { "" };
    haiiro_iced::rich_role(
        Role::Caption,
        [
            haiiro_iced::seg(remote, Ink::Gold),
            haiiro_iced::seg(words, Ink::Subtle),
        ],
    )
}

fn list<'a>(s: &'a State, apps: &[App], chosen: Option<&App>, at: Cursor, settings: &Settings) -> El<'a> {
    let _ = s;
    let note = match apps.len() {
        1 => "1 holds something".to_owned(),
        n => format!("{n} hold something"),
    };
    let mut col = Column::new()
        .width(Length::Fill)
        .push(head("apps", Some(note), false));
    for app in apps {
        let here = chosen.is_some_and(|c| c.key == app.key);
        let lit = here && at == Cursor::App && has_keys(settings);
        let line = deco(
            row![
                text(Role::Body, if here { "»" } else { "" })
                    .ink(Ink::Rose)
                    .width(CH),
                text(Role::Body, app.name.clone()).truncate().width(Length::Fill),
                marks(app.holds),
            ]
            .spacing(10.)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4., 8.])
        .under(move |r, b| {
            if lit {
                draw::rect(r, b, Ink::Overlay);
            } else if here {
                draw::rect(r, b, Ink::HighlightLow);
            }
        });
        let mut boxed = container(haiiro_iced::card(&app.key, line).on_press(Msg::Choose(app.key.clone())));
        if here && at == Cursor::App {
            boxed = boxed.id(CURSOR);
        }
        col = col.push(boxed);
    }
    let about = if apps.is_empty() {
        "No app has asked for anything yet."
    } else {
        "An app is listed once it has asked for something, or uses a microphone or camera."
    };
    col.push(container(caption(about).ink(Ink::InkMuted).wrap().width(Length::Fill)).padding([10., 8.]))
        .into()
}

/// `3 dec`, with the year when it isn't this one.
pub(super) fn day(at: u64, now: u64) -> String {
    let (then, today) = (Now::at(at as i64), Now::at(now as i64));
    let format = if then.year == today.year {
        "d MMM"
    } else {
        "d MMM yyyy"
    };
    fmt::qt_format(&then, format).to_lowercase()
}

fn detail<'a>(app: &App, at: Cursor, settings: &Settings) -> El<'a> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let title = row![
        text(Role::Body, app.name.clone()).truncate().width(Length::Fill),
        caption(app.now.unwrap_or_default()).ink(Ink::InkMuted),
    ]
    .padding([4., 8.]);
    let cells = |may: El<'a>, how: El<'a>, since: El<'a>, key: El<'a>| {
        row![
            container(may).width(MAY),
            container(how).width(Length::Fill),
            container(since).width(SINCE),
            container(key).width(KEY),
        ]
        .spacing(8.)
        .height(LINE)
        .align_y(Alignment::Center)
    };
    let word = |w: &'static str| -> El<'a> { caption(w).ink(Ink::InkMuted).into() };
    let mut col = Column::new().width(Length::Fill).push(title);
    if !large() {
        col = col.push(hair(cells(word("MAY"), word("HOW"), word("SINCE"), word(""))));
    }
    for (i, grant) in app.rows.iter().enumerate() {
        let here = at == Cursor::Grant(i);
        let lit = here && has_keys(settings);
        let since = grant.since.map(|t| day(t, now)).unwrap_or_default();
        let inside: El<'a> = if large() {
            // no room for columns: what it may, then how and since when under it
            let how = if since.is_empty() {
                grant.how.clone()
            } else {
                format!("{} · since {since}", grant.how)
            };
            let words = column![
                text(Role::Body, grant.may).wrap().width(Length::Fill),
                caption(how).ink(Ink::Subtle).wrap().width(Length::Fill),
            ]
            .width(Length::Fill);
            row![words, action(i, grant)]
                .spacing(8.)
                .align_y(Alignment::Center)
                .into()
        } else {
            cells(
                text(Role::Body, grant.may).truncate().into(),
                text(Role::Body, grant.how.clone())
                    .ink(Ink::Subtle)
                    .truncate()
                    .into(),
                caption(since).ink(Ink::Subtle).into(),
                action(i, grant),
            )
            .into()
        };
        let line = deco(inside)
            .width(Length::Fill)
            .padding([0., 8.])
            .under(move |r, b| {
                if lit {
                    draw::rect(r, b, Ink::Overlay);
                }
            });
        let mut boxed = container(
            haiiro_iced::card((&grant.may, &grant.how), line).on_press(Msg::Point(Cursor::Grant(i))),
        );
        if here {
            boxed = boxed.id(CURSOR);
        }
        col = col.push(boxed);
    }
    let note = deco(
        text(
            Role::Body,
            "No app has to ask for the microphone: on Linux any app that runs can open it. So hecate shows who listens, here and in the bar, and can mute them.",
        )
        .ink(Ink::Subtle)
        .wrap()
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(10.)
    .under(|r, b| {
        draw::rect(r, b, Ink::Overlay);
        draw::rect(r, Rectangle { width: 3., ..b }, Ink::Iris);
    });
    col = col.push(container(note).padding(Padding::ZERO.top(10.)));
    deco(col)
        .width(Length::Fill)
        .padding(4.)
        .under(|r, b| draw::outline(r, b, 1., Ink::InkHairline))
        .into()
}

/// The key and the word at the end of an app's line.
fn action<'a>(i: usize, grant: &Grant) -> El<'a> {
    let (key, word, msg) = match &grant.act {
        Act::None => return Space::new().into(),
        Act::Forget { .. } => ("x", "forget", Msg::Forget(i)),
        Act::Open(page) => ("enter", "open", Msg::Open(page)),
    };
    haiiro_iced::card(
        (&grant.may, &grant.how),
        row![haiiro_iced::keycap(key), caption(word).ink(Ink::InkMuted),]
            .spacing(6.)
            .align_y(Alignment::Center),
    )
    .on_press(msg)
    .into()
}

/// A row of the lower half: what it is, a quiet line under it, and its control.
fn setting<'a>(
    at: Cursor,
    settings: &Settings,
    item: Item,
    label: &'static str,
    about: &'static str,
    control: impl Into<El<'a>>,
) -> El<'a> {
    let here = at == Cursor::Item(item);
    let mut words = column![text(Role::Body, label).wrap().width(Length::Fill)].width(Length::Fill);
    if !about.is_empty() {
        words = words.push(caption(about).ink(Ink::InkMuted).wrap().width(Length::Fill));
    }
    let inside = crate::panels::common::label_row(words, control, 10.);
    let row = marked(here, here && has_keys(settings), inside);
    haiiro_iced::card(label, row)
        .on_press(Msg::Point(Cursor::Item(item)))
        .into()
}

fn switch<'a>(item: Item, on: bool) -> El<'a> {
    segmented(["off", "on"], usize::from(on), move |i| Msg::Toggle(item, i == 1))
}

/// The button of a "forget" row.
fn forget<'a>(item: Item, words: String, any: bool) -> El<'a> {
    InkButton::new(words)
        .muted()
        .disabled(!any)
        .on_press(Msg::Press(item))
        .into()
}

fn days(n: i64) -> String {
    if n == 1 {
        "1 day".into()
    } else {
        format!("{n} days")
    }
}

fn clipboard<'a>(s: &'a State, settings: &'a Settings, at: Cursor) -> El<'a> {
    let is_on = |k: &str| settings.get(k).as_bool().unwrap_or(false);
    let keep = settings.get("clipboard.days").as_i64().unwrap_or(7);
    let note = match s.clips {
        Some(n) => counted(n, "entry", "entries"),
        None => "Reliquary isn't running".into(),
    };
    let n = s.clips.unwrap_or(0);
    let button = if n == 0 {
        "forget entries".into()
    } else {
        format!("forget {}  f", counted(n, "entry", "entries"))
    };
    column![
        head("clipboard history", Some(note), false),
        setting(
            at,
            settings,
            Item::Keep,
            "keep what you copy",
            "Reliquary shows it on Mod+V",
            switch(Item::Keep, is_on("clipboard.keep")),
        ),
        setting(
            at,
            settings,
            Item::KeepFor,
            "keep it for",
            "",
            spin(days(keep), 9, |by| Msg::Step(Item::KeepFor, by)),
        ),
        setting(
            at,
            settings,
            Item::SkipSecrets,
            "skip what apps mark as secret",
            "password managers mark what they copy",
            switch(Item::SkipSecrets, is_on("clipboard.skipSecrets")),
        ),
        setting(
            at,
            settings,
            Item::ForgetOnLock,
            "forget it when the screen locks",
            "pinned entries stay",
            switch(Item::ForgetOnLock, is_on("clipboard.forgetOnLock")),
        ),
        setting(
            at,
            settings,
            Item::ForgetClips,
            "forget it all",
            "",
            forget(Item::ForgetClips, button, n > 0),
        ),
    ]
    .into()
}

fn recent<'a>(s: &'a State, settings: &'a Settings, at: Cursor) -> El<'a> {
    let (r, note): (Option<&Recent>, String) = match &s.recent {
        Some(Ok(r)) => (Some(r), counted(r.count, "file", "files")),
        Some(Err(_)) => (None, String::new()),
        None => (None, String::new()),
    };
    let mut col = column![head("recent files", Some(note), false)];
    if let Some(Err(e)) = &s.recent {
        col = col.push(narrate(
            format!("The list of recent files can't be read: {e}"),
            true,
        ));
    }
    let on = r.is_some_and(|r| r.remember);
    let age = r.map_or(String::new(), |r| {
        r.days.map_or("always".into(), |d| days(d.into()))
    });
    let n = r.map_or(0, |r| r.count);
    let button = if n == 0 {
        "forget files".into()
    } else {
        format!("forget {}  f", counted(n, "file", "files"))
    };
    col.push(setting(
        at,
        settings,
        Item::Remember,
        "remember what you opened",
        "the file chooser and Satchel list them",
        switch(Item::Remember, on),
    ))
    .push(setting(
        at,
        settings,
        Item::KeepFiles,
        "keep them for",
        "GTK apps drop older ones; KDE apps keep them",
        spin(age, 9, |by| Msg::Step(Item::KeepFiles, by)),
    ))
    .push(setting(
        at,
        settings,
        Item::ForgetFiles,
        "forget them all",
        "the files stay, only the list goes",
        forget(Item::ForgetFiles, button, n > 0),
    ))
    .into()
}

/// The question, over the page.
fn question(ask: &super::Ask) -> El<'_> {
    let choice = |words: String, on: bool, ink: Ink, msg: Msg| -> El<'_> {
        InkButton::new(words)
            .ink(if on { ink } else { Ink::Muted })
            .show_focus(on)
            .on_press(msg)
            .into()
    };
    let buttons = row![
        choice("keep  esc".into(), !ask.yes, Ink::Foam, Msg::No),
        choice(
            format!("{}  f", ask.word),
            ask.yes,
            if ask.danger { Ink::Love } else { Ink::Gold },
            Msg::Yes,
        ),
    ]
    .spacing(CH);
    let inside = column![
        text(Role::Body, ask.title.clone()).wrap().width(Length::Fill),
        text(Role::Body, ask.body)
            .ink(Ink::Subtle)
            .wrap()
            .width(Length::Fill),
        buttons,
    ]
    .spacing(10.);
    let tone = if ask.danger { Ink::Love } else { Ink::Gold };
    let boxed = deco(inside)
        .width(Length::Fill)
        .max_width(520.)
        .padding(14.)
        .under(move |r, b| {
            draw::rect(r, b, Ink::Surface);
            draw::outline(r, b, 2., tone);
        });
    let over = iced::widget::opaque(
        container(boxed)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(20.)
            .style(|_| container::Style::default().background(Ink::Base.color().scale_alpha(0.85))),
    );
    crate::panels::common::drawn(over, ask.id, Msg::Drawn)
}

/// Scrolls the page until the row with the keys is in view.
pub fn reveal() -> Task<Msg> {
    iced::advanced::widget::operate(Reveal::default()).discard()
}

#[derive(Default)]
struct Reveal {
    /// The page's window and how far it is scrolled.
    window: Option<(Rectangle, Vector)>,
    row: Option<Rectangle>,
    /// Second pass: where to scroll to.
    to: Option<f32>,
}

/// The offset that shows `row` in `window`, scrolled by `now`; `None` when it shows already.
/// `row` is where it would be unscrolled.
fn offset(window: Rectangle, row: Rectangle, now: f32) -> Option<f32> {
    let top = row.y - window.y;
    let bottom = top + row.height;
    if top < now || row.height > window.height {
        Some(top.max(0.)).filter(|t| (t - now).abs() > 0.5)
    } else if bottom > now + window.height {
        Some(bottom - window.height)
    } else {
        None
    }
}

impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(CURSOR)) {
            self.row = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        by: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&Id::new(SCROLL)) {
            return;
        }
        self.window = Some((bounds, by));
        if let Some(y) = self.to {
            state.scroll_to(AbsoluteOffset { x: None, y: Some(y) });
        }
    }

    fn finish(&self) -> Outcome<()> {
        match (self.to, self.window, self.row) {
            (None, Some((window, by)), Some(row)) => match offset(window, row, by.y) {
                Some(y) => Outcome::Chain(Box::new(Reveal {
                    to: Some(y),
                    ..Reveal::default()
                })),
                None => Outcome::None,
            },
            _ => Outcome::None,
        }
    }
}
