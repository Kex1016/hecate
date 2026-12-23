//! The keybinds page as its boards draw it: the search and the segments, the clash line, the
//! list with the editor in place of its row, and beside it what the row is and what the layers
//! mean.

use haiiro_iced::iced;
use haiiro_iced::shell::{kv, narration};
use haiiro_iced::tokens::{CH, LINE};
use haiiro_iced::{
    Frame, Ink, InkButton, Role, TextInput, caption, deco, draw, hr, keycap, press, segmented, text,
};
use iced::widget::{Column, Row as Line, Space, column, container, responsive, row};
use iced::{Alignment, Element, Length};

use super::{Choice, Do, Editor, FIELD, LIST, Msg, PICK, Pick, Show, State, Target, fixed, trouble};
use crate::panels::keys::binds::{Bound, Holder, Kept, Layer, Row, pretty, shortcut, words};
use crate::panels::keys::look;
use crate::panels::settings::source::{Mark, badge};

/// A row of the list.
pub const ROW: f32 = 22.;
/// What the editor takes at most, to scroll it into view.
pub const EDITOR: f32 = 190.;
/// The list's columns: group, name, keys, layer; the mark takes the rest.
const GROUP: f32 = 88.;
const KEYS: f32 = 216.;
const LAYER: f32 = 56.;
const MARK: f32 = 56.;
/// The side panels, and how wide the page must be to have them.
const SIDE: f32 = 312.;
const WITH_SIDE: f32 = 960.;
/// The picker's lines.
const CHOICES: usize = 7;

fn words_in<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Msg> {
    text(Role::Body, words).ink(ink).into()
}

/// Text cut to its column.
fn cell<'a>(content: impl Into<Element<'a, Msg>>, width: impl Into<Length>) -> Element<'a, Msg> {
    container(content).width(width).clip(true).into()
}

fn layer_ink(layer: Layer) -> Ink {
    match layer {
        Layer::Base => Ink::Subtle,
        Layer::Shell => Ink::Text,
        Layer::Nix | Layer::Yours => Ink::Gold,
        Layer::App => Ink::Iris,
    }
}

/// A button with its key after the word; the one Enter presses is foam.
fn button<'a>(does: &str, key: &str, first: bool, what: Do) -> Element<'a, Msg> {
    let b = InkButton::new(format!("{does} {key}")).on_press(Msg::Do(what));
    if first { b.foam() } else { b.muted() }.into()
}

fn buttons<'a>(all: impl IntoIterator<Item = Element<'a, Msg>>) -> Element<'a, Msg> {
    Line::with_children(all).spacing(CH).into()
}

pub fn view<'a>(s: &'a State) -> Element<'a, Msg> {
    responsive(move |size| {
        let list = list_side(s);
        if size.width < WITH_SIDE {
            return list;
        }
        let side = column![details(s), layers()].spacing(24.).width(SIDE);
        row![container(list).width(Length::Fill), side]
            .spacing(24.)
            .height(Length::Fill)
            .into()
    })
    .into()
}

fn list_side<'a>(s: &'a State) -> Element<'a, Msg> {
    let segments = Show::ALL.map(|w| format!("{} {}", w.word(), s.count(w)));
    let at = Show::ALL.iter().position(|w| *w == s.show).unwrap_or(0);
    let find = press(
        row![keycap("tab"), caption("find by key").ink(Ink::Subtle)]
            .spacing(CH)
            .align_y(Alignment::Center),
    )
    .focusable(false)
    .on_press(Msg::Do(Do::Find));
    let head = row![
        words_in("/", Ink::Rose),
        TextInput::new(&s.query)
            .id(FIELD)
            .boxed()
            .on_input(Msg::Query)
            .on_submit(Msg::QueryDone)
            .width(Length::Fixed(200.)),
        segmented(segments, at, Msg::Show),
        Space::new().width(Length::Fill),
        find,
    ]
    .spacing(12.)
    .align_y(Alignment::Center);
    let mut col = Column::new().spacing(8.).height(Length::Fill).push(head);
    if let Some(why) = &s.why {
        col = col.push(narration(why.clone(), true));
    }
    if let Some(line) = said(s).or_else(|| clash_line(s)) {
        col = col.push(line);
    }
    if let Some(over) = overruled(s) {
        col = col.push(caption(over).ink(Ink::Love).wrap());
    }
    if s.on_top()
        && let Some(e) = &s.editor
    {
        col = col.push(editor(s, e));
    }
    if s.layers.is_none() {
        if s.why.is_none() {
            col = col.push(narration("Asking hecate for its binds.", false));
        }
        return col.into();
    }
    col.push(table_head()).push(rows(s)).into()
}

/// A line with a coloured edge, as the clash and what was just done.
fn edged<'a>(content: Element<'a, Msg>, edge: Ink) -> Element<'a, Msg> {
    deco(content)
        .width(Length::Fill)
        .padding([4., 12.])
        .under(move |r, b| {
            draw::rect(r, b, Ink::Overlay);
            draw::rect(r, iced::Rectangle { width: 3., ..b }, edge);
        })
        .into()
}

fn said<'a>(s: &'a State) -> Option<Element<'a, Msg>> {
    let said = s.said.as_ref()?;
    let mut line = Line::new()
        .spacing(CH)
        .align_y(Alignment::Center)
        .push(text(Role::Body, said.words.clone()).wrap().width(Length::Fill));
    if said.undo && s.undo.is_some() {
        line = line.push(button("undo", "u", false, Do::Undo));
    }
    Some(edged(line.into(), if said.bad { Ink::Love } else { Ink::Foam }))
}

fn clash_line<'a>(s: &'a State) -> Option<Element<'a, Msg>> {
    let n = s.count(Show::Clashes);
    let clashing = s.rows.iter().filter(|r| r.trouble.is_some());
    let here = clashing.clone().find(|r| s.at.as_ref() == Some(&r.what));
    let (before, keys, after) = trouble(here.or(clashing.clone().next())?)?;
    let line = row![
        words_in(
            format!("{n} {}", if n == 1 { "clash" } else { "clashes" }),
            Ink::Love
        ),
        words_in("·", Ink::Subtle),
        cell(
            haiiro_iced::rich([
                haiiro_iced::seg(before, Ink::Text),
                haiiro_iced::seg(keys, Ink::Gold),
                haiiro_iced::seg(after, Ink::Text),
            ]),
            Length::Fill
        ),
        button("look", "c", false, Do::Clash),
    ]
    .spacing(CH)
    .align_y(Alignment::Center);
    Some(edged(line.into(), Ink::Love))
}

/// Edits hecate doesn't follow.
pub(super) fn overruled(s: &State) -> Option<String> {
    // while a change is on its way, or hecate's answer to it, it can't be in there yet
    if s.edits != s.good || !s.fresh {
        return None;
    }
    let over = s.layers.as_ref()?.overruled(&s.edits);
    if over.is_empty() {
        return None;
    }
    Some(if over.len() == s.edits.len() {
        "hecate doesn't use what is set here: keybinds.toml has a mistake in it, config.toml \
         doesn't include it, or a later file sets the same keys"
            .to_owned()
    } else {
        format!(
            "{}: another config file sets this after the page does, and wins",
            over.join(", ")
        )
    })
}

fn table_head<'a>() -> Element<'a, Msg> {
    let head = |t: &'static str| haiiro_iced::label(t).ink(Ink::Subtle);
    let line = row![
        Space::new().width(GROUP),
        container(head("does")).width(Length::Fill),
        container(head("keys")).width(KEYS),
        container(head("layer")).width(LAYER),
        Space::new().width(MARK),
    ]
    .padding([0., 8.]);
    column![line, hr()].spacing(4.).into()
}

fn rows<'a>(s: &'a State) -> Element<'a, Msg> {
    let visible = s.visible();
    if visible.is_empty() {
        let words = if !s.query.is_empty() {
            "No bind matches. Press / to change the search, n to make one."
        } else {
            match s.show {
                Show::Yours => "Nothing is set by you yet.",
                Show::Apps => "No app has asked for a shortcut.",
                Show::Clashes => "No clashes.",
                Show::All => "hecate has no binds at all.",
            }
        };
        return container(narration(words, false)).height(Length::Fill).into();
    }
    let at = s.index();
    let mut col = Column::new().width(Length::Fill);
    let mut last = None;
    for (i, r) in visible.into_iter().enumerate() {
        let first = last != Some(r.group);
        last = Some(r.group);
        match &s.editor {
            Some(e) if i == at && !s.on_top() => col = col.push(editor(s, e)),
            _ => col = col.push(bind_row(s, r, i == at, first && i > 0, first)),
        }
    }
    haiiro_iced::list::scroll(col)
        .id(iced::widget::Id::new(LIST))
        .height(Length::Fill)
        .on_scroll(|v| Msg::Scrolled(v.absolute_offset().y, v.bounds().height))
        .into()
}

/// The keys of a row; with several sets, the picked one of the current row is boxed.
fn keys_cell<'a>(s: &State, r: &Row, current: bool) -> Element<'a, Msg> {
    let ink = if r.trouble.is_some() && r.sets.is_empty() {
        Ink::Love
    } else if r.sets.is_empty() {
        Ink::Subtle
    } else {
        Ink::Gold
    };
    if !r.run.is_empty() || r.sets.len() < 2 {
        return words_in(r.keys(), ink);
    }
    let mut line = Line::new();
    let picked = s.picked(r);
    for (i, set) in r.sets.iter().enumerate() {
        if i > 0 {
            line = line.push(words_in(" , ", Ink::Subtle));
        }
        let keys = words_in(pretty(&set.keys), Ink::Gold);
        line = line.push(if current && i == picked {
            deco(keys)
                .under(|r, b| draw::rect(r, b, Ink::HighlightMed))
                .into()
        } else {
            keys
        });
    }
    line.into()
}

fn mark<'a>(r: &Row) -> Element<'a, Msg> {
    if r.trouble.is_some() {
        words_in("!", Ink::Love)
    } else if r.kept.is_some() {
        look::padlock()
    } else if r.layer == Layer::Nix && r.changed() {
        badge(Mark::Yours)
    } else if r.layer == Layer::Nix {
        badge(Mark::Nix)
    } else {
        Space::new().into()
    }
}

fn bind_row<'a>(s: &State, r: &Row, current: bool, rule: bool, first: bool) -> Element<'a, Msg> {
    let edge = if r.trouble.is_some() {
        Some(Ink::Love)
    } else if r.yours() {
        Some(Ink::Gold)
    } else {
        None
    };
    let layer = if r.changed() { Layer::Yours } else { r.layer };
    let line = row![
        cell(
            words_in(if first { r.group.word() } else { "" }, Ink::Foam),
            GROUP
        ),
        cell(look::marked(&r.name, &s.query, Ink::Text), Length::Fill),
        cell(keys_cell(s, r, current), KEYS),
        cell(words_in(layer.word(), layer_ink(layer)), LAYER),
        cell(mark(r), MARK),
    ]
    .align_y(Alignment::Center)
    .height(ROW);
    press(line)
        .width(Length::Fill)
        .height(ROW)
        .padding([0., 8.])
        .focusable(false)
        .on_press(Msg::Row(r.what.clone()))
        .paint(move |ren, b, status| {
            if current || status.hovered {
                let ink = if current { Ink::Overlay } else { Ink::HighlightLow };
                draw::rect(ren, b, ink);
            }
            if rule {
                draw::hline(ren, b.x, b.y, b.width, Ink::Muted);
            }
            if let Some(edge) = edge {
                draw::rect(ren, iced::Rectangle { width: 3., ..b }, edge);
            }
        })
        .into()
}

// ── the editor ───────────────────────────────────────────────────────────────────────

/// The box that shows the keys, or that it waits for them.
fn field<'a>(content: Element<'a, Msg>, edge: Ink) -> Element<'a, Msg> {
    deco(container(content).width(Length::Fill).align_x(Alignment::Center))
        .width(Length::Fill)
        .padding([8., CH])
        .under(move |r, b| {
            draw::rect(r, b, Ink::Base);
            draw::outline(r, b, 1., edge);
        })
        .into()
}

fn press_the_keys<'a>() -> Element<'a, Msg> {
    row![
        words_in("press the keys ", Ink::Subtle),
        deco(Space::new().width(CH).height(LINE)).under(|r, b| draw::rect(r, b, Ink::Text)),
    ]
    .into()
}

fn asked<'a>(t: &Target) -> Element<'a, Msg> {
    let lead = match (&t.old, t.new) {
        (Some(_), _) => "new keys for ",
        (None, true) => "keys for ",
        (None, false) => "keys to add to ",
    };
    row![words_in(lead, Ink::Text), words_in(t.name.clone(), Ink::Foam)].into()
}

fn editor<'a>(s: &'a State, e: &'a Editor) -> Element<'a, Msg> {
    let frame = Frame::new().width(Length::Fill).gap(8.);
    match e {
        Editor::Wait(t) => frame
            .push(asked(t))
            .push(field(press_the_keys(), Ink::Rose))
            .push(
                caption("every key goes here, so nothing happens. It reads them once all are up.")
                    .ink(Ink::Subtle),
            ),
        Editor::Free(t, keys) => frame
            .push(asked(t))
            .push(field(look::caps(keys), Ink::Rose))
            .push(row![
                words_in("free", Ink::Foam),
                words_in(" · nothing else uses them", Ink::Subtle)
            ])
            .push(buttons([
                button("keep", "enter", true, Do::Keep),
                button("other keys", "r", false, Do::Other),
                button("cancel", "esc", false, Do::Cancel),
            ])),
        Editor::Taken(t, keys, by) => frame
            .love()
            .push(asked(t))
            .push(field(look::caps(keys), Ink::Love))
            .push(row![
                words_in("taken", Ink::Love),
                words_in(" by ", Ink::Subtle),
                words_in(by.name.clone(), Ink::Text),
                words_in(format!(" ({})", by.layer.word()), Ink::Subtle),
            ])
            .push(buttons([
                button("other keys", "r", true, Do::Other),
                button("take them", "t", false, Do::Take),
                button("cancel", "esc", false, Do::Cancel),
            ])),
        Editor::Refused(t, why) => frame
            .gold()
            .push(asked(t))
            .push(edged(text(Role::Body, why.clone()).wrap().into(), Ink::Gold))
            .push(buttons([
                button("other keys", "r", true, Do::Other),
                button("cancel", "esc", false, Do::Cancel),
            ])),
        Editor::Kept(t, kept) => frame
            .gold()
            .push(
                row![
                    look::padlock(),
                    words_in(t.name.clone(), Ink::Foam),
                    words_in(t.old.as_deref().map(pretty).unwrap_or_default(), Ink::Gold),
                ]
                .spacing(CH)
                .align_y(Alignment::Center),
            )
            .push(edged(
                words_in(format!("{} keeps a set of keys", kept.word()), Ink::Text),
                Ink::Gold,
            ))
            .push(
                text(
                    Role::Body,
                    "terminal, settings and the session menu are the way back when something breaks.",
                )
                .ink(Ink::Subtle)
                .wrap(),
            )
            .push(buttons([
                button("press new keys", "enter", true, Do::Change),
                button("leave it", "esc", false, Do::Cancel),
            ])),
        Editor::Back(r, keys, by) => frame
            .love()
            .push(row![
                words_in(format!("{} goes back to ", r.name), Ink::Text),
                words_in(pretty(keys), Ink::Gold),
            ])
            .push(row![
                words_in("taken", Ink::Love),
                words_in(" by ", Ink::Subtle),
                words_in(by.clone(), Ink::Text),
                words_in(", which would lose them", Ink::Subtle),
            ])
            .push(buttons([
                button("leave it", "esc", true, Do::Cancel),
                button("take them back", "t", false, Do::Take),
            ])),
        Editor::Pick { what, query, at } => picker(s, frame, *what, query, *at),
        Editor::Find(None) => frame.push(field(press_the_keys(), Ink::Rose)).push(
            caption("press keys to see what they do. Nothing happens while this waits.").ink(Ink::Subtle),
        ),
        Editor::Find(Some(Err(why))) => frame
            .gold()
            .push(edged(text(Role::Body, why.clone()).wrap().into(), Ink::Gold))
            .push(buttons([
                button("again", "enter", true, Do::Other),
                button("close", "esc", false, Do::Cancel),
            ])),
        Editor::Find(Some(Ok((keys, on)))) => found(frame, keys, on),
    }
    .into()
}

fn picker<'a>(s: &'a State, frame: Frame<'a, Msg>, what: Pick, query: &'a str, at: usize) -> Frame<'a, Msg> {
    let hint = match what {
        Pick::Action => "what should it do?",
        Pick::Command => "a command, as in a terminal",
        Pick::App => "which app?",
    };
    let frame = frame.push(
        row![
            words_in("»", Ink::Rose),
            TextInput::new(query)
                .id(PICK)
                .boxed()
                .placeholder(hint)
                .on_input(Msg::PickQuery)
                .on_submit(Msg::PickEnter)
                .width(Length::Fill),
        ]
        .spacing(CH)
        .align_y(Alignment::Center),
    );
    let choices = s.choices();
    if choices.is_empty() {
        let words = match what {
            Pick::Command => "type it, then press the keys for it.",
            _ => "nothing by that name.",
        };
        return frame.push(caption(words).ink(Ink::Subtle));
    }
    let n = choices.len();
    let from = at.saturating_sub(CHOICES / 2).min(n.saturating_sub(CHOICES));
    let lines = choices.into_iter().enumerate().skip(from).take(CHOICES);
    let list = Column::with_children(lines.map(|(i, c)| choice(i, c, query, i == at)));
    frame
        .push(list)
        .push(caption(format!("{} of {n}", (at + 1).min(n))).ink(Ink::Subtle))
}

fn choice<'a>(i: usize, c: Choice, query: &str, current: bool) -> Element<'a, Msg> {
    let line = row![
        words_in(if current { "» " } else { "  " }, Ink::Rose),
        cell(look::marked(&c.name, query, Ink::Text), Length::Fill),
        caption(c.meta).ink(Ink::Subtle),
    ]
    .align_y(Alignment::Center)
    .height(ROW);
    press(line)
        .width(Length::Fill)
        .padding([0., CH])
        .focusable(false)
        .on_press(Msg::PickRow(i))
        .paint(move |r, b, status| {
            if current || status.hovered {
                draw::rect(r, b, Ink::Overlay)
            }
        })
        .into()
}

fn found<'a>(frame: Frame<'a, Msg>, keys: &str, on: &[Holder]) -> Frame<'a, Msg> {
    let mut frame = frame.push(
        row![words_in("key", Ink::Rose), field(look::caps(keys), Ink::Rose)]
            .spacing(CH)
            .align_y(Alignment::Center),
    );
    if on.is_empty() {
        frame = frame.push(row![
            words_in("free", Ink::Foam),
            words_in(" · nothing uses them", Ink::Subtle)
        ]);
    }
    for (i, h) in on.iter().enumerate() {
        let layer = words_in(
            h.layer.word(),
            if h.wins { layer_ink(h.layer) } else { Ink::Muted },
        );
        let layer = if h.wins {
            layer
        } else {
            deco(layer)
                .over(|r, b| draw::hline(r, b.x, b.y + (b.height / 2.).floor(), b.width, Ink::Subtle))
                .into()
        };
        let line = row![
            cell(
                words_in(h.name.clone(), if h.wins { Ink::Text } else { Ink::Subtle }),
                Length::Fill
            ),
            cell(words_in(pretty(&h.keys), Ink::Gold), KEYS),
            container(layer).width(LAYER),
        ]
        .align_y(Alignment::Center);
        frame = frame.push(
            deco(line)
                .width(Length::Fill)
                .padding([2., CH])
                .under(move |r, b| {
                    if i == 0 {
                        draw::rect(r, b, Ink::Overlay)
                    }
                }),
        );
    }
    if on.iter().any(|h| !h.wins) {
        frame = frame
            .push(caption("struck through: set for these keys too, but another bind wins").ink(Ink::Subtle));
    }
    frame.push(buttons([
        button("other keys", "enter", true, Do::Other),
        button("close", "esc", false, Do::Cancel),
    ]))
}

// ── beside the list ──────────────────────────────────────────────────────────────────

fn panel<'a>(label: impl Into<String>) -> Frame<'a, Msg> {
    Frame::new().widget().label(label).width(Length::Fill).gap(6.)
}

/// What a bind runs, in the config's words.
fn runs(r: &Row) -> String {
    let Some(b) = r.sets.first().or(r.defaults.first()) else {
        return String::new();
    };
    if r.layer == Layer::App {
        return "the app's own shortcut".into();
    }
    match shortcut(&b.value) {
        Some(id) => format!("shell: {id}"),
        None => {
            let mut plain = b.value.clone();
            if let Some(o) = plain.as_object_mut() {
                o.remove("description");
            }
            words(&plain)
        }
    }
}

fn saved(r: &Row) -> &'static str {
    if r.changed() {
        return "keybinds.toml";
    }
    match r.layer {
        Layer::Base => "built into hecate",
        Layer::Shell => "the shell's set, from Nix",
        Layer::Nix => "your Nix config",
        Layer::Yours => "keybinds.toml",
        Layer::App => "granted under shortcuts",
    }
}

fn sets<'a>(all: &[Bound], gold: bool) -> Element<'a, Msg> {
    let ink = if gold { Ink::Gold } else { Ink::Subtle };
    if all.is_empty() {
        return words_in("none", Ink::Subtle);
    }
    Column::with_children(all.iter().map(|b| {
        row![
            words_in(pretty(&b.keys), ink),
            words_in(b.layer.word(), layer_ink(b.layer)),
        ]
        .spacing(CH)
        .into()
    }))
    .into()
}

fn verb<'a>(key: &str, does: Element<'a, Msg>, what: Do) -> Element<'a, Msg> {
    press(row![keycap(key), does].spacing(CH).align_y(Alignment::Center))
        .focusable(false)
        .on_press(Msg::Do(what))
        .into()
}

fn details<'a>(s: &'a State) -> Element<'a, Msg> {
    let Some(r) = s.current() else {
        return Space::new().into();
    };
    let mut f = panel(r.name.clone());
    if r.run.is_empty() {
        f = f.push(kv("keys", sets(&r.sets, true)));
        if r.changed() {
            f = f.push(kv("before", sets(&r.defaults, true)));
        }
    } else {
        f = f.push(kv("keys", words_in(r.keys(), Ink::Gold)));
    }
    f = f
        .push(kv(
            "runs",
            Element::from(text(Role::Body, runs(&r)).ink(Ink::Subtle).wrap()),
        ))
        .push(kv("saved", words_in(saved(&r), Ink::Subtle)))
        .push(Space::new().height(4.));
    if let Some(why) = fixed(&r) {
        return f.push(caption(why).ink(Ink::Subtle).wrap()).into();
    }
    if !r.run.is_empty() {
        return f
            .push(verb(
                "enter",
                words_in("show them one by one", Ink::Text),
                Do::Change,
            ))
            .into();
    }
    f = f.push(verb("enter", words_in("press new keys", Ink::Text), Do::Change));
    if r.sets.len() > 1 {
        f = f.push(
            row![keycap("← →"), words_in("which set", Ink::Text)]
                .spacing(CH)
                .align_y(Alignment::Center),
        );
    }
    if !r.sets.is_empty() {
        f = f.push(verb("a", words_in("add a set of keys", Ink::Text), Do::Add));
    }
    if r.changed() {
        let back = match r.defaults.first() {
            Some(d) => row![
                words_in("back to ", Ink::Text),
                words_in(pretty(&d.keys), Ink::Gold)
            ]
            .into(),
            None => words_in("remove it", Ink::Text),
        };
        f = f.push(verb("x", back, Do::Reset));
    }
    if let Some(set) = r.sets.get(s.picked(&r)) {
        let words = if r.sets.len() > 1 {
            format!("take {} away", pretty(&set.keys))
        } else {
            "take its keys away".into()
        };
        f = f.push(verb("d", words_in(words, Ink::Text), Do::Unbind));
    }
    f.into()
}

fn layers<'a>() -> Element<'a, Msg> {
    let about = |layer: Layer, says: &'static str| -> Element<'a, Msg> {
        row![
            container(words_in(layer.word(), layer_ink(layer))).width(64.),
            text(Role::Body, says).ink(Ink::Subtle).wrap().width(Length::Fill),
        ]
        .into()
    };
    let kept = Kept::ALL.map(Kept::word).join(", ");
    panel("layers")
        .push(about(
            Layer::Base,
            "hecate itself. Works while the shell is down.",
        ))
        .push(about(Layer::Shell, "the shell's set, from Nix."))
        .push(about(
            Layer::Yours,
            "what you set, here or in your Nix config. Wins over both.",
        ))
        .push(about(
            Layer::App,
            "asked for by an app. You grant it under shortcuts.",
        ))
        .push(Space::new().height(4.))
        .push(
            row![
                look::padlock(),
                caption(format!(
                    "{kept}: always keeps one set of keys. Without it you could not get back here."
                ))
                .ink(Ink::Subtle)
                .wrap()
                .width(Length::Fill),
            ]
            .spacing(CH),
        )
        .into()
}
