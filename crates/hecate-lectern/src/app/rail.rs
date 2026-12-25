//! The list at the left: the contents, the pages, the notes, or what was found. Only the lines on
//! screen are made; a file can have thousands.

use haiiro_iced::iced::widget::{Column, Row, container, image, operation, scrollable, space};
use haiiro_iced::iced::{Alignment, ContentFit, Element, Length, Padding, Task, padding};
use haiiro_iced::{Ink, Role, by_id, card, rich_role, scroll, seg, text};
use hecate_lectern::Viewer;
use hecate_lectern::engine::{Match, OutlineItem, Target};
use hecate_lectern::viewer::{Colour, THUMB};

use super::keys::{Arrow, Tab};
use super::state::Note;
use super::view::{hline, plain, tint};
use super::{App, Doc, Message, Mode};

pub const WIDTH: f32 = 288.;
const LIST: &str = "rail";
const ROW: f32 = 24.;
/// A note's second line.
const SECOND: f32 = 20.;

/// How large a line is: by pad it is read from further away.
#[derive(Clone, Copy)]
pub struct Sizes {
    row: f32,
    second: f32,
    role: Role,
}

const DESK: Sizes = Sizes {
    row: ROW,
    second: SECOND,
    role: Role::Body,
};
const FAR: Sizes = Sizes {
    row: 36.,
    second: 26.,
    role: Role::ValueLg,
};
/// Two pages to a line, each with its number under it.
const THUMB_TALL: f32 = 160.;
const THUMB_ROW: f32 = THUMB_TALL + 32.;
/// The most lines above and below the ones on screen.
const SPARE: f32 = 200.;

/// How tall the lines are.
#[derive(Debug, PartialEq)]
enum Lines {
    Same(usize, f32),
    Each(Vec<f32>),
}

impl Lines {
    fn total(&self) -> f32 {
        match self {
            Lines::Same(count, each) => *count as f32 * each,
            Lines::Each(all) => all.iter().sum(),
        }
    }

    fn top(&self, line: usize) -> f32 {
        match self {
            Lines::Same(count, each) => line.min(*count) as f32 * each,
            Lines::Each(all) => all.iter().take(line).sum(),
        }
    }

    fn height(&self, line: usize) -> f32 {
        match self {
            Lines::Same(_, each) => *each,
            Lines::Each(all) => all.get(line).copied().unwrap_or(0.),
        }
    }

    /// The lines between two heights.
    fn between(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        match self {
            Lines::Same(count, each) => {
                let first = ((from / each).max(0.) as usize).min(*count);
                let last = ((to / each).max(0.).ceil() as usize).min(*count);
                first..last.max(first)
            }
            Lines::Each(all) => {
                let (mut y, mut first, mut last) = (0., all.len(), 0);
                for (i, height) in all.iter().enumerate() {
                    if y + height > from && y < to {
                        first = first.min(i);
                        last = i + 1;
                    }
                    y += height;
                }
                first.min(last)..last
            }
        }
    }
}

/// Where the arrows go from `at`, `each` things to a step.
pub fn moved(at: usize, by: Arrow, each: i64, count: usize) -> usize {
    let last = count.saturating_sub(1);
    match by {
        Arrow::By(n) => (at as i64 + n * each).clamp(0, last as i64) as usize,
        Arrow::Top => 0,
        Arrow::Bottom => last,
    }
}

fn has_parts(contents: &[OutlineItem], at: usize) -> bool {
    contents
        .get(at + 1)
        .is_some_and(|next| next.depth > contents[at].depth)
}

fn parent(contents: &[OutlineItem], at: usize) -> Option<usize> {
    let depth = contents.get(at)?.depth;
    (0..at).rev().find(|i| contents[*i].depth < depth)
}

impl Doc {
    fn contents(&self) -> &[OutlineItem] {
        let contents = self.viewer.as_ref().and_then(Viewer::outline);
        contents.map_or(&[], |c| c.as_slice())
    }

    /// Whether a chapter's parts are listed: as the file wants it, or because the page is in one
    /// of them, unless the reader changed it.
    fn is_unfolded(&self, at: usize) -> bool {
        let contents = self.contents();
        let mut around = self.chapter;
        while around.is_some_and(|c| c > at) {
            around = around.and_then(|c| parent(contents, c));
        }
        let by_itself = contents.get(at).is_some_and(|c| c.open) || around == Some(at);
        self.rail.folds.get(&at).copied().unwrap_or(by_itself)
    }

    /// The lines of the contents that aren't folded away.
    fn listed(&self) -> Vec<usize> {
        let contents = self.contents();
        // those the page is in, from the innermost out
        let mut around = std::collections::HashSet::new();
        let mut next = self.chapter;
        while let Some(at) = next {
            around.insert(at);
            next = parent(contents, at);
        }
        let mut all = Vec::new();
        let mut folded: Option<u16> = None;
        for (i, item) in contents.iter().enumerate() {
            if folded.is_some_and(|depth| item.depth > depth) {
                continue;
            }
            folded = None;
            all.push(i);
            let by_itself = item.open || around.contains(&i);
            let unfolded = self.rail.folds.get(&i).copied().unwrap_or(by_itself);
            if has_parts(contents, i) && !unfolded {
                folded = Some(item.depth);
            }
        }
        all
    }

    /// The list that is shown: without contents, the pages.
    pub(super) fn tab(&self) -> Tab {
        match self.rail.tab {
            Tab::Contents if self.contents().is_empty() => Tab::Pages,
            tab => tab,
        }
    }

    fn lines(&self, sizes: Sizes) -> Lines {
        let pages = self.viewer.as_ref().map_or(0, Viewer::page_count) as usize;
        match self.tab() {
            Tab::Contents => Lines::Same(self.listed().len(), sizes.row),
            Tab::Pages => Lines::Same(pages.div_ceil(2), THUMB_ROW),
            Tab::Notes => Lines::Each(self.notes.iter().map(|n| note_height(n, sizes)).collect()),
            Tab::Found => {
                let find = self.viewer.as_ref().and_then(Viewer::find);
                Lines::Same(find.map_or(0, |f| f.total()), sizes.row)
            }
        }
    }

    /// The line the arrows are on.
    fn line(&self) -> usize {
        match self.tab() {
            Tab::Contents => {
                let listed = self.listed();
                let above = listed.partition_point(|i| *i <= self.rail.contents);
                above.saturating_sub(1)
            }
            Tab::Pages => self.rail.page as usize / 2,
            Tab::Notes => self.rail.note,
            Tab::Found => self.rail.found,
        }
    }

    /// The lines that are made, from the scrolled place on.
    fn made(&self, lines: &Lines, room: f32) -> std::ops::Range<usize> {
        let height = if self.rail.height > 0. {
            self.rail.height
        } else {
            room
        };
        // a list that became shorter: the toolkit scrolls it back by itself, and says so later
        let from = self.rail.offset.min((lines.total() - height).max(0.));
        lines.between(from - SPARE, from + height + SPARE)
    }
}

fn note_height(note: &Note, sizes: Sizes) -> f32 {
    let Sizes { row, second, .. } = sizes;
    if note.note.is_empty() && !note.lost {
        row
    } else {
        row + second + 4.
    }
}

/// A match with some of the text around it, in so many cells: before, itself, after.
fn cut(found: &Match, cells: usize) -> [String; 3] {
    let count = haiiro_iced::text::cells;
    let hit = haiiro_iced::text::wrapped(&found.hit, cells.max(1), 0, 1)
        .into_iter()
        .next()
        .unwrap_or_default();
    let left = cells.saturating_sub(count(&hit));
    // a third of what is left goes before it, more when there is little after
    let after_want = count(&found.after).min(left);
    let before_room = (left / 3).max(left - after_want);
    let mut before = String::new();
    let mut used = 0;
    for c in found.before.chars().rev() {
        let wide = count(c.encode_utf8(&mut [0; 4]));
        if used + wide > before_room {
            break;
        }
        used += wide;
        before.insert(0, c);
    }
    let mut after = String::new();
    let mut room = left - used;
    for c in found.after.chars() {
        let wide = count(c.encode_utf8(&mut [0; 4]));
        if wide > room {
            break;
        }
        room -= wide;
        after.push(c);
    }
    [before, hit, after]
}

impl App {
    /// `t`, `T` and `a`: opens the list and goes into it; again, and it is gone.
    pub(super) fn toggle_tab(&mut self, tab: Tab) -> Task<Message> {
        let open = self.rail_open();
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        if open && self.mode == Mode::Rail && doc.rail.tab == tab {
            self.mode = Mode::Read;
            self.rail_shown = Some(false);
            return Task::none();
        }
        self.show_tab(tab, false)
    }

    pub(super) fn show_tab(&mut self, tab: Tab, pressed: bool) -> Task<Message> {
        if tab == Tab::Found && !self.is_finding() {
            return self.run(super::Command::Find);
        }
        if self.doc().is_none_or(|d| d.open().is_none()) {
            return Task::none();
        }
        self.rail_shown = Some(true);
        if !pressed {
            self.mode = Mode::Rail;
        }
        if let Some(doc) = self.doc_mut() {
            doc.rail.tab = tab;
            doc.rail.before_found = None;
        }
        Task::batch([self.want_thumbs(), self.reveal_row()])
    }

    pub(super) fn set_rail_cursor(&mut self, at: usize) {
        let Some(doc) = self.doc_mut() else { return };
        match doc.tab() {
            Tab::Contents => doc.rail.contents = at,
            Tab::Pages => doc.rail.page = at as u32,
            Tab::Notes => doc.rail.note = at,
            Tab::Found => doc.rail.found = at,
        }
    }

    pub(super) fn set_note_cursor(&mut self, id: u64) {
        if let Some(doc) = self.doc_mut()
            && let Some(at) = doc.notes.iter().position(|n| n.id == id)
        {
            doc.rail.note = at;
        }
    }

    pub(super) fn rail_arrow(&mut self, by: Arrow) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        let to = match doc.tab() {
            Tab::Contents => {
                let listed = doc.listed();
                match listed.get(moved(doc.line(), by, 1, listed.len())) {
                    Some(at) => *at,
                    None => return Task::none(),
                }
            }
            Tab::Pages => {
                let pages = doc.viewer.as_ref().map_or(0, Viewer::page_count);
                moved(doc.rail.page as usize, by, 2, pages as usize)
            }
            Tab::Notes => moved(doc.rail.note, by, 1, doc.notes.len()),
            Tab::Found => {
                let find = doc.viewer.as_ref().and_then(Viewer::find);
                moved(doc.rail.found, by, 1, find.map_or(0, |f| f.total()))
            }
        };
        self.set_rail_cursor(to);
        self.reveal_row()
    }

    /// Right and left: a chapter's parts, or the page beside.
    pub(super) fn rail_unfold(&mut self, open: bool) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        match doc.tab() {
            Tab::Pages => {
                let pages = doc.viewer.as_ref().map_or(0, Viewer::page_count) as usize;
                let by = Arrow::By(if open { 1 } else { -1 });
                let to = moved(doc.rail.page as usize, by, 1, pages);
                self.set_rail_cursor(to);
            }
            Tab::Contents => {
                let contents = doc.contents();
                let listed = doc.listed();
                let Some(at) = listed.get(doc.line()).copied() else {
                    return Task::none();
                };
                if has_parts(contents, at) && doc.is_unfolded(at) != open {
                    self.set_rail_cursor(at);
                    self.fold(at);
                } else if open && has_parts(contents, at) {
                    self.set_rail_cursor(at + 1);
                } else if !open && let Some(up) = parent(contents, at) {
                    self.set_rail_cursor(up);
                }
            }
            Tab::Notes | Tab::Found => return Task::none(),
        }
        self.reveal_row()
    }

    pub(super) fn fold(&mut self, at: usize) {
        if let Some(doc) = self.doc_mut() {
            let unfolded = doc.is_unfolded(at);
            doc.rail.folds.insert(at, !unfolded);
        }
    }

    pub(super) fn rail_go(&mut self, stay: bool) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        enum To {
            Place(Target),
            Page(u32),
            Note(u64),
            Hit(hecate_lectern::viewer::Hit),
        }
        let to = match doc.tab() {
            Tab::Contents => {
                let at = doc.listed().get(doc.line()).copied();
                at.map(|at| To::Place(doc.contents()[at].target.clone()))
            }
            Tab::Pages => Some(To::Page(doc.rail.page)),
            Tab::Notes => doc.notes.get(doc.rail.note).map(|n| To::Note(n.id)),
            Tab::Found => {
                let find = doc.viewer.as_ref().and_then(Viewer::find);
                find.and_then(|f| Some(To::Hit(f.row(doc.rail.found)?.0)))
            }
        };
        let was = self.mode;
        if !stay && self.mode == Mode::Rail {
            self.mode = Mode::Read;
            if self.size.width < 760. {
                self.rail_shown = Some(false);
            }
        }
        match to {
            Some(To::Place(target)) => self.follow(target),
            Some(To::Page(page)) => self.with_viewer(|v| v.jump_to_page(page)),
            Some(To::Note(id)) => {
                let task = self.open_note(id);
                if stay {
                    self.mode = was;
                }
                task
            }
            Some(To::Hit(hit)) => self.with_viewer(|v| v.go_to_hit(hit)),
            None => Task::none(),
        }
    }

    /// Scrolls the list so that the line the arrows are on is in it.
    pub(super) fn reveal_row(&mut self) -> Task<Message> {
        let (room, sizes) = (self.list_room(), self.sizes());
        let Some(doc) = self.doc_mut() else {
            return Task::none();
        };
        let lines = doc.lines(sizes);
        let line = doc.line();
        let (top, height) = (lines.top(line), lines.height(line));
        let shown = if doc.rail.height > 0. {
            doc.rail.height
        } else {
            room
        };
        let offset = doc.rail.offset;
        let to = if top < offset {
            // coming from far, some of what is before it is seen too
            if offset - top > shown {
                top - shown / 3.
            } else {
                top
            }
        } else if top + height > offset + shown {
            if top - offset > 2. * shown {
                top - shown / 3.
            } else {
                top + height - shown
            }
        } else {
            return Task::none();
        };
        let y = to.clamp(0., (lines.total() - shown).max(0.));
        doc.rail.offset = y;
        let go = operation::scroll_to(LIST, scrollable::AbsoluteOffset { x: 0., y });
        Task::batch([go, self.want_thumbs()])
    }

    fn sizes(&self) -> Sizes {
        if self.pad.on.is_some() { FAR } else { DESK }
    }

    /// About as much as the list shows, before it was drawn.
    fn list_room(&self) -> f32 {
        (self.size.height - 130.).max(ROW)
    }

    /// Asks for the small pages that are in the list now.
    pub(super) fn want_thumbs(&mut self) -> Task<Message> {
        let shown = self.rail_open() || matches!(self.pad.pane, Some(super::pad::Pane::Contents));
        let room = self.list_room();
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        let pages = if shown && doc.tab() == Tab::Pages {
            let made = doc.made(&doc.lines(self.sizes()), room);
            made.start as u32 * 2..made.end as u32 * 2
        } else {
            0..0
        };
        self.with_viewer(|v| v.want_thumbs(pages))
    }

    // ---- how it looks ----

    pub(super) fn rail_view<'a>(&'a self, doc: &'a Doc, width: f32) -> Element<'a, Message> {
        let tab = doc.tab();
        let found = doc.viewer.as_ref().and_then(Viewer::find);
        let mut tabs = Row::new().spacing(if self.pad.on.is_some() { 12 } else { 0 });
        for (of, run, word) in [
            (Tab::Contents, "rail contents", "contents"),
            (Tab::Pages, "rail pages", "pages"),
            (Tab::Notes, "rail notes", "notes"),
            (Tab::Found, "find", "found"),
        ] {
            let on = of == tab;
            let mut words = Row::new().spacing(3);
            if self.pad.on.is_none()
                && let Some(key) = self.key("read", run)
            {
                words = words.push(text(Role::Body, key).ink(if on { Ink::Text } else { Ink::Muted }));
            }
            let words = words.push(text(Role::Body, word).ink(if on { Ink::Text } else { Ink::Subtle }));
            let part = container(words)
                .padding([1, 4])
                .style(move |_| if on { tint(Ink::Pine) } else { plain() });
            tabs = tabs.push(card(("tab", word), part).on_press(Message::ShowTab(of)));
        }
        let head = container(tabs).height(30).align_y(Alignment::Center).clip(true);

        let caption = match tab {
            Tab::Contents => None,
            Tab::Pages if doc.rail.tab == Tab::Contents => {
                Some("The file has no contents of its own, so here are its pages.".to_owned())
            }
            Tab::Pages => None,
            Tab::Notes if doc.notes.is_empty() => {
                Some("No notes yet. Mark some text (v, or the mouse), then u highlights it and c writes a note on it.".to_owned())
            }
            Tab::Notes => {
                let written = doc.notes.iter().filter(|n| !n.note.is_empty()).count();
                let s = if doc.notes.len() == 1 { "" } else { "s" };
                Some(format!(
                    "{} highlight{s} · {written} with a note · in reading order",
                    doc.notes.len()
                ))
            }
            Tab::Found if found.is_some_and(|f| f.is_done() && f.total() == 0) => {
                Some("Nothing was found.".to_owned())
            }
            Tab::Found => found.map(|f| {
                let cut = if f.is_cut() { "the first " } else { "" };
                let so_far = if f.is_done() { "" } else { " so far" };
                format!(
                    "{cut}{} on {} page{}{so_far} · in reading order",
                    f.total(),
                    f.pages(),
                    if f.pages() == 1 { "" } else { "s" }
                )
            }),
        };

        let sizes = self.sizes();
        let lines = doc.lines(sizes);
        let made = doc.made(&lines, self.list_room());
        let above = lines.top(made.start);
        let below = (lines.total() - lines.top(made.end)).max(0.);
        let at = doc.line();
        let cells = ((width - 24.) / sizes.role.ch()) as usize;
        let listed = if tab == Tab::Contents {
            doc.listed()
        } else {
            vec![]
        };
        let rows = made.filter_map(|line| {
            let row: (u64, Element<'_, Message>) = match tab {
                Tab::Contents => {
                    let i = *listed.get(line)?;
                    (i as u64, self.contents_row(doc, i, line == at))
                }
                Tab::Pages => (line as u64, self.pages_row(doc, line as u32)),
                Tab::Notes => {
                    let note = doc.notes.get(line)?;
                    (note.id, self.note_row(doc, note, line, line == at, cells))
                }
                Tab::Found => {
                    let (hit, m) = found?.row(line)?;
                    let id = (u64::from(hit.page) << 32) | hit.index as u64;
                    (id, self.found_row(doc, hit.page, m, line, line == at, cells))
                }
            };
            Some(row)
        });
        let gap = |height: f32| -> Element<'_, Message> { space().height(height).width(1).into() };
        let list = Column::new()
            .push(gap(above))
            .push(by_id(rows).width(Length::Fill))
            .push(gap(below))
            .width(Length::Fill);
        let list = scroll(list)
            .id(LIST)
            .height(Length::Fill)
            .on_scroll(|v| Message::RailScrolled(v.absolute_offset().y, v.bounds().height));

        let mut all = Column::new().push(head).push(hline());
        if let Some(caption) = caption {
            let words = text(Role::Caption, caption).ink(Ink::Muted).wrap();
            all = all.push(container(words).padding(Padding::from([4., 12.])));
        } else {
            all = all.push(space().height(4));
        }
        container(all.push(list)).width(width).height(Length::Fill).into()
    }

    /// Whether the arrows' line is drawn as the one they are on.
    fn in_list(&self) -> bool {
        self.mode == Mode::Rail || matches!(self.pad.pane, Some(super::pad::Pane::Contents))
    }

    fn contents_row<'a>(&self, doc: &'a Doc, i: usize, at: bool) -> Element<'a, Message> {
        let sizes = self.sizes();
        let contents = doc.contents();
        let item = &contents[i];
        let here = doc.chapter == Some(i);
        // the chapter around the part that is read
        let around = {
            let mut up = doc.chapter;
            while up.is_some_and(|u| u > i) {
                up = up.and_then(|u| parent(contents, u));
            }
            up == Some(i)
        };
        let ink = match (here, item.depth) {
            (true, d) if d > 0 => Ink::Foam,
            (_, 0) => Ink::Text,
            _ => Ink::Subtle,
        };
        let marked = if self.in_list() {
            at
        } else {
            around && item.depth == 0
        };
        let folds = has_parts(contents, i) && !doc.is_unfolded(i);
        let page = match &item.target {
            Target::Page(to) => doc.page_name(to.page),
            _ => String::new(),
        };
        let indent = f32::from(item.depth.min(8)) * 16.;
        let more: Element<'_, Message> = if has_parts(contents, i) {
            let sign = text(sizes.role, if folds { "+" } else { " " }).ink(Ink::Muted);
            card(("fold", i), container(sign).padding([4, 4]))
                .on_press(Message::RailFold(i))
                .into()
        } else {
            space().width(16).into()
        };
        let row = Row::new()
            .push(pointer_cell(marked))
            .push(space().width(indent))
            .push(more)
            .push(
                text(sizes.role, item.title.clone())
                    .ink(ink)
                    .truncate()
                    .width(Length::Fill),
            )
            .push(text(sizes.role, page).ink(Ink::Muted))
            .spacing(4)
            .align_y(Alignment::Center);
        line(row, marked, sizes.row, ("contents", i), Message::RailGo(i))
    }

    fn pages_row<'a>(&self, doc: &'a Doc, line: u32) -> Element<'a, Message> {
        let count = doc.viewer.as_ref().map_or(0, Viewer::page_count);
        let mut row = Row::new().spacing(12).padding(padding::left(12));
        for page in line * 2..(line * 2 + 2).min(count) {
            let thumb = doc.viewer.as_ref().and_then(|v| v.thumb(page));
            let picture: Element<'_, Message> = match thumb {
                Some(Some(p)) => image(p.handle.clone())
                    .content_fit(ContentFit::Contain)
                    .width(THUMB)
                    .height(THUMB_TALL)
                    .into(),
                Some(None) => container(text(Role::Caption, "can't be drawn").ink(Ink::Muted))
                    .center(Length::Fill)
                    .into(),
                None => container(text(Role::Body, "·").ink(Ink::Muted))
                    .center(Length::Fill)
                    .into(),
            };
            let here = doc.page == page;
            let marked = self.in_list() && doc.rail.page == page;
            let frame = container(picture)
                .width(THUMB)
                .height(THUMB_TALL)
                .style(move |_| container::Style {
                    border: haiiro_iced::iced::Border {
                        color: if marked { Ink::Rose } else { Ink::Foam }.color(),
                        width: if marked || here { 2. } else { 0. },
                        radius: 0.into(),
                    },
                    ..container::Style::default()
                });
            let ink = if here { Ink::Foam } else { Ink::Subtle };
            let name = text(Role::Body, doc.page_name(page))
                .ink(ink)
                .center()
                .width(THUMB);
            let part = Column::new().push(frame).push(name).spacing(2);
            row = row.push(card(("page", page), part).on_press(Message::RailGo(page as usize)));
        }
        container(row).height(THUMB_ROW).padding(padding::top(6)).into()
    }

    fn note_row<'a>(
        &self,
        doc: &'a Doc,
        note: &'a Note,
        i: usize,
        at: bool,
        cells: usize,
    ) -> Element<'a, Message> {
        let sizes = self.sizes();
        let open = self.mode == Mode::Note(note.id);
        let marked = if self.in_list() { at } else { open };
        let colour = match note.colour.into() {
            Colour::Gold => Ink::Gold,
            Colour::Foam => Ink::Foam,
            Colour::Rose => Ink::Rose,
        };
        let square = container(space().width(10).height(10)).style(move |_| tint(colour));
        let quote = hecate_lectern::engine::one_line(&doc.quote(note), cells);
        let first = Row::new()
            .push(pointer_cell(marked))
            .push(square)
            .push(
                text(sizes.role, quote)
                    .ink(Ink::Subtle)
                    .truncate()
                    .width(Length::Fill),
            )
            .push(text(sizes.role, doc.page_name(note.page)).ink(Ink::Muted))
            .spacing(8)
            .align_y(Alignment::Center);
        let mut lines = Column::new().push(container(first).height(sizes.row).align_y(Alignment::Center));
        let second = match (note.lost, note.note.is_empty()) {
            (true, _) => Some(("not in the file any more".to_owned(), Ink::Gold)),
            (false, false) => Some((hecate_lectern::engine::one_line(&note.note, cells), Ink::Text)),
            (false, true) => None,
        };
        if let Some((words, ink)) = second {
            let words = text(sizes.role, words).ink(ink).truncate().width(Length::Fill);
            lines = lines.push(container(words).padding(padding::left(42)).height(sizes.second));
        }
        line(
            lines,
            marked,
            note_height(note, sizes),
            ("note", note.id),
            Message::RailGo(i),
        )
    }

    fn found_row<'a>(
        &self,
        doc: &'a Doc,
        page: u32,
        found: &Match,
        i: usize,
        at: bool,
        cells: usize,
    ) -> Element<'a, Message> {
        let sizes = self.sizes();
        let name = doc.page_name(page);
        let [before, hit, after] = cut(found, cells.saturating_sub(5 + 3));
        let row = Row::new()
            .push(pointer_cell(at))
            .push(
                text(sizes.role, name)
                    .ink(Ink::Muted)
                    .right()
                    .width(4. * sizes.role.ch()),
            )
            .push(rich_role(
                sizes.role,
                [
                    seg(before, Ink::Subtle),
                    seg(hit, Ink::Gold),
                    seg(after, Ink::Subtle),
                ],
            ))
            .spacing(8)
            .align_y(Alignment::Center);
        let id = ("found", page, i);
        line(row, at, sizes.row, id, Message::RailGo(i))
    }
}

/// `»` before the line that counts.
fn pointer_cell<'a>(on: bool) -> Element<'a, Message> {
    text(Role::Body, if on { "»" } else { " " })
        .ink(Ink::Rose)
        .width(8)
        .into()
}

fn line<'a>(
    content: impl Into<Element<'a, Message>>,
    marked: bool,
    height: f32,
    id: impl std::hash::Hash,
    message: Message,
) -> Element<'a, Message> {
    let row = container(content)
        .width(Length::Fill)
        .height(height)
        .padding(Padding::from([0., 8.]))
        .align_y(Alignment::Center)
        .clip(true)
        .style(move |_| if marked { tint(Ink::Overlay) } else { plain() });
    card(id, row).on_press(message).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_lines_on_screen_are_made() {
        let same = Lines::Same(50_000, 24.);
        assert_eq!(same.between(2400., 2448.), 100..102);
        assert_eq!(same.between(-100., 10.), 0..1);
        assert_eq!(same.between(9e9, 9e9), 50_000..50_000);
        let each = Lines::Each(vec![24., 48., 24.]);
        assert_eq!((each.top(2), each.total(), each.height(1)), (72., 96., 48.));
        assert_eq!(each.between(30., 60.), 1..2);
        assert_eq!(each.between(0., 1000.), 0..3);
        assert_eq!(each.between(500., 1000.), 0..0);
        assert_eq!(Lines::Each(vec![]).between(0., 100.), 0..0);
    }

    #[test]
    fn the_match_is_always_in_what_is_shown() {
        let found = |before: &str, hit: &str, after: &str| Match {
            range: 0..1,
            before: before.into(),
            hit: hit.into(),
            after: after.into(),
        };
        let long = "a word and another and one more after it";
        let [b, h, a] = cut(&found(long, "tarn", long), 20);
        assert_eq!((h.as_str(), b.len() + a.len()), ("tarn", 16));
        assert!(long.ends_with(&b) && long.starts_with(&a) && b.len() < a.len());
        let [b, _, a] = cut(&found(long, "tarn", "."), 20);
        assert_eq!((b.len(), a.as_str()), (15, "."));
        let [b, h, a] = cut(&found(long, long, long), 10);
        assert!(h.len() <= 10 && (b.len() + h.len() + a.len()) <= 10, "{h:?}");
    }

    #[test]
    fn arrows_stop_at_the_ends() {
        assert_eq!(moved(0, Arrow::By(-1), 1, 5), 0);
        assert_eq!(moved(3, Arrow::By(10), 1, 5), 4);
        assert_eq!(moved(3, Arrow::Bottom, 1, 5), 4);
        assert_eq!(moved(0, Arrow::By(1), 1, 0), 0);
    }
}
