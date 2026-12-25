//! The form in a document: its fields, the one being filled in, and what is put into them.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};

use haiiro_iced::iced::task::Handle as Running;
use haiiro_iced::iced::{Point, Task};

use super::{Event, Kind, Message, Viewer, stoppable};
use crate::engine::{Document, Error, Field, FieldKind, Fill, Form, Priority};

/// Forms are looked through for fields up to this page.
const PAGES: u32 = 400;
/// The most fields kept, and what is in them, in bytes. Pages can share one list of fields, so a small
/// file can have any number. The page that goes over it is the last one that is read.
const MOST: usize = 10_000;
const WEIGHT: usize = 16 << 20;

#[derive(Default)]
pub(super) struct Fields {
    pages: BTreeMap<u32, Vec<Field>>,
    /// Pages whose fields are still to be read, the next one last.
    left: Vec<u32>,
    reading: Option<Running>,
    /// There are more than were read.
    cut: bool,
    /// The page and the number of the one that is being filled in.
    current: Option<(u32, u32)>,
    filling: bool,
    /// How often something on a page changed: older pictures of it don't show that.
    changes: BTreeMap<u32, u32>,
}

impl Fields {
    pub fn changes(&self, page: u32) -> u32 {
        self.changes.get(&page).copied().unwrap_or(0)
    }
}

impl Viewer {
    /// Whether there is something to fill in, or may be: the fields are still being read. Files
    /// can have a form without a single field.
    pub fn has_form(&self) -> bool {
        let reading = self.fields.reading.is_some() || !self.fields.left.is_empty();
        self.brings_form() && (reading || self.is_fillable())
    }

    /// Whether a field to fill in was found.
    pub fn is_fillable(&self) -> bool {
        self.fields().any(|(_, f)| f.is_open())
    }

    fn brings_form(&self) -> bool {
        self.info().is_some_and(|i| i.form != Form::None)
    }

    /// All fields read so far, page by page.
    pub fn fields(&self) -> impl Iterator<Item = (u32, &Field)> {
        self.fields
            .pages
            .iter()
            .flat_map(|(page, fields)| fields.iter().map(|f| (*page, f)))
    }

    /// Fields to fill in, and how many of them are. The buttons of one group are one field.
    pub fn filled(&self) -> (usize, usize) {
        let mut all: BTreeMap<&str, bool> = BTreeMap::new();
        for (_, field) in self.fields().filter(|(_, f)| f.is_open()) {
            *all.entry(&field.name).or_default() |= field.is_filled();
        }
        (all.values().filter(|f| **f).count(), all.len())
    }

    /// Whether the form is so long that only a part of its fields is here.
    pub fn has_more_fields(&self) -> bool {
        self.fields.cut
    }

    pub fn is_filling(&self) -> bool {
        self.fields.filling
    }

    /// The field that is being filled in.
    pub fn field(&self) -> Option<(u32, &Field)> {
        let (page, id) = self.fields.current?;
        let field = self.fields.pages.get(&page)?.iter().find(|f| f.id == id)?;
        Some((page, field))
    }

    /// Begins filling in, at the first field on screen or the next one after. False when there is
    /// nothing to fill in.
    pub fn start_filling(&mut self) -> (bool, Task<Message>) {
        let from = self.visible().first().copied().unwrap_or(0);
        let open = |(_, f): &(u32, &Field)| f.is_open();
        let first = self
            .fields()
            .filter(open)
            .find(|(page, _)| *page >= from)
            .or_else(|| self.fields().find(open))
            .map(|(page, f)| (page, f.id));
        match first {
            Some((page, id)) => (true, self.go_to_field(page, id)),
            None => (false, Task::none()),
        }
    }

    pub fn stop_filling(&mut self) {
        self.fields.filling = false;
        self.fields.current = None;
    }

    pub fn go_to_field(&mut self, page: u32, id: u32) -> Task<Message> {
        self.fields.filling = true;
        self.fields.current = Some((page, id));
        let rect = self.field().map(|(_, f)| f.rect);
        self.bring_in(page, rect)
    }

    /// The next or the previous field, around the ends. A group of buttons is one stop.
    pub fn step_field(&mut self, forward: bool) -> Task<Message> {
        let mut stops: Vec<(u32, &Field)> = vec![];
        let mut groups: HashMap<&str, usize> = HashMap::new();
        for (page, field) in self.fields().filter(|(_, f)| f.is_open()) {
            if matches!(field.kind, FieldKind::Radio { .. }) {
                match groups.entry(&field.name) {
                    Entry::Occupied(at) => {
                        if field.is_filled() {
                            stops[*at.get()] = (page, field);
                        }
                        continue;
                    }
                    Entry::Vacant(new) => new.insert(stops.len()),
                };
            }
            stops.push((page, field));
        }
        let now = self.field();
        let at = now.and_then(|(page, field)| {
            stops.iter().position(|(p, s)| {
                let radio = matches!(field.kind, FieldKind::Radio { .. });
                (*p, s.id) == (page, field.id) || radio && s.name == field.name
            })
        });
        let count = stops.len();
        if count == 0 {
            return Task::none();
        }
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, _) => 0,
        };
        let (page, id) = (stops[next].0, stops[next].1.id);
        self.go_to_field(page, id)
    }

    /// The next button of the group the current one is in, which is then on.
    pub fn step_choice(&mut self, forward: bool) -> Task<Message> {
        let Some((_, now)) = self.field() else {
            return Task::none();
        };
        match &now.kind {
            FieldKind::Radio { .. } => {
                let group: Vec<(u32, u32)> = self
                    .fields()
                    .filter(|(_, f)| f.name == now.name && f.is_open())
                    .map(|(p, f)| (p, f.id))
                    .collect();
                let at = group
                    .iter()
                    .position(|g| Some(*g) == self.fields.current)
                    .unwrap_or(0);
                let next = (at + if forward { 1 } else { group.len() - 1 }) % group.len();
                let (page, id) = group[next];
                Task::batch([self.go_to_field(page, id), self.fill(Fill::On(true))])
            }
            FieldKind::Choice { value, options, .. } => {
                let count = options.len();
                let at = options.iter().position(|o| o == value);
                let next = match (at, forward) {
                    (Some(at), true) => (at + 1).min(count.saturating_sub(1)),
                    (Some(at), false) => at.saturating_sub(1),
                    (None, _) => 0,
                };
                if count == 0 || at == Some(next) {
                    return Task::none();
                }
                self.fill(Fill::Chosen(vec![next as u32]))
            }
            _ => Task::none(),
        }
    }

    /// Fills in the current field. The page is drawn again with it.
    pub fn fill(&mut self, fill: Fill) -> Task<Message> {
        let (Some((page, id)), Some(document)) = (self.fields.current, self.document()) else {
            return Task::none();
        };
        let generation = self.generation;
        Task::perform(document.fill(page, id, fill), move |result| Message {
            generation,
            kind: Kind::Filled(page, id, result),
        })
    }

    pub(super) fn filled_in(
        &mut self,
        page: u32,
        id: u32,
        result: Result<Vec<Field>, Error>,
    ) -> Task<Message> {
        let fields = match result {
            Ok(fields) => fields,
            Err(Error::Cancelled | Error::Closed) => return Task::none(),
            Err(e) => {
                self.events.push(Event::NotFilled(e));
                return Task::none();
            }
        };
        let name = fields.iter().find(|f| f.id == id).map(|f| f.name.clone());
        self.fields.pages.insert(page, fields);
        // the same field on other pages changed with it
        let mut pages = vec![page];
        for (other, fields) in &self.fields.pages {
            if *other != page && fields.iter().any(|f| Some(&f.name) == name.as_ref()) {
                pages.push(*other);
                self.fields.left.push(*other);
            }
        }
        for page in pages {
            *self.fields.changes.entry(page).or_default() += 1;
            self.pictures.forget_thumb(page);
        }
        self.events.push(Event::Filled);
        Task::batch([self.refresh(), self.read_fields(), self.want_thumbs_again()])
    }

    /// A new document: its fields are read page by page, those on screen first.
    pub(super) fn find_fields(&mut self) -> Task<Message> {
        self.fields = Fields::default();
        if self.preview || !self.brings_form() {
            return Task::none();
        }
        let first = self.page;
        let count = self.page_count().min(PAGES);
        self.fields.cut = count < self.page_count();
        self.fields.left = (0..count).filter(|p| *p != first).rev().collect();
        self.fields.left.push(first);
        self.read_fields()
    }

    fn read_fields(&mut self) -> Task<Message> {
        if self.fields.reading.is_some() {
            return Task::none();
        }
        let (Some(page), Some(document)) = (self.fields.left.pop(), self.document().cloned()) else {
            return Task::none();
        };
        let priority = if self.visible().contains(&page) {
            Priority::Soon
        } else {
            Priority::Idle
        };
        let (task, handle) = stoppable(
            read(document, page, priority),
            move |r| Kind::Fields(page, r),
            self.generation,
        );
        self.fields.reading = Some(handle);
        task
    }

    pub(super) fn fields_read(&mut self, page: u32, fields: Vec<Field>) -> Task<Message> {
        self.fields.reading = None;
        if fields.is_empty() {
            self.fields.pages.remove(&page);
        } else {
            self.fields.pages.insert(page, fields);
        }
        if !self.fields.left.is_empty() {
            let (count, weight) = self
                .fields()
                .fold((0, 0), |(n, w), (_, f)| (n + 1, w + f.weight()));
            if count >= MOST || weight >= WEIGHT {
                // those that are here already may still have to be read again
                let Fields { pages, left, .. } = &mut self.fields;
                left.retain(|p| pages.contains_key(p));
                self.fields.cut = true;
            }
        }
        self.read_fields()
    }

    /// The field to fill in under a point of the stage.
    pub(crate) fn field_under(&self, at: Point) -> Option<(u32, u32)> {
        let (page, x, y) = self.page_under(at, false)?;
        let fields = self.fields.pages.get(&page)?;
        let under = fields
            .iter()
            .rev()
            .find(|f| f.is_open() && f.rect.contains(x, y))?;
        Some((page, under.id))
    }

    pub(crate) fn fields_on(&self, page: u32) -> &[Field] {
        self.fields.pages.get(&page).map_or(&[], Vec::as_slice)
    }
}

async fn read(document: Document, page: u32, priority: Priority) -> Vec<Field> {
    // a page whose fields can't be read has none to fill in
    document.fields(page, priority).await.unwrap_or_default()
}
