//! The two dialogs that hand over control (P5), after the PortalControl board:
//!
//! - `remote_desktop` ("remote: rustdesk asks"): a program wants to drive this computer. A
//!   tick per thing it asked for (keyboard, pointer, touch, seeing a screen, the clipboard);
//!   the person can give less, never more, and the clipboard is off unless ticked. `s` picks
//!   another screen. Keys: j k row, space tick, s screen, r remember, y allow, n deny, Esc.
//! - `input_capture` ("input: deskflow asks"): a program wants the keyboard and pointer when
//!   the pointer crosses a screen edge. The layout is drawn with its outer edges, the only
//!   ones a barrier can sit on. Asked once per program (Crossroads remembers it). Keys: y
//!   allow, n deny, Esc.
//!
//! Both say how to take it back: Mod+Escape, a gold dot in the bar, a row in Lens with stop.
//! Contracts: `crates/hecate-crossroads/src/remote_desktop.rs` and `input_capture.rs`.

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, SettingRow, Toggle, hint, hr, seg};
use iced::widget::{Space, column, container, row, stack};
use iced::{Element, Length, Padding};
use serde_json::{Value, json};

use super::Message;
use super::question::Question;

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// One line of the remote dialog's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Keyboard,
    Pointer,
    Touch,
    Screen,
    Clipboard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Remote {
    /// What the app asked for, in the order the rows show.
    pub asked: [bool; 5],
    /// What the person gives.
    pub on: [bool; 5],
    /// The screens on offer (the focused one first) and the one picked.
    pub outputs: Vec<String>,
    pub output: usize,
    /// It can only have windows: the share picker follows.
    pub windows: bool,
    pub persist: u32,
    pub remember: bool,
    pub cursor: usize,
}

pub const ROWS: [Row; 5] = [
    Row::Keyboard,
    Row::Pointer,
    Row::Touch,
    Row::Screen,
    Row::Clipboard,
];

impl Remote {
    pub fn read(q: &Value) -> Remote {
        let outputs: Vec<String> = q
            .get("outputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|o| o.as_str().map(str::to_owned))
            .collect();
        let windows = b(q, "windows");
        let screen = b(q, "screen") && (!outputs.is_empty() || windows);
        let asked = [
            b(q, "keyboard"),
            b(q, "pointer"),
            b(q, "touch"),
            screen,
            b(q, "clipboard"),
        ];
        // Everything asked is ticked, but the clipboard: off unless the person ticks it.
        let mut on = asked;
        on[4] = false;
        Remote {
            asked,
            on,
            outputs,
            output: 0,
            windows,
            persist: q.get("persist").and_then(Value::as_u64).unwrap_or(0) as u32,
            remember: false,
            cursor: asked.iter().position(|a| *a).unwrap_or(0),
        }
    }

    pub fn tick(&mut self, i: usize) {
        if self.asked.get(i).copied().unwrap_or(false) {
            self.on[i] = !self.on[i];
        }
        self.cursor = i.min(ROWS.len() - 1);
    }

    /// j / k: the next row that was asked for.
    pub fn step(&mut self, down: bool) {
        let n = ROWS.len();
        let mut i = self.cursor;
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if self.asked[i] {
                self.cursor = i;
                return;
            }
        }
    }

    pub fn next_screen(&mut self) {
        if !self.outputs.is_empty() {
            self.output = (self.output + 1) % self.outputs.len();
        }
    }

    /// Nothing ticked: allowing would give nothing.
    pub fn nothing(&self) -> bool {
        !self.on.iter().zip(self.asked).any(|(on, asked)| *on && asked)
    }

    pub fn answer(&self, yes: bool) -> Value {
        if !yes {
            return json!({ "response": 1 });
        }
        let give = |i: usize| self.asked[i] && self.on[i];
        let output = (give(3) && !self.windows)
            .then(|| self.outputs.get(self.output).cloned())
            .flatten();
        json!({
            "response": 0,
            "keyboard": give(0),
            "pointer": give(1),
            "touch": give(2),
            "clipboard": give(4),
            "output": output,
            "remember": self.persist > 0 && self.remember,
        })
    }
}

/// An output of the capture dialog's layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub keyboard: bool,
    pub pointer: bool,
    pub outputs: Vec<Screen>,
}

impl Capture {
    pub fn read(q: &Value) -> Capture {
        let int = |o: &Value, k: &str| o.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
        Capture {
            keyboard: b(q, "keyboard"),
            pointer: b(q, "pointer"),
            outputs: q
                .get("outputs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|o| Screen {
                    name: o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    x: int(o, "x"),
                    y: int(o, "y"),
                    w: int(o, "width").max(1),
                    h: int(o, "height").max(1),
                })
                .collect(),
        }
    }

    pub fn answer(&self, yes: bool) -> Value {
        json!({ "response": if yes { 0 } else { 1 } })
    }

    /// What it takes, in words.
    pub fn what(&self) -> &'static str {
        match (self.keyboard, self.pointer) {
            (true, true) => "your keyboard and pointer",
            (true, false) => "your keyboard",
            _ => "your pointer",
        }
    }
}

// ---- views ----

fn say<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    haiiro_iced::body(words)
        .ink(ink)
        .wrap()
        .width(Length::Fill)
        .into()
}

fn note<'a>(words: impl Into<String>) -> Element<'a, Message> {
    haiiro_iced::caption(words)
        .ink(Ink::Subtle)
        .wrap()
        .width(Length::Fill)
        .into()
}

fn who<'a>(app: &str, verb: &str, what: &str, sub: &str) -> Element<'a, Message> {
    let mut c = column![haiiro_iced::rich([
        seg(app.to_owned(), Ink::Iris),
        seg(format!(" {verb} "), Ink::Text),
        seg(what.to_owned(), Ink::Gold),
        seg(".", Ink::Text),
    ])]
    .spacing(2.);
    if !sub.is_empty() {
        c = c.push(note(sub.to_owned()));
    }
    c.into()
}

/// "mod esc takes the keyboard and pointer back at once" with the key drawn as a key.
fn take_back<'a>(lead: &str) -> Element<'a, Message> {
    haiiro_iced::rich([
        seg(lead.to_owned(), Ink::Subtle),
        seg("mod esc", Ink::Gold),
        seg(" takes the keyboard and pointer back at once.", Ink::Subtle),
    ])
}

fn tick_row<'a>(r: &Remote, i: usize) -> Element<'a, Message> {
    let asked = r.asked[i];
    let on = asked && r.on[i];
    let here = i == r.cursor;
    let what = match ROWS[i] {
        Row::Keyboard => "keyboard",
        Row::Pointer => "pointer",
        Row::Touch => "touch",
        Row::Screen => "see the screen",
        Row::Clipboard => "clipboard",
    };
    let sub = if !asked {
        "not asked".to_owned()
    } else {
        match ROWS[i] {
            Row::Screen if r.windows => "a window: you pick it next".to_owned(),
            Row::Screen => match r.outputs.get(r.output) {
                Some(o) if r.outputs.len() > 1 => format!("{o} · s picks another"),
                Some(o) => o.clone(),
                None => String::new(),
            },
            Row::Clipboard => "through reliquary; off unless you tick it".to_owned(),
            _ => String::new(),
        }
    };
    let mark = haiiro_iced::label(if here { "»" } else { " " }).ink(Ink::Gold);
    let tick = haiiro_iced::deco(
        container(haiiro_iced::label(if on { "✓" } else { " " }).ink(Ink::Base))
            .center_x(16.)
            .center_y(16.),
    )
    .under(move |rd, bounds| {
        if on {
            haiiro_iced::draw::rect(rd, bounds, Ink::Gold.color());
        } else {
            let ink = if asked { Ink::InkHairline } else { Ink::Overlay };
            haiiro_iced::draw::outline(rd, bounds, 1., ink.color());
        }
    });
    let words = haiiro_iced::rich([
        seg(what.to_owned(), if asked { Ink::Text } else { Ink::Subtle }),
        seg(
            if sub.is_empty() {
                String::new()
            } else {
                format!("  {sub}")
            },
            Ink::Subtle,
        ),
    ]);
    let line = row![container(mark).width(12.), tick, words]
        .spacing(8.)
        .align_y(iced::Alignment::Center);
    let line =
        haiiro_iced::press(container(line).padding([3., 8.]).width(Length::Fill)).on_press(Message::Tick(i));
    if here {
        haiiro_iced::deco(line)
            .under(|rd, bounds| haiiro_iced::draw::rect(rd, bounds, Ink::Surface.color()))
            .into()
    } else {
        line.into()
    }
}

pub fn remote<'a>(q: &'a Question, r: &'a Remote, frame: Frame<'a, Message>) -> Element<'a, Message> {
    let mut list = column![].spacing(2.);
    for i in 0..ROWS.len() {
        list = list.push(tick_row(r, i));
    }
    let mut body = column![
        say(
            "A program wants to use this computer as if it were you.",
            Ink::Rose
        ),
        who(&q.app.name, "wants to", "control this pc", ""),
        list,
    ]
    .spacing(12.);
    if r.persist > 0 {
        body = body.push(hr()).push(
            SettingRow::new(format!("remember for {}", q.app.name))
                .first()
                .description("a remembered grant still shows the gold dot every time")
                .control(
                    Toggle::new(r.remember)
                        .words("on", "off")
                        .on_toggle(Message::Remember),
                ),
        );
    }
    body = body
        .push(
            row![
                InkButton::new("allow")
                    .gold()
                    .disabled(r.nothing())
                    .on_press(Message::Yes),
                InkButton::new("deny").love().on_press(Message::No),
            ]
            .spacing(8.),
        )
        .push(take_back(
            "While it runs: a gold dot and its name in the bar, a row in Lens with stop, and ",
        ))
        .push(note("Refused while locked."));
    let mut frame = frame
        .width(580.)
        .push(body)
        .foot(hint("j k", "row"))
        .foot(hint("space", "tick"));
    if r.asked[3] && r.outputs.len() > 1 && !r.windows {
        frame = frame.foot(hint("s", "screen"));
    }
    if r.persist > 0 {
        frame = frame.foot(hint("r", "remember"));
    }
    frame.foot(hint("y", "allow")).foot(hint("n", "deny")).into()
}

/// The layout, scaled into `size`, its outer edges in gold.
fn layout<'a>(screens: &'a [Screen], size: (f32, f32)) -> Element<'a, Message> {
    if screens.is_empty() {
        return Space::new().into();
    }
    let x0 = screens.iter().map(|s| s.x).min().unwrap_or(0);
    let y0 = screens.iter().map(|s| s.y).min().unwrap_or(0);
    let x1 = screens.iter().map(|s| s.x + s.w).max().unwrap_or(1);
    let y1 = screens.iter().map(|s| s.y + s.h).max().unwrap_or(1);
    let k = ((size.0 - 8.) / (x1 - x0).max(1) as f32).min((size.1 - 8.) / (y1 - y0).max(1) as f32);
    let place = move |s: &Screen| iced::Rectangle {
        x: 4. + (s.x - x0) as f32 * k,
        y: 4. + (s.y - y0) as f32 * k,
        width: s.w as f32 * k,
        height: s.h as f32 * k,
    };
    let boxes: Vec<iced::Rectangle> = screens.iter().map(place).collect();
    let free: Vec<(Screen, [bool; 4])> = screens
        .iter()
        .map(|s| (s.clone(), outer_edges(s, screens)))
        .collect();
    let drawing = haiiro_iced::deco(Space::new().width(size.0).height(size.1)).under(move |rd, bounds| {
        for (b, (_, edges)) in boxes.iter().zip(&free) {
            let r = iced::Rectangle {
                x: bounds.x + b.x,
                y: bounds.y + b.y,
                ..*b
            };
            haiiro_iced::draw::rect(rd, r, Ink::Surface.color());
            haiiro_iced::draw::outline(rd, r, 1., Ink::InkHairline.color());
            let gold = Ink::Gold.color();
            let [left, right, top, bottom] = *edges;
            if left {
                haiiro_iced::draw::rect(rd, iced::Rectangle { width: 3., ..r }, gold);
            }
            if right {
                haiiro_iced::draw::rect(
                    rd,
                    iced::Rectangle {
                        x: r.x + r.width - 3.,
                        width: 3.,
                        ..r
                    },
                    gold,
                );
            }
            if top {
                haiiro_iced::draw::rect(rd, iced::Rectangle { height: 3., ..r }, gold);
            }
            if bottom {
                haiiro_iced::draw::rect(
                    rd,
                    iced::Rectangle {
                        y: r.y + r.height - 3.,
                        height: 3.,
                        ..r
                    },
                    gold,
                );
            }
        }
    });
    let mut layers = stack![drawing];
    for s in screens {
        let b = place(s);
        layers = layers.push(
            container(haiiro_iced::label(s.name.clone()).ink(Ink::Text)).padding(Padding {
                top: b.y + 8.,
                left: b.x + 10.,
                ..Padding::ZERO
            }),
        );
    }
    layers.into()
}

/// Which edges of `s` (left, right, top, bottom) touch no other screen anywhere: where a
/// barrier can be. An edge half shared is drawn as free (the portal allows its free part).
pub fn outer_edges(s: &Screen, all: &[Screen]) -> [bool; 4] {
    let overlaps = |a0: i32, a1: i32, b0: i32, b1: i32| a0 < b1 && b0 < a1;
    let others = || all.iter().filter(move |o| *o != s);
    let covered_v = |x: i32| {
        others()
            .filter(|o| (o.x + o.w == x || o.x == x) && overlaps(s.y, s.y + s.h, o.y, o.y + o.h))
            .map(|o| (o.y + o.h).min(s.y + s.h) - o.y.max(s.y))
            .sum::<i32>()
            >= s.h
    };
    let covered_h = |y: i32| {
        others()
            .filter(|o| (o.y + o.h == y || o.y == y) && overlaps(s.x, s.x + s.w, o.x, o.x + o.w))
            .map(|o| (o.x + o.w).min(s.x + s.w) - o.x.max(s.x))
            .sum::<i32>()
            >= s.w
    };
    [
        !covered_v(s.x),
        !covered_v(s.x + s.w),
        !covered_h(s.y),
        !covered_h(s.y + s.h),
    ]
}

pub fn capture<'a>(q: &'a Question, c: &'a Capture, frame: Frame<'a, Message>) -> Element<'a, Message> {
    let body = column![
        say(
            format!("A program wants {} when you cross a screen edge.", c.what()),
            Ink::Rose
        ),
        who(
            &q.app.name,
            "wants to take the input at",
            "a screen edge",
            "it says which edge once you allow it; only the gold ones can be used",
        ),
        row![
            layout(&c.outputs, (260., 130.)),
            column![
                note("The pointer leaves through the edge and drives the other computer."),
                take_back(""),
            ]
            .spacing(6.)
            .width(Length::Fill),
        ]
        .spacing(14.),
        row![
            InkButton::new("allow").gold().on_press(Message::Yes),
            InkButton::new("deny").love().on_press(Message::No),
            container(note(
                "asked once per program · an edge that isn't on a real screen is refused"
            ))
            .align_right(Length::Fill),
        ]
        .spacing(8.)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(12.);
    frame
        .width(700.)
        .push(body)
        .foot(hint("y", "allow"))
        .foot(hint("n", "deny"))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_dialog_gives_at_most_what_was_asked() {
        let q = json!({"kind": "remote_desktop", "keyboard": true, "pointer": true, "touch": false,
            "clipboard": true, "screen": true, "outputs": ["DP-1", "HDMI-A-1"], "persist": 2});
        let mut r = Remote::read(&q);
        assert_eq!(r.on, [true, true, false, true, false], "the clipboard starts off");
        r.tick(2);
        assert!(!r.on[2], "touch wasn't asked: it can't be ticked");
        r.tick(4);
        r.next_screen();
        r.remember = true;
        assert_eq!(
            r.answer(true),
            json!({"response": 0, "keyboard": true, "pointer": true, "touch": false,
                   "clipboard": true, "output": "HDMI-A-1", "remember": true})
        );
        r.tick(3);
        assert_eq!(r.answer(true)["output"], Value::Null, "no screen once unticked");
        assert_eq!(r.answer(false), json!({"response": 1}));
        // j k skip what wasn't asked
        r.cursor = 1;
        r.step(true);
        assert_eq!(r.cursor, 3);
        for i in [0, 1, 3, 4] {
            if r.on[i] {
                r.tick(i);
            }
        }
        assert!(r.nothing());
    }

    #[test]
    fn remember_needs_the_app_to_ask_to_persist() {
        let mut r = Remote::read(&json!({"keyboard": true, "persist": 0}));
        r.remember = true;
        assert_eq!(r.answer(true)["remember"], false);
        assert_eq!(r.answer(true)["output"], Value::Null);
    }

    #[test]
    fn outer_edges_are_where_no_screen_is() {
        let s = |name: &str, x, y, w, h| Screen {
            name: name.into(),
            x,
            y,
            w,
            h,
        };
        let all = vec![s("DP-1", 0, 0, 1920, 1080), s("HDMI-A-1", 1920, 0, 1920, 1080)];
        assert_eq!(outer_edges(&all[0], &all), [true, false, true, true]);
        assert_eq!(outer_edges(&all[1], &all), [false, true, true, true]);
        // a shorter neighbour leaves part of the edge free
        let all = vec![s("a", 0, 0, 1920, 1080), s("b", 1920, 0, 1280, 720)];
        assert!(outer_edges(&all[0], &all)[1]);
    }

    #[test]
    fn the_capture_dialog_reads_the_layout() {
        let c = Capture::read(&json!({"keyboard": true, "pointer": true,
            "outputs": [{"name": "DP-1", "x": 0, "y": 0, "width": 1920, "height": 1080}]}));
        assert_eq!(c.what(), "your keyboard and pointer");
        assert_eq!(c.outputs[0].w, 1920);
        assert_eq!(c.answer(true), json!({"response": 0}));
        assert_eq!(c.answer(false), json!({"response": 1}));
    }
}
