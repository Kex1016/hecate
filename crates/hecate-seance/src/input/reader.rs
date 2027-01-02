//! The half of the input that lives beside the terminal, on its thread: scroll mode, what is selected,
//! what is looked for, and the letters on links. The window's half ([`super::Hand`]) says what to do;
//! this one does it and tells with every frame how things are ([`Seen`]).

use std::ops::Range;

use haiiro_iced::tokens::palette;

use super::find::{Finder, Hit, Query};
use super::links::{self, Link};
use super::mouse::Pointing;
use super::rows::{self, Ledger, Text, screen};
use crate::vt::fmt::{Format, Formatter};
use crate::vt::grid_ref::TrackedGridRef;
use crate::vt::point::{Coordinate, Point};
use crate::vt::screen::{CellWide, RowSemanticPrompt};
use crate::vt::selection::gesture::{
    Behavior, Behaviors, DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent,
};
use crate::vt::selection::{Order, Selection};
use crate::vt::terminal::ScrollViewport;
use crate::widget::{self, CommandState, Core, Guest, Over, Paint, Spot};

/// Marks of the scrollback line, which is no more than a screen high.
const MARKS: u64 = 1024;

/// How the terminal is, sent along with every frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// The last thing the window said that was done.
    pub heard: u64,
    /// The row in view that scroll mode is on.
    pub place: Option<u16>,
    /// The rows in view that the command printed which that row is part of.
    pub block: Option<Range<u16>>,
    pub command: Option<Current>,
    /// The place is gone: another program took the screen, or the text was thrown away.
    pub lost: bool,
    /// Lines that came while older ones were read.
    pub new: u64,
    /// Where commands began, as a part of everything that is kept, and if one failed.
    pub cuts: Vec<(f32, bool)>,
    /// Where something was found, the same way.
    pub found_at: Vec<f32>,
    pub found: Option<Found>,
    pub selected: Option<Selected>,
    /// The lowest row in view that has a link with letters.
    pub lowest: Option<u16>,
    /// What stands before the cursor, while the newest line is in view and no program has the screen.
    pub before: Option<Before>,
}

/// The end of the line on the screen, up to the cursor. It may be what somebody types, so it goes to no log.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Before {
    pub text: String,
    /// The cursor is on the last column, where it can also stand on the letter that was just written.
    pub edge: bool,
}

impl Before {
    /// This many cells are read.
    const MOST: usize = 48;
}

impl std::fmt::Debug for Before {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Before")
    }
}

/// The command under scroll mode's row.
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub text: String,
    pub state: CommandState,
    pub took: std::time::Duration,
    /// Rows of its output.
    pub lines: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub count: usize,
    /// Which one it is on, from the newest.
    pub nth: Option<usize>,
    /// The row in view of that one.
    pub row: Option<u16>,
    /// How many rows there are, and how many commands have it.
    pub lines: u64,
    pub commands: usize,
    pub done: bool,
    /// There are more than are counted.
    pub full: bool,
    pub wrong: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    pub lines: usize,
    pub letters: usize,
}

/// What this half tells the other between frames.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// Text for the clipboard, because it was asked for.
    Copy(String),
    /// Text that was selected with the mouse.
    Primary(String),
    /// What became of a paste.
    Paste(u64, widget::Paste),
    /// A command's output, for the editor.
    Output(String),
    /// There is nothing like that here, and why.
    Nothing(&'static str),
    /// The mouse let go of a selection.
    Dragged,
    /// The links in view, not looked at closer yet.
    Links(u64, Vec<Link>),
    /// What is under the pointer.
    Under(u64, Vec<Link>),
    /// The text that is selected, for finding it.
    Look(String),
    /// Which of the links that have letters the pointer is on.
    Label(u64, usize),
    /// The command under the menu, by the number of its row, and how many rows it printed.
    Printed(u64, Option<(u64, u64)>),
}

/// Where scroll mode goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Lines(i32),
    Pages(i32),
    Oldest,
    Newest,
    /// To the command before or after.
    Commands(i32),
}

/// Along a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Along {
    Left,
    Right,
    Start,
    End,
    WordBack,
    WordOn,
}

/// What selecting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Letters,
    Lines,
    Block,
}

struct Chosen {
    kind: Kind,
    from: TrackedGridRef<'static>,
}

struct Labelled {
    link: Link,
    label: String,
}

#[derive(Default)]
pub struct Reader {
    pub heard: u64,
    /// Rows at the foot that Seance's own lines cover.
    pub cover: u16,
    ledger: Ledger,
    find: Option<Finder>,
    /// The place that was last brought into view.
    shown: Option<Hit>,
    place: Option<TrackedGridRef<'static>>,
    chosen: Option<Chosen>,
    selected: Option<Selected>,
    gesture: Option<Gesture<'static>>,
    labels: Vec<Labelled>,
    typed: String,
    picked: Option<usize>,
    /// The number of the row after the last one, when the view left the newest lines.
    left: Option<u64>,
    alternate: bool,
    pub pointing: Pointing,
}

impl Reader {
    fn sync(&mut self, core: &Core) {
        let vt = core.vt();
        let same = self.ledger.sync(vt);
        let total = self.ledger.number(rows::total(vt));
        if !same {
            if let Some(find) = &mut self.find {
                find.restart(total);
            }
            self.shown = None;
            self.labels.clear();
            self.left = self.left.map(|_| total);
        }
        let alternate = !matches!(vt.active_screen(), Ok(crate::vt::screen::Screen::Primary));
        if std::mem::replace(&mut self.alternate, alternate) != alternate {
            // these are places on the other screen
            self.place = None;
            self.chosen = None;
            self.selected = None;
        }
    }

    // --- the view

    /// The first row in view, and how many there are of each.
    fn view(core: &Core) -> (u64, u64, u64) {
        let bar = core.vt().scrollbar();
        let rows = u64::from(core.size().rows);
        bar.map_or((0, rows, rows), |bar| (bar.offset, rows, bar.total))
    }

    /// The rows in view that nothing lies over. With the newest line in view the window moves the grid
    /// up instead, so there all of them count.
    fn clear(&self, core: &Core) -> Range<u64> {
        let (top, rows, total) = Self::view(core);
        let cover = u64::from(self.cover).min(rows / 2);
        let cover = if top + rows >= total { 0 } else { cover };
        top..top + rows - cover
    }

    /// Scrolls so that `row` is in view: just so, or to a third from the top when it was far off.
    fn show(&mut self, core: &mut Core, row: u64, near: bool) {
        let clear = self.clear(core);
        if clear.contains(&row) {
            return;
        }
        let rows = clear.end - clear.start;
        let top = if !near {
            row.saturating_sub(rows / 3)
        } else if row < clear.start {
            row
        } else {
            let rows = u64::from(core.size().rows);
            (row + 1 + u64::from(self.cover)).saturating_sub(rows)
        };
        core.scroll(ScrollViewport::Row(top as usize));
    }

    fn set_place(&mut self, core: &mut Core, col: u16, row: u64) {
        let row = row.min(rows::total(core.vt()).saturating_sub(1));
        let mut col = col.min(rows::cols(core.vt()) - 1);
        let tail = |col| {
            let cell = core
                .vt()
                .grid_ref(screen(col, row))
                .and_then(|at| at.cell()?.wide());
            matches!(cell, Ok(CellWide::SpacerTail))
        };
        if col > 0 && tail(col) {
            col -= 1;
        }
        self.place = core.vt().track_grid_ref(screen(col, row)).ok();
        self.choose(core);
        core.redraw();
    }

    fn place(&self) -> Option<(u16, u64)> {
        self.place.as_ref().and_then(rows::place)
    }

    /// The row the cursor is in.
    fn cursor(core: &Core) -> u64 {
        let vt = core.vt();
        vt.scrollback_rows().unwrap_or(0) as u64 + u64::from(vt.cursor_y().unwrap_or(0))
    }

    /// Begins scroll mode where the cursor is, or on the lowest row that is seen.
    pub fn enter(&mut self, core: &mut Core) {
        self.sync(core);
        if self.place().is_some() {
            return;
        }
        let clear = self.clear(core);
        let row = Self::cursor(core).clamp(clear.start, clear.end - 1);
        self.set_place(core, 0, row);
    }

    /// Back to the program: nothing of this half stays on the screen.
    pub fn leave(&mut self, core: &mut Core) {
        self.place = None;
        self.end_find(core);
        self.unselect(core);
        self.unlabel(core);
        core.scroll(ScrollViewport::Bottom);
        core.redraw();
    }

    /// The wheel. The row stays the same while it is in view.
    pub fn wheel(&mut self, core: &mut Core, by: i32) {
        self.sync(core);
        core.scroll(ScrollViewport::Delta(by as isize));
        let clear = self.clear(core);
        match self.place() {
            Some((col, row)) if !clear.contains(&row) => {
                self.set_place(core, col, row.clamp(clear.start, clear.end - 1));
            }
            Some(_) => {}
            None => self.enter(core),
        }
    }

    /// The handle of the scrollback line was moved here, from 0 to 1.
    pub fn track(&mut self, core: &mut Core, to: f32) {
        let (_, rows, total) = Self::view(core);
        let middle = (f64::from(to.clamp(0., 1.)) * total as f64) as u64;
        let top = middle.saturating_sub(rows / 2);
        core.scroll(ScrollViewport::Row(top as usize));
        self.wheel(core, 0);
    }

    pub fn step(&mut self, core: &mut Core, step: Step) {
        self.enter(core);
        let Some((col, row)) = self.place() else { return };
        let last = rows::total(core.vt()).saturating_sub(1);
        let clear = self.clear(core);
        let page = (clear.end - clear.start).saturating_sub(1).max(1);
        let by = |n: i32, size: u64| row.saturating_add_signed(i64::from(n) * size as i64).min(last);
        let (to, near) = match step {
            Step::Lines(n) => (by(n, 1), true),
            Step::Pages(n) => {
                core.scroll(ScrollViewport::Delta(n as isize * page as isize));
                (by(n, page), true)
            }
            Step::Oldest => (0, true),
            Step::Newest => (Self::cursor(core).min(last), true),
            Step::Commands(n) => {
                let all: Vec<u64> = core.commands().map(|(row, _)| row).collect();
                if all.is_empty() {
                    core.say(Told::Nothing("this shell doesn't mark its commands"));
                    return;
                }
                let before = all.partition_point(|r| *r < row);
                let to = if n < 0 {
                    before.checked_sub(n.unsigned_abs() as usize).map(|n| all[n])
                } else {
                    let on = all.get(before) == Some(&row);
                    all.get(before + usize::from(on) + n as usize - 1).copied()
                };
                match to {
                    Some(to) => (to, false),
                    None if n < 0 => (all[0].min(row), false),
                    None => (Self::cursor(core).max(row).min(last), true),
                }
            }
        };
        self.show(core, to, near);
        self.set_place(core, col, to);
    }

    pub fn along(&mut self, core: &mut Core, along: Along) {
        self.enter(core);
        let Some((col, row)) = self.place() else { return };
        let vt = core.vt();
        let cols = rows::cols(vt);
        let (row, col) = match along {
            Along::Left => (row, col.saturating_sub(1)),
            Along::Right => (row, (col + rows::width(vt, row, col)).min(cols - 1)),
            Along::Start => (row, 0),
            Along::End => {
                let end = Text::read(vt, row..row + 1)
                    .ok()
                    .filter(|t| !t.text.is_empty())
                    .map_or(0, |t| t.at(t.text.len() - 1).1);
                (row, end)
            }
            Along::WordBack | Along::WordOn => word(core, row, col, along == Along::WordOn),
        };
        self.show(core, row, true);
        self.set_place(core, col, row);
    }

    // --- selecting

    /// Begins to select, or changes what is taken. The same again ends it.
    pub fn select(&mut self, core: &mut Core, kind: Kind) {
        self.enter(core);
        match &mut self.chosen {
            Some(chosen) if chosen.kind == kind => return self.unselect(core),
            Some(chosen) => chosen.kind = kind,
            None => {
                self.adopt(core, kind);
                if self.chosen.is_none() {
                    let Some((col, row)) = self.place() else { return };
                    self.chosen = core
                        .vt()
                        .track_grid_ref(screen(col, row))
                        .ok()
                        .map(|from| Chosen { kind, from });
                }
            }
        }
        self.choose(core);
        core.redraw();
    }

    /// Goes on by key with what the mouse selected.
    pub fn adopt(&mut self, core: &mut Core, kind: Kind) {
        let vt = core.vt();
        let Ok(Some(selection)) = vt.selection() else {
            return;
        };
        let ends = rows::point(vt, selection.start()).zip(rows::point(vt, selection.end()));
        let Some((from, to)) = ends else { return };
        let kind = if selection.rectangle() { Kind::Block } else { kind };
        let from = vt.track_grid_ref(screen(from.0, from.1)).ok();
        self.chosen = from.map(|from| Chosen { kind, from });
        self.set_place(core, to.0, to.1);
    }

    /// Selects from where it began to the place.
    fn choose(&mut self, core: &mut Core) {
        let Some(chosen) = &self.chosen else { return };
        let ends = rows::place(&chosen.from).zip(self.place());
        let Some((mut from, mut to)) = ends else {
            self.chosen = None;
            return;
        };
        let vt = core.vt();
        if chosen.kind == Kind::Lines {
            let last = rows::cols(vt) - 1;
            if from.1 <= to.1 {
                (from.0, to.0) = (0, last);
            } else {
                (from.0, to.0) = (last, 0);
            }
        }
        let block = chosen.kind == Kind::Block;
        let set = || {
            let from = vt.grid_ref(screen(from.0, from.1))?;
            let to = vt.grid_ref(screen(to.0, to.1))?;
            vt.set_selection(Some(Selection::new(vt, from, to, block)))
        };
        if let Err(error) = set() {
            tracing::debug!("can't select: {error}");
        }
        self.measure(core);
    }

    fn measure(&mut self, core: &Core) {
        self.selected = self.text(core).map(|text| Selected {
            lines: text.lines().count().max(1),
            letters: text.chars().filter(|c| *c != '\n').count(),
        });
    }

    pub fn unselect(&mut self, core: &mut Core) {
        self.chosen = None;
        self.selected = None;
        if let Some(gesture) = &mut self.gesture {
            gesture.reset(core.vt());
        }
        let _ = core.vt().set_selection(None);
        core.redraw();
    }

    /// What is selected: a line the window broke is one, and blanks at the end of lines are none.
    fn text(&self, core: &Core) -> Option<String> {
        let vt = core.vt();
        let selection = vt.selection().ok()??;
        format(core, selection)
    }

    pub fn copy(&mut self, core: &mut Core, one_line: bool) {
        match self.text(core).filter(|t| !t.is_empty()) {
            Some(text) if one_line => core.say(Told::Copy(joined(&text))),
            Some(text) => core.say(Told::Copy(text)),
            None => core.say(Told::Nothing("nothing is selected")),
        }
    }

    /// Hands out what is selected, for finding it.
    pub fn look(&mut self, core: &mut Core) {
        let text = self.text(core).unwrap_or_default();
        match text.lines().find(|l| !l.trim().is_empty()) {
            Some(line) => core.say(Told::Look(line.trim().chars().take(500).collect())),
            None => core.say(Told::Nothing("nothing is selected")),
        }
    }

    // --- commands

    /// The command that `row` is part of, the row it begins in, and those of its output.
    fn command_at(core: &Core, row: u64) -> Option<(u64, widget::Command, Range<u64>)> {
        let mut found = None;
        let mut end = rows::total(core.vt());
        for (at, command) in core.commands() {
            if at > row {
                end = at;
                break;
            }
            found = Some((at, command));
        }
        let (at, command) = found?;
        let vt = core.vt();
        let prompt = |row: u64| {
            vt.grid_ref(screen(0, row))
                .and_then(|at| at.row()?.semantic_prompt())
                .unwrap_or(RowSemanticPrompt::None)
        };
        end = end.min(Self::cursor(core) + 1).max(at + 1);
        let mut from = at + 1;
        // what was typed can take more than one row
        while from < end && (prompt(from) == RowSemanticPrompt::Continuation || rows::goes_on(vt, from - 1)) {
            from += 1;
        }
        let to = (from..end)
            .find(|row| prompt(*row) == RowSemanticPrompt::Prompt)
            .unwrap_or(end);
        Some((at, command, from..to))
    }

    /// Tells how much the command under the menu printed.
    pub fn printed_at(&mut self, core: &mut Core, id: u64, spot: Spot) {
        self.sync(core);
        let (top, _, _) = Self::view(core);
        let row = top + u64::from(spot.row);
        let command =
            Self::command_at(core, row).filter(|(.., output)| row < output.end && !output.is_empty());
        let output = command.map(|(at, _, output)| (self.ledger.number(at), output.end - output.start));
        core.say(Told::Printed(id, output));
    }

    /// Copies what the command printed that begins in this row, by its number.
    pub fn copy_output_at(&mut self, core: &mut Core, row: u64) {
        self.sync(core);
        let output = self.ledger.row(row).and_then(|row| Self::command_at(core, row));
        match Self::text_of(core, output.map(|(.., output)| output)) {
            Ok(text) => core.say(Told::Copy(text)),
            Err(why) => core.say(Told::Nothing(why)),
        }
    }

    /// The command at the place, or the last one that has ended.
    fn command(&self, core: &Core) -> Option<(u64, widget::Command, Range<u64>)> {
        if let Some((_, row)) = self.place() {
            return Self::command_at(core, row);
        }
        let last = core
            .commands()
            .rfind(|(_, c)| c.state != CommandState::Running)
            .map(|(row, _)| row)?;
        Self::command_at(core, last)
    }

    /// The text of the command's output.
    fn printed(&self, core: &Core) -> Result<String, &'static str> {
        Self::text_of(core, self.command(core).map(|(.., output)| output))
    }

    fn text_of(core: &Core, output: Option<Range<u64>>) -> Result<String, &'static str> {
        let Some(output) = output else {
            return Err("this shell doesn't mark its commands");
        };
        if output.is_empty() {
            return Err("this command printed nothing");
        }
        let vt = core.vt();
        let last = rows::cols(vt) - 1;
        let from = vt.grid_ref(screen(0, output.start));
        let to = vt.grid_ref(screen(last, output.end - 1));
        match (from, to) {
            (Ok(from), Ok(to)) => format(core, Selection::new(vt, from, to, false)),
            _ => None,
        }
        .filter(|t| !t.trim().is_empty())
        .ok_or("this command printed nothing")
    }

    /// Selects the output of the command.
    pub fn select_output(&mut self, core: &mut Core) {
        self.enter(core);
        let Some((_, _, output)) = self.command(core) else {
            core.say(Told::Nothing("this shell doesn't mark its commands"));
            return;
        };
        if output.is_empty() {
            core.say(Told::Nothing("this command printed nothing"));
            return;
        }
        let from = core.vt().track_grid_ref(screen(0, output.start)).ok();
        self.chosen = from.map(|from| Chosen {
            kind: Kind::Lines,
            from,
        });
        self.show(core, output.end - 1, true);
        self.set_place(core, 0, output.end - 1);
    }

    pub fn copy_output(&mut self, core: &mut Core) {
        match self.printed(core) {
            Ok(text) => core.say(Told::Copy(text)),
            Err(why) => core.say(Told::Nothing(why)),
        }
    }

    pub fn open_output(&mut self, core: &mut Core) {
        match self.printed(core) {
            Ok(text) => core.say(Told::Output(text)),
            Err(why) => core.say(Told::Nothing(why)),
        }
    }

    // --- finding

    pub fn find(&mut self, core: &mut Core, query: Query) {
        self.sync(core);
        match &mut self.find {
            Some(find) if find.query == query => {}
            Some(find) => find.change(query),
            None => {
                let clear = self.clear(core);
                self.find = Some(Finder::new(query, self.ledger.number(clear.end - 1)));
            }
        }
        self.shown = None;
        core.redraw();
    }

    pub fn end_find(&mut self, core: &mut Core) {
        self.find = None;
        self.shown = None;
        core.redraw();
    }

    pub fn go(&mut self, core: &mut Core, older: bool) {
        match &mut self.find {
            Some(find) => find.go(older),
            None => core.say(Told::Nothing("nothing was looked for yet")),
        }
        self.show_found(core);
        core.redraw();
    }

    /// Brings the place that was found into view.
    fn show_found(&mut self, core: &mut Core) {
        let at = self.find.as_ref().and_then(|f| f.at);
        if at == self.shown {
            return;
        }
        self.shown = at;
        let Some(at) = at else { return };
        let Some(row) = self.ledger.row(at.from.0) else {
            return;
        };
        self.show(core, row, false);
        self.set_place(core, at.from.1, row);
    }

    // --- links

    pub fn links(&mut self, core: &mut Core, id: u64) {
        self.sync(core);
        let (top, rows, total) = Self::view(core);
        let links = links::on_screen(core, top..(top + rows).min(total), self.ledger.first());
        core.say(Told::Links(id, links));
    }

    /// Finds the link under the pointer.
    pub fn under(&mut self, core: &mut Core, id: u64, spot: Spot) {
        self.sync(core);
        let (top, _, _) = Self::view(core);
        let row = top + u64::from(spot.row);
        let line = rows::line_around(core.vt(), row);
        let number = self.ledger.number(row);
        let on = |l: &Link| {
            l.cells
                .iter()
                .any(|(r, cols)| *r == number && cols.contains(&spot.col))
        };
        let links = links::on_screen(core, line, self.ledger.first());
        core.say(Told::Under(id, links.into_iter().filter(on).collect()));
    }

    /// Puts letters on links.
    pub fn label(&mut self, core: &mut Core, links: Vec<(Link, String)>) {
        self.labels = links
            .into_iter()
            .map(|(link, label)| Labelled { link, label })
            .collect();
        self.typed.clear();
        self.picked = None;
        core.redraw();
    }

    /// The letters typed so far, or the link they picked.
    pub fn pick(&mut self, core: &mut Core, typed: String, picked: Option<usize>) {
        self.typed = typed;
        self.picked = picked;
        core.redraw();
    }

    /// Finds which link that has letters is here.
    pub fn label_at(&mut self, core: &mut Core, id: u64, spot: Spot) {
        self.sync(core);
        let (top, _, _) = Self::view(core);
        let number = self.ledger.number(top + u64::from(spot.row));
        let on = |l: &Link| {
            l.cells
                .iter()
                .any(|(r, cols)| *r == number && cols.contains(&spot.col))
        };
        if let Some(at) = self.labels.iter().position(|l| on(&l.link)) {
            core.say(Told::Label(id, at));
        }
    }

    pub fn unlabel(&mut self, core: &mut Core) {
        self.labels.clear();
        self.picked = None;
        core.redraw();
    }

    // --- the mouse

    fn cell(spot: Spot) -> Point {
        Point::Viewport(Coordinate {
            x: spot.col,
            y: spot.row.into(),
        })
    }

    /// A button went down to select. `count` is 2 for words and 3 for lines.
    pub fn press(&mut self, core: &mut Core, spot: Spot, count: u8) {
        self.unselect(core);
        let gesture = match &mut self.gesture {
            Some(gesture) => gesture,
            none => match Gesture::new() {
                Ok(gesture) => none.insert(gesture),
                Err(_) => return,
            },
        };
        let behavior = match count {
            1 => Behavior::Cell,
            2 => Behavior::Word,
            _ => Behavior::Line,
        };
        let vt = core.vt();
        let mut press = || {
            let at = vt.grid_ref(Self::cell(spot))?;
            // the window has counted the clicks, so each is the first here
            let selection = PressEvent::new()?
                .set_position(spot.x.into(), spot.y.into())?
                .set_behaviors(&Behaviors::new().with_single_click_behavior(behavior))?
                .apply(gesture, vt, at)?;
            vt.set_selection(selection).map(|_| ())
        };
        if let Err(error) = press() {
            tracing::debug!("can't select: {error}");
        }
        core.redraw();
    }

    /// The pointer moved with the button held. Past an edge the view goes along.
    pub fn drag(&mut self, core: &mut Core, spot: Spot, block: bool) {
        if spot.beyond != 0 {
            core.scroll(ScrollViewport::Delta(spot.beyond.clamp(-8, 8) as isize));
        }
        let Some(gesture) = &mut self.gesture else { return };
        let size = core.size();
        let (width, height) = size.cell();
        let geometry = Geometry {
            columns: size.cols.into(),
            cell_width: width.into(),
            padding_left: 0,
            screen_height: u32::from(size.rows) * u32::from(height),
        };
        let vt = core.vt();
        let mut drag = || {
            let at = vt.grid_ref(Self::cell(spot))?;
            let selection = DragEvent::new()?
                .set_position(spot.x.into(), spot.y.into())?
                .set_rectangle(block)?
                .apply(gesture, vt, at, geometry)?;
            vt.set_selection(selection).map(|_| ())
        };
        if let Err(error) = drag() {
            tracing::debug!("can't select: {error}");
        }
        core.redraw();
    }

    /// The button came up again.
    pub fn let_go(&mut self, core: &mut Core, spot: Spot) {
        if let Some(gesture) = &mut self.gesture {
            let at = core.vt().grid_ref(Self::cell(spot)).ok();
            let _ = ReleaseEvent::new().and_then(|mut e| e.apply(gesture, core.vt(), at));
            gesture.reset(core.vt());
        }
        let Some(text) = self.text(core).filter(|t| !t.is_empty()) else {
            self.unselect(core);
            if self.place.is_some() {
                let (top, _, _) = Self::view(core);
                self.set_place(core, spot.col, top + u64::from(spot.row));
            }
            return;
        };
        self.measure(core);
        core.say(Told::Primary(text));
        if self.place.is_some() {
            self.adopt(core, Kind::Letters);
            core.say(Told::Dragged);
        }
    }

    // --- pasting

    pub fn paste(&mut self, core: &mut Core, id: u64, text: &str, anyway: bool) {
        let became = core.paste(text, anyway);
        core.say(Told::Paste(id, became));
    }

    /// Everything above the screen is thrown away.
    pub fn forget(&mut self, core: &mut Core) {
        core.vt_mut().vt_write(b"\x1b[3J");
        self.leave(core);
    }

    // --- the frame

    fn seen(&mut self, core: &Core) -> Seen {
        let (top, rows, total) = Self::view(core);
        let row_in_view = |row: u64| row.checked_sub(top).filter(|r| *r < rows).map(|r| r as u16);
        if core.vt().viewport_active().unwrap_or(true) {
            self.left = None;
        }
        let end = self.ledger.number(total);
        let new = if top + rows < total {
            end - *self.left.get_or_insert(end)
        } else {
            0
        };
        let place = self.place();
        let reading = place.is_some() || self.find.is_some() || top + rows < total;
        let mut cuts = Vec::new();
        let mut starts = Vec::new();
        if reading {
            for (row, command) in core.commands() {
                starts.push(self.ledger.number(row));
                cuts.push((row as f32 / total.max(1) as f32, command.state.failed()));
            }
        }
        let current = place.and_then(|(_, row)| Self::command_at(core, row).filter(|(.., o)| row < o.end));
        // its first row has the command's own mark
        let block = current.as_ref().and_then(|(_, _, output)| {
            let from = output.start.max(top);
            let to = output.end.min(top + rows);
            (from < to).then(|| (from - top) as u16..(to - top) as u16)
        });
        let mut found_at: Vec<f32> = Vec::new();
        let found = self.find.as_ref().map(|find| {
            let mut last = None;
            let mut commands = 0;
            let mut counted = None;
            for hit in find.all() {
                let Some(row) = self.ledger.row(hit.from.0) else {
                    continue;
                };
                let mark = row * MARKS / total.max(1);
                if last.replace(mark) != Some(mark) {
                    found_at.push(mark as f32 / MARKS as f32);
                }
                let command = starts.partition_point(|s| *s <= hit.from.0);
                if command > 0 && counted.replace(command) != Some(command) {
                    commands += 1;
                }
            }
            Found {
                count: find.count(),
                nth: find.nth(),
                row: find.at.and_then(|at| row_in_view(self.ledger.row(at.from.0)?)),
                lines: total,
                commands,
                done: find.done(),
                full: find.full(),
                wrong: find.wrong.clone(),
            }
        });
        Seen {
            heard: self.heard,
            place: place.and_then(|(_, row)| row_in_view(row)),
            block,
            command: current.map(|(at, command, output)| Current {
                // most shells don't tell what was typed, but they mark where
                text: if command.text.is_empty() {
                    widget::plain(&rows::typed(core.vt(), at..output.start), 200)
                } else {
                    widget::plain(&command.text, 200)
                },
                state: command.state,
                took: command.took,
                lines: output.end - output.start,
            }),
            lost: self.place.is_none() || place.is_none(),
            new,
            cuts,
            found_at,
            found,
            selected: self.selected,
            lowest: self
                .labels
                .iter()
                .filter_map(|l| row_in_view(self.ledger.row(l.link.cells.last()?.0)?))
                .max(),
            before: (!self.alternate && top + rows >= total)
                .then(|| rows::before(core.vt(), Before::MOST).ok())
                .flatten()
                .map(|(text, edge)| Before { text, edge }),
        }
    }
}

impl Guest for Reader {
    fn output(&mut self, core: &mut Core) {
        self.sync(core);
        if let Some(find) = &mut self.find {
            find.output(core.vt(), &self.ledger);
        }
    }

    fn step(&mut self, core: &mut Core) -> bool {
        if self.find.is_none() {
            return false;
        }
        self.sync(core);
        let Some(find) = &mut self.find else { return false };
        let before = (find.at, find.count(), find.done());
        let more = find.step(core.vt(), &self.ledger);
        if before != (find.at, find.count(), find.done()) {
            core.redraw();
        }
        self.show_found(core);
        more
    }

    fn paint(&mut self, core: &mut Core, paint: &mut Paint) {
        self.sync(core);
        let first = self.ledger.first();
        let view = paint.rows();
        let cols = paint.size.cols;
        if let Some((col, row)) = self.place() {
            paint.hide_cursor();
            if self.chosen.is_none() {
                paint.row_back(row, palette::OVERLAY);
            } else {
                let to = col + rows::width(core.vt(), row, col);
                paint.over(
                    row,
                    col..to.min(cols),
                    Over::Block {
                        back: palette::TEXT,
                        ink: palette::SURFACE,
                    },
                );
            }
        }
        if let Some(find) = &self.find {
            for hit in find.within(view.start + first..view.end + first) {
                let over = if find.at == Some(*hit) {
                    Over::Block {
                        back: palette::GOLD,
                        ink: palette::SURFACE,
                    }
                } else {
                    Over::Back(palette::HIGHLIGHT_MED)
                };
                for (row, part) in rows::between(hit.from, hit.to, cols) {
                    if let Some(row) = row.checked_sub(first) {
                        paint.over(row, part, over.clone());
                    }
                }
            }
        }
        for (n, Labelled { link, label }) in self.labels.iter().enumerate() {
            let picked = self.picked == Some(n);
            if !picked && (self.picked.is_some() || !label.starts_with(&self.typed)) {
                continue;
            }
            let ink = if link.tricks { palette::GOLD } else { palette::FOAM };
            for (row, part) in &link.cells {
                if let Some(row) = row.checked_sub(first) {
                    paint.over(row, part.clone(), Over::Ink(ink));
                }
            }
            let Some((row, part)) = link.cells.first() else {
                continue;
            };
            let Some(row) = row.checked_sub(first) else {
                continue;
            };
            // on the blanks before it, if there are any, so that it stays readable
            let long = label.len() as u16;
            let from = part.start.saturating_sub(long);
            let blank = part.start >= long && (from..part.start).all(|col| empty(core, row, col));
            let from = if blank { from } else { part.start };
            paint.over(
                row,
                from..(from + long).min(cols),
                Over::Text {
                    text: label.clone(),
                    back: palette::GOLD,
                    ink: palette::SURFACE,
                },
            );
        }
        paint.attach(self.seen(core));
    }
}

fn empty(core: &Core, row: u64, col: u16) -> bool {
    let cell = core.vt().grid_ref(screen(col, row)).and_then(|at| at.cell());
    cell.is_ok_and(|c| {
        matches!(c.codepoint(), Ok('\0' | ' ')) && !matches!(c.wide(), Ok(CellWide::SpacerTail))
    })
}

/// The text of a selection, the way it is copied.
fn format(core: &Core, selection: Selection<'_>) -> Option<String> {
    let text = || {
        let selection = if selection.rectangle() {
            selection
        } else {
            selection.to_ordered(Order::Forward)?
        };
        let mut plain = Formatter::new(core.vt())?;
        plain
            .set_format(Format::Plain)?
            .set_unwrap(true)?
            .set_trim(true)?
            .set_selection(Some(selection))?;
        Ok::<_, crate::vt::Error>(String::from_utf8_lossy(&plain.format_alloc(None)?).into_owned())
    };
    match text() {
        Ok(text) => Some(text),
        Err(error) => {
            tracing::warn!("can't read what is selected: {error}");
            None
        }
    }
}

/// Lines as one, with a blank where each ended.
fn joined(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where the word before or after begins, in the next rows if there is none in this one.
fn word(core: &Core, row: u64, col: u16, on: bool) -> (u64, u16) {
    let vt = core.vt();
    let kind = |c: char| match c {
        c if c.is_whitespace() => 0,
        c if c.is_alphanumeric() || c == '_' => 1,
        _ => 2,
    };
    let starts = |row: u64| -> Vec<u16> {
        let Ok(text) = Text::read(vt, row..row + 1) else {
            return Vec::new();
        };
        let mut before = 0;
        text.text
            .char_indices()
            .filter_map(|(at, c)| {
                let last = std::mem::replace(&mut before, kind(c));
                (kind(c) != 0 && kind(c) != last).then(|| text.at(at).1)
            })
            .collect()
    };
    let here = starts(row);
    if on {
        if let Some(to) = here.into_iter().find(|c| *c > col) {
            return (row, to);
        }
        (row + 1..rows::total(vt).min(row + 200))
            .find_map(|row| Some((row, *starts(row).first()?)))
            .unwrap_or((row, col))
    } else {
        if let Some(to) = here.into_iter().rev().find(|c| *c < col) {
            return (row, to);
        }
        (row.saturating_sub(200)..row)
            .rev()
            .find_map(|row| Some((row, *starts(row).last()?)))
            .unwrap_or((row, col))
    }
}
