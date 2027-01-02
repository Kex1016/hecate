//! Every key, on one sheet (the SeanceHelp board). What is bound otherwise is shown as it is bound, and
//! what isn't bound is left out.

use haiiro_iced::iced::widget::{Column, Row, column, container, opaque, row, space};
use haiiro_iced::iced::{Alignment, Length, padding};
use haiiro_iced::{Ink, Role, label, scroll, text};
use hecate_seance::suggest::Enter;

use super::keys::{TERM, cap_of};
use super::view::{El, bottom, tint};
use super::{App, Win, hand};
use crate::tabs::Tab;

const SAME: &str = "ctrl shift ";
/// The narrowest a column can be.
const COLUMN: f32 = 330.;

/// The commands of a line, what they do, and something about it.
type Line = (&'static [&'static str], &'static str, &'static str);

const PROMPT: &[Line] = &[
    (&["copy"], "copy", ""),
    (&["paste"], "paste", ""),
    (&["paste primary"], "paste the selection", ""),
    (&["tab_new"], "new tab", "same folder"),
    (&["window_new"], "new window", ""),
    (&["close"], "close the tab", "asks if busy"),
    (&["tab -1", "tab 1"], "previous, next tab", ""),
    (&["tab_at 1", "tab_at 9"], "tab by number", ""),
    (&["tab_move -1", "tab_move 1"], "move the tab", ""),
    (&["scroll"], "scroll mode", ""),
    (&["find"], "find", ""),
    (&["links"], "open a link", ""),
    (&["command -1", "command 1"], "previous, next command", ""),
    (&["size 1", "size -1", "size 0"], "text size", "16, 32, 48"),
    (&["forget"], "forget the scrollback", ""),
    (&["reset"], "reset the terminal", ""),
    (&["help"], "this sheet", ""),
];

const SCROLL: &[Line] = &[
    (&["move line 1", "move line -1"], "a line", ""),
    (&["move page 1", "move page -1"], "a page", "space too"),
    (&["move top", "move bottom"], "oldest, newest line", ""),
    (&["command -1", "command 1"], "previous, next command", ""),
    (&["output"], "this command's output", ""),
    (&["edit"], "open it in scribe", ""),
    (&["find"], "find", ""),
    (&["match -1", "match 1"], "older, newer match", ""),
    (&["select"], "select", ""),
    (&["select lines"], "whole lines", ""),
    (&["select block"], "a block", ""),
    (&["copy", "copy joined"], "copy, as one line", ""),
    (&["find selection"], "find the selection", ""),
    (&["links"], "links", ""),
    (&["back"], "back to the prompt", "q and i too"),
    (&["help"], "this sheet", ""),
];

/// While a nushell command is typed. These can't be bound otherwise.
const LIST: [(&str, &str, &str); 5] = [
    ("tab", "take the suggestion", "or ask for some"),
    ("down up", "move in the list", ""),
    ("enter", "take the one moved to", "else runs the line"),
    ("esc", "close the list", ""),
    ("ctrl space", "open, or fold the details", ""),
];

const MOUSE: [(&str, &str, &str); 8] = [
    ("wheel", "scroll", "enters scroll mode"),
    ("drag", "select", ""),
    ("double, triple", "a word, a line", ""),
    ("ctrl drag", "a block", ""),
    ("shift drag", "select inside nvim, btop", ""),
    ("middle click", "paste the selection", ""),
    ("ctrl click", "open a link", ""),
    ("right click", "the menu", ""),
];

impl App {
    pub(super) fn help_view<'a>(&'a self, win: &'a Win, tab: &'a Tab) -> El<'a> {
        let lines = |section: &str, lines: &[Line], same: bool| -> Vec<(String, String, String)> {
            let line = |(runs, does, note): &Line| {
                let caps: Vec<String> = runs
                    .iter()
                    .filter_map(|run| cap_of(&self.keymap, section, run))
                    .collect();
                let (first, rest) = caps.split_first()?;
                let mut keys = vec![
                    first
                        .strip_prefix(SAME)
                        .filter(|_| same)
                        .unwrap_or(first)
                        .to_owned(),
                ];
                for cap in rest {
                    let cap = cap.strip_prefix(SAME).unwrap_or(cap);
                    keys.push(cap.to_owned());
                }
                let keys = if runs[0] == "tab_at 1" {
                    keys.join("-")
                } else {
                    keys.join(" ")
                };
                Some((keys, (*does).to_owned(), (*note).to_owned()))
            };
            lines.iter().filter_map(line).collect()
        };
        let prompt = lines(TERM, PROMPT, true);
        let scrolled = lines("scroll", SCROLL, false);
        let fixed = |(a, b, c): &(&str, &str, &str)| ((*a).to_owned(), (*b).to_owned(), (*c).to_owned());
        let mouse = MOUSE.iter().map(fixed).collect();
        let suggests = tab.hand().is_some_and(hand::Hand::suggests);
        let room = win.size.width - 2. * super::view::EDGE - 24.;
        let columns = ((room / COLUMN) as usize).clamp(1, 4);
        let list = suggests.then(|| {
            let runs = self.config.suggestions.enter == Enter::Run;
            let list = LIST.iter().filter(|(key, ..)| !(runs && *key == "enter"));
            block("suggestions in nushell", list.map(fixed).collect(), columns)
        });
        let all = column![
            block(
                "at the prompt: ctrl shift and a key (everything else goes to the program)",
                prompt,
                columns
            ),
            list,
            block("scroll mode: single keys", scrolled, columns),
            block("the mouse", mouse, columns),
        ]
        .spacing(4);
        let sheet = column![
            container(space().width(Length::Fill).height(3)).style(|_| tint(Ink::HighlightMed)),
            container(scroll(container(all).padding(padding::right(8))).height(Length::Shrink))
                .padding(padding::top(8).right(12).bottom(10).left(12))
                .max_height((win.size.height - 80.).max(60.)),
            self.status(win, tab).view(),
        ];
        bottom(opaque(
            container(sheet).width(Length::Fill).style(|_| tint(Ink::Overlay)),
        ))
    }
}

/// Lines from the left to the right, then down.
fn block<'a>(head: &str, lines: Vec<(String, String, String)>, columns: usize) -> El<'a> {
    let mut all = Column::new().spacing(3).push(label(head).ink(Ink::InkMuted));
    let mut lines = lines.into_iter().peekable();
    while lines.peek().is_some() {
        let mut across = Row::new().spacing(24);
        for _ in 0..columns {
            across = across.push(match lines.next() {
                Some(line) => part(line),
                None => space().width(Length::Fill).into(),
            });
        }
        all = all.push(across);
    }
    all.into()
}

fn part<'a>((keys, does, note): (String, String, String)) -> El<'a> {
    // a key that isn't on ctrl shift says so in full, and a chord is never cut
    let line = row![
        text(Role::Body, format!("{keys:<3}")).ink(Ink::Gold),
        container(text(Role::Body, does)).width(Length::Fill).clip(true),
        text(Role::Body, note).ink(Ink::Subtle),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    container(line).width(Length::Fill).height(20).clip(true).into()
}
