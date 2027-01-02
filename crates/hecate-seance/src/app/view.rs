//! What is drawn around the grid (the SeanceTabs and SeanceStates boards).

use haiiro_iced::iced::widget::{Row, center, column, container, mouse_area, opaque, row, space, stack};
use haiiro_iced::iced::{self, Alignment, Background, Border, Element, Length, Point, padding, window};
use haiiro_iced::text::cells;
use haiiro_iced::{Ink, Role, Seg, by_id, card, deco, draw, keycap, rich, seg, text, veil};
use hecate_seance::foot::{self, Answer, Question, Status};
use hecate_seance::widget::{Exit, Grid, Progress, plain};

use super::keys::{TERM, cap_of};
use super::{App, Message, Over, Win, hand};
use crate::tabs::{Body, Name, Tab, took};

/// The room between the window's edge and what is in it.
pub const EDGE: f32 = 5.;
/// The tab line, with the hairline under it.
pub(super) const TABS: f32 = 33.;
/// The longest name in the tab line, in cells.
const LONGEST: usize = 32;
const CELL: f32 = 8.;

pub type El<'a> = Element<'a, Message>;

pub fn tint(ink: Ink) -> container::Style {
    container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    }
}

fn say<'a>(words: impl Into<String>, ink: Ink) -> El<'a> {
    text(Role::Body, words).ink(ink).into()
}

fn nothing<'a>() -> El<'a> {
    space().into()
}

/// How much of the window's height isn't the grid's.
pub fn chrome(app: &App, win: &Win) -> f32 {
    let mut out = 0.;
    if app.pad.on.is_none() {
        if app.has_tab_line(win) {
            out += TABS;
        }
        if app.config.status_always {
            out += foot::STATUS;
        }
    }
    out
}

/// A name of a tab, cut in the middle of nothing: the start says which it is.
fn short(name: &str) -> String {
    plain(name, LONGEST)
}

impl App {
    pub fn view(&self, id: window::Id) -> El<'_> {
        let Some(win) = self.windows.get(&id) else {
            return nothing();
        };
        if self.pad.on.is_some() && self.front == Some(id) {
            return self.pad_view(id, win);
        }
        // Every part has its place, there or not, so that none gets another's state.
        let tabs = if self.has_tab_line(win) {
            self.tab_line(id, win)
        } else {
            nothing()
        };
        let window = column![tabs, self.body(id, win)];
        container(window)
            .padding(EDGE)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| tint(Ink::Surface))
            .into()
    }

    // ---- the tab line ----

    fn tab_line<'a>(&'a self, id: window::Id, win: &'a Win) -> El<'a> {
        let names: Vec<Name> = win.tabs.iter().map(|t| t.name(&self.dirs.home)).collect();
        let wide = |i: usize| tab_width(&names[i], &win.tabs[i], i);
        let room = win.size.width - 2. * EDGE - 20.;
        let (from, to) = fitting(win.tabs.len(), win.at, room, wide);
        let used: f32 = (from..to).map(wide).sum();
        let tabs = (from..to).map(|i| {
            let tab = &win.tabs[i];
            let part = tab_part(i, &names[i], tab, i == win.at);
            let press = card(("tab", tab.id), part).on_press(Message::Show(id, tab.id));
            mouse_area(press)
                .on_middle_press(Message::CloseTab(tab.id))
                .into()
        });
        let line = row![
            Row::with_children(tabs),
            space().width(Length::Fill),
            self.tab_keys(room - used - 2. * CELL),
        ]
        .align_y(Alignment::Center);
        let hair = match win.tab().and_then(|t| t.said.progress) {
            Some(progress) => progress_line(progress),
            None => container(space().width(Length::Fill).height(1))
                .style(|_| tint(Ink::InkHairline))
                .into(),
        };
        column![
            container(line)
                .padding([0., 10.])
                .height(TABS - 2.)
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .clip(true),
            container(hair)
                .height(2)
                .align_y(iced::alignment::Vertical::Bottom),
        ]
        .into()
    }

    /// What makes, closes and changes tabs, as far as it fits.
    fn tab_keys<'a>(&self, room: f32) -> El<'a> {
        let one = |run: &str| cap_of(&self.keymap, TERM, run);
        let both = |a: &str, b: &str| {
            let (a, b) = (one(a)?, one(b)?);
            Some(format!("{a} {}", b.rsplit(' ').next().unwrap_or_default()))
        };
        let numbers = one("tab_at 1").map(|cap| format!("{cap}-9"));
        let keys = [
            (one("tab_new"), "new"),
            (one("close"), "close"),
            (both("tab -1", "tab 1"), "next to it"),
            (numbers, "by number"),
        ];
        let keys: Vec<(String, &str)> = keys.into_iter().filter_map(|(k, w)| Some((k?, w))).collect();
        const SAME: &str = "ctrl shift ";
        let same = !keys.is_empty() && keys.iter().all(|(k, _)| k.starts_with(SAME));
        let keys: Vec<(String, String)> = keys
            .into_iter()
            .map(|(k, w)| {
                (
                    k.strip_prefix(SAME).filter(|_| same).unwrap_or(&k).to_owned(),
                    w.to_owned(),
                )
            })
            .collect();
        let first = if same { 14. * CELL } else { 0. };
        if room < first + 14. * CELL {
            return nothing();
        }
        let hints = foot::key_hints(&keys, room - first);
        if same {
            row![keycap(SAME.trim()), say("+", Ink::Subtle), hints]
                .spacing(CELL)
                .align_y(Alignment::Center)
                .into()
        } else {
            hints
        }
    }

    // ---- the grid and what lies over it ----

    fn body<'a>(&'a self, id: window::Id, win: &'a Win) -> El<'a> {
        let Some(tab) = win.tab() else {
            return nothing();
        };
        let zoom = self.zoom_of(id, win);
        let grid = self.grid_view(win, tab, zoom);
        // what covers the bottom, and how far the grid goes up for it
        let line = |there: bool| if there { foot::STATUS } else { 0. };
        let says = tab.hand().is_some_and(hand::Hand::says);
        let tabs = if self.has_tab_line(win) { TABS } else { 0. };
        let lift = match tab.term().map(|t| t.frame()) {
            Some(frame) if says => {
                let below = frame.cursor.as_ref().map_or(0, |c| c.row + 1);
                let below = Grid::at(Point::ORIGIN, zoom).cells(below, 0..1);
                let height = win.size.height - 2. * EDGE - tabs;
                (below.y + foot::STATUS - height).clamp(0., (below.y - below.height).max(0.))
            }
            _ => 0.,
        };
        let covered = line(says || self.config.status_always || win.notice.is_some());
        let list = self.list_view(tab, zoom, lift, covered, false);
        // a program's own question waits, out of the way, under the one about closing
        let behind = if win.closing.is_some() && tab.hand().is_some_and(|h| h.asks()) {
            opaque(veil(true))
        } else {
            nothing()
        };
        let foot = (self.close_foot(id, win)).unwrap_or_else(|| self.foot_view(id, win, tab));
        let help = if win.help {
            self.help_view(win, tab)
        } else {
            nothing()
        };
        let size = match (win.sized, tab.term()) {
            (Some(_), Some(term)) => size_view(term.frame().size.cols, term.frame().size.rows),
            _ => nothing(),
        };
        stack![grid, list, behind, foot, help, size]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    pub(super) fn grid_view<'a>(
        &'a self,
        win: &'a Win,
        tab: &'a Tab,
        zoom: hecate_seance::widget::Zoom,
    ) -> El<'a> {
        let Body::Open { term, hand } = &tab.body else {
            return container(space()).width(Length::Fill).height(Length::Fill).into();
        };
        let look = hand::Look {
            zoom,
            scale: win.scale,
            focused: win.focused
                && !win.help
                && self.pad.menu.is_none()
                && (tab.is_live() || hand.section().is_some()),
            pad: self.pad.on.filter(|_| win.focused),
            held: self.pad.held(),
            foot: if self.config.status_always && self.pad.on.is_none() {
                foot::STATUS
            } else {
                0.
            },
        };
        let tab = tab.id;
        let view = hand.view(term, look).map(move |m| Message::Hand(tab, m));
        // by its number, so that what is held down in one tab isn't in the next
        by_id([(tab, view)]).into()
    }

    /// The suggestions over the grid.
    pub(super) fn list_view<'a>(
        &'a self,
        tab: &'a Tab,
        zoom: hecate_seance::widget::Zoom,
        lift: f32,
        covered: f32,
        pad: bool,
    ) -> El<'a> {
        let Body::Open { hand, .. } = &tab.body else {
            return nothing();
        };
        let around = hand::Around {
            zoom,
            lift,
            covered,
            pad,
            home: &self.dirs.home,
        };
        let tab = tab.id;
        by_id([(tab, hand.suggestions(around).map(move |m| Message::Hand(tab, m)))]).into()
    }

    /// What Seance says for itself: why a tab is over, a notice, or how things are.
    fn foot_view<'a>(&'a self, id: window::Id, win: &'a Win, tab: &'a Tab) -> El<'a> {
        if let Body::Failed(error) = &tab.body {
            return foot::foot([win.when_seen(id, failed(tab, error).view())]);
        }
        // the terminal's own side has the foot in its modes
        if tab.hand().is_some_and(|h| h.section().is_some() || h.asks()) {
            return nothing();
        }
        if let Some((words, ink)) = &win.notice {
            let line = Status::new("SEANCE").ink(Ink::Muted).left(words.clone(), *ink);
            return foot::foot([line.view()]);
        }
        if tab.ended.is_some() {
            return foot::foot([win.when_seen(id, over_keys(held(tab), tab.id))]);
        }
        if self.config.status_always {
            return foot::foot([self.status(win, tab).view()]);
        }
        nothing()
    }

    /// `TERM  nu  at the prompt … 164×46`
    pub(super) fn status(&self, win: &Win, tab: &Tab) -> Status {
        let name = tab.name(&self.dirs.home);
        let front = tab.said.front.as_ref();
        let program = front.map_or(name.short.clone(), |f| f.name.clone());
        let mut line = Status::new("TERM").left(program.clone(), Ink::Text);
        if front.is_some_and(|f| f.first) && !tab.is_command() && tab.said.running.is_none() {
            line = line.left("at the prompt", Ink::Subtle);
        } else if name.long != program {
            line = line.left(name.long, Ink::Subtle);
        }
        if win.help {
            line = line.note(
                "the keys are a keymap file, as Satchel's and Scribe's are",
                Ink::Subtle,
            );
        }
        match tab.term() {
            Some(term) => {
                let size = term.frame().size;
                line.right(format!("{}×{}", size.cols, size.rows))
            }
            None => line,
        }
    }
}

/// Which tabs are shown: the one in front, and as many beside it as fit.
fn fitting(count: usize, at: usize, room: f32, wide: impl Fn(usize) -> f32) -> (usize, usize) {
    let (mut from, mut to) = (at, (at + 1).min(count));
    let mut used = if at < count { wide(at) } else { 0. };
    loop {
        let before = (from, to);
        if to < count && used + wide(to) <= room {
            used += wide(to);
            to += 1;
        }
        if from > 0 && used + wide(from - 1) <= room {
            from -= 1;
            used += wide(from);
        }
        if before == (from, to) {
            return (from, to);
        }
    }
}

fn percent(progress: Progress) -> Option<(u8, Ink)> {
    match progress {
        Progress::Part(part) => Some((part, Ink::Foam)),
        Progress::Paused(part) => Some((part, Ink::Gold)),
        Progress::Failed(part) => Some((part, Ink::Love)),
        Progress::None | Progress::Busy => None,
    }
}

fn tab_width(name: &Name, tab: &Tab, i: usize) -> f32 {
    let mut out = (cells(&short(&name.short)) + (i + 1).to_string().len() + 3) as f32 * CELL;
    if name.root {
        out += 6. * CELL;
    }
    if tab.said.progress.and_then(percent).is_some() {
        out += 5. * CELL;
    }
    if tab.mark.is_some() {
        out += 2. * CELL;
    }
    out
}

fn tab_part<'a>(i: usize, name: &Name, tab: &Tab, on: bool) -> El<'a> {
    let (number, ink) = if on {
        (Ink::Pine.on(), Ink::Pine.on())
    } else {
        (Ink::Muted, Ink::Subtle)
    };
    let words = [
        seg((i + 1).to_string(), number),
        seg(format!(" {}", short(&name.short)), ink),
    ];
    let mut part = Row::new()
        .push(rich(words))
        .spacing(CELL)
        .align_y(Alignment::Center);
    if name.root {
        part = part.push(root());
    }
    if let Some((percent, ink)) = tab.said.progress.and_then(percent) {
        part = part.push(say(format!("{percent}%"), if on { Ink::Pine.on() } else { ink }));
    }
    if let Some(mark) = tab.mark {
        let ink = mark.ink();
        part = part.push(container(space().width(8).height(8)).style(move |_| tint(ink)));
    }
    container(part)
        .padding([0., CELL])
        .height(20)
        .align_y(Alignment::Center)
        .style(move |_| {
            if on {
                tint(Ink::Pine)
            } else {
                container::Style::default()
            }
        })
        .into()
}

/// The program in front runs as root.
pub(super) fn root<'a>() -> El<'a> {
    deco(text(Role::Caption, "root").ink(Ink::Gold.on()))
        .padding([1., 4.])
        .under(|r, at| draw::rect(r, at, Ink::Gold))
        .into()
}

/// How far a program says it is, along the tab line.
fn progress_line<'a>(progress: Progress) -> El<'a> {
    let (part, ink) = percent(progress).unwrap_or((100, Ink::InkMuted));
    deco(space().width(Length::Fill).height(2))
        .under(move |r, at| {
            draw::rect(r, at, Ink::InkTrack);
            let width = (at.width * f32::from(part) / 100.).round();
            draw::rect(r, iced::Rectangle { width, ..at }, ink);
        })
        .into()
}

/// The size in cells, while the window changes.
fn size_view<'a>(cols: u16, rows: u16) -> El<'a> {
    let words = row![
        text(Role::Nav, cols.to_string()),
        text(Role::Nav, "×").ink(Ink::Subtle),
        text(Role::Nav, rows.to_string()),
    ];
    center(container(words).padding([4, 16]).style(|_| container::Style {
        border: Border {
            color: Ink::HighlightHigh.color(),
            width: 1.,
            radius: 0.into(),
        },
        ..tint(Ink::Overlay)
    }))
    .into()
}

/// A tab whose program ended and that stays to be read.
fn held(tab: &Tab) -> Status {
    let line = Status::new("HELD");
    let Some(ended) = tab.ended else { return line };
    let ink = match ended.exit {
        Exit::Code(0) => Ink::Foam,
        _ => Ink::Love,
    };
    line.left(ended.words(), ink)
        .left(took(ended.ran), Ink::Subtle)
        .key("enter", "close")
        .key("r", "again")
}

/// The line, with what its keys do also a click away.
fn over_keys<'a>(line: Status, tab: u64) -> El<'a> {
    // the words are the keys' own: a click on the line closes nothing by accident
    let line = line.view();
    mouse_area(line)
        .on_double_click(Message::Over(tab, Over::Close))
        .into()
}

/// A command that can't be started. Seance says so at the foot, in its own ink.
pub(super) fn failed<'a>(tab: &Tab, error: &hecate_seance::widget::StartError) -> Question<'a, Message> {
    let why = match error.error.kind() {
        std::io::ErrorKind::NotFound => "no such program".to_owned(),
        std::io::ErrorKind::PermissionDenied => "it may not be run".to_owned(),
        _ => plain(&error.error.to_string(), 200),
    };
    let program = plain(&error.program, 100);
    let words: [Seg; 3] = [
        seg("cannot start ", Ink::Text),
        seg(program, Ink::Iris),
        seg(format!(": {why}"), Ink::Text),
    ];
    let mut question = Question::new("seance", words).love().answer(Answer::safe(
        "close",
        "enter",
        Message::Over(tab.id, Over::Close),
    ));
    if tab.is_command() {
        question = question.answer(Answer::other(
            "a shell here",
            "s",
            Message::Over(tab.id, Over::Shell),
        ));
    }
    question
}

/// Something along the bottom, over the grid.
pub(super) fn bottom<'a>(content: El<'a>) -> El<'a> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(padding::top(0))
        .align_y(iced::alignment::Vertical::Bottom)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_in_front_is_always_shown_with_its_neighbours() {
        let same = |_| 100.;
        assert_eq!(fitting(3, 0, 1000., same), (0, 3));
        assert_eq!(fitting(9, 4, 350., same), (3, 6));
        assert_eq!(fitting(9, 8, 350., same), (6, 9));
        assert_eq!(fitting(9, 0, 50., same), (0, 1));
    }
}
