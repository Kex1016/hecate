//! A running search and what it found.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced::futures::Stream;
use haiiro_iced::iced::futures::channel::mpsc;

use crate::engine::{Document, Match, PageMatches, PageText, Rect, SearchOptions, Searched};

/// The most matches kept: enough for a list nobody reads to its end.
pub const MAX_HITS: usize = 50_000;
/// How often the window hears of new matches.
const EVERY: Duration = Duration::from_millis(40);

/// A match: the page it is on, and which of the page's it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub page: u32,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Batch {
    id: u64,
    pages: Vec<PageMatches>,
    done: bool,
}

/// Searches on a thread of its own: comparing a page of 200,000 letters takes longer than a frame.
pub(super) fn run(
    document: Document,
    text: String,
    options: SearchOptions,
    from: u32,
    id: u64,
) -> impl Stream<Item = Batch> + Send + use<> {
    let (tx, rx) = mpsc::unbounded();
    let started = std::thread::Builder::new()
        .name("lectern-find".into())
        .spawn(move || {
            let mut search = document.search(&text, options, from);
            let mut pages = vec![];
            let mut told = Instant::now();
            loop {
                let page = search.next();
                let done = page.is_none();
                let found = page.as_ref().is_some_and(|p| !p.matches.is_empty());
                pages.extend(page);
                if done || told.elapsed() >= EVERY || (found && pages.len() == 1) {
                    told = Instant::now();
                    let pages = std::mem::take(&mut pages);
                    // nobody listens any more: the search is over, and so is this thread
                    if tx.unbounded_send(Batch { id, pages, done }).is_err() || done {
                        return;
                    }
                }
            }
        });
    if let Err(e) = started {
        tracing::error!("starting a search: {e}");
    }
    rx
}

pub struct Find {
    id: u64,
    pub text: String,
    pub options: SearchOptions,
    /// The page it began on.
    from: u32,
    pages: BTreeMap<u32, Vec<Match>>,
    /// How many matches come before each page's, for the list. Renewed with every batch.
    before: Vec<(u32, usize)>,
    total: usize,
    searched: u32,
    page_count: u32,
    without_text: u32,
    failed: u32,
    cut: bool,
    done: bool,
    at: Option<Hit>,
    /// Where the matches are on the pages on screen.
    rects: HashMap<u32, Vec<Vec<Rect>>>,
}

impl Find {
    pub(super) fn new(text: &str, options: SearchOptions, from: u32, page_count: u32, id: u64) -> Find {
        Find {
            id,
            text: text.to_owned(),
            options,
            from,
            pages: BTreeMap::new(),
            before: vec![],
            total: 0,
            searched: 0,
            page_count,
            without_text: 0,
            failed: 0,
            cut: false,
            done: false,
            at: None,
            rects: HashMap::new(),
        }
    }

    /// False for a batch of an earlier search.
    pub(super) fn take(&mut self, batch: Batch) -> bool {
        if batch.id != self.id {
            return false;
        }
        for mut page in batch.pages {
            self.searched += 1;
            match page.searched {
                Searched::Yes => {}
                Searched::NoText => self.without_text += 1,
                Searched::Partly => self.cut = true,
                Searched::Failed(_) => self.failed += 1,
            }
            let room = MAX_HITS - self.total;
            if page.matches.len() > room {
                page.matches.truncate(room);
                self.cut = true;
            }
            if !page.matches.is_empty() {
                self.total += page.matches.len();
                self.pages.insert(page.page, page.matches);
            }
        }
        self.done |= batch.done;
        let mut sum = 0;
        self.before.clear();
        for (page, matches) in &self.pages {
            self.before.push((*page, sum));
            sum += matches.len();
        }
        true
    }

    pub fn total(&self) -> usize {
        self.total
    }

    /// How many pages have a match.
    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Not everything was searched or kept: pages too full, or too many matches.
    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// Pages searched so far that have no text, as in a scan.
    pub fn without_text(&self) -> u32 {
        self.without_text
    }

    pub fn failed(&self) -> u32 {
        self.failed
    }

    /// The file has no text at all, so "not found" would be a lie.
    pub fn nothing_to_search(&self) -> bool {
        self.done && self.without_text == self.page_count
    }

    pub fn at(&self) -> Option<Hit> {
        self.at
    }

    pub(super) fn set_at(&mut self, hit: Hit) {
        self.at = Some(hit);
    }

    /// The first match from where the search began.
    pub(super) fn first(&self) -> Option<Hit> {
        let from = self.pages.range(self.from..).next();
        let page = *from.or_else(|| self.pages.iter().next())?.0;
        Some(Hit { page, index: 0 })
    }

    /// The match after the current one, or before it.
    pub(super) fn step(&self, forward: bool) -> Option<Hit> {
        let Some(at) = self.at else { return self.first() };
        let count = |page: u32| self.pages.get(&page).map_or(0, Vec::len);
        if forward {
            if at.index + 1 < count(at.page) {
                return Some(Hit {
                    index: at.index + 1,
                    ..at
                });
            }
            let next = self.pages.range(at.page + 1..).next();
            let page = *next.or_else(|| self.pages.iter().next())?.0;
            return Some(Hit { page, index: 0 });
        }
        if at.index > 0 {
            return Some(Hit {
                index: at.index - 1,
                ..at
            });
        }
        let last = self.pages.range(..at.page).next_back();
        let (page, matches) = last.or_else(|| self.pages.iter().next_back())?;
        Some(Hit {
            page: *page,
            index: matches.len() - 1,
        })
    }

    pub(super) fn range(&self, hit: Hit) -> Option<Range<usize>> {
        Some(self.pages.get(&hit.page)?.get(hit.index)?.range.clone())
    }

    /// The match at a place in the list of all of them, in reading order.
    pub fn row(&self, row: usize) -> Option<(Hit, &Match)> {
        let i = self
            .before
            .partition_point(|(_, before)| *before <= row)
            .checked_sub(1)?;
        let (page, before) = self.before[i];
        let index = row - before;
        let found = self.pages.get(&page)?.get(index)?;
        Some((Hit { page, index }, found))
    }

    pub fn row_of(&self, hit: Hit) -> Option<usize> {
        let i = self.before.binary_search_by_key(&hit.page, |(p, _)| *p).ok()?;
        Some(self.before[i].1 + hit.index)
    }

    /// The pages with a match, for the document line.
    pub fn hit_pages(&self) -> impl Iterator<Item = u32> + '_ {
        self.pages.keys().copied()
    }

    /// Finds where the matches are on the pages whose text is there.
    pub(super) fn lay(&mut self, texts: &HashMap<u32, Arc<PageText>>) {
        self.rects.retain(|page, _| texts.contains_key(page));
        let missing: HashSet<u32> = texts
            .keys()
            .filter(|p| self.pages.contains_key(p) && !self.rects.contains_key(p))
            .copied()
            .collect();
        for page in missing {
            let rects = self.pages[&page]
                .iter()
                .map(|m| texts[&page].rects(m.range.clone()))
                .collect();
            self.rects.insert(page, rects);
        }
    }

    /// The matches on a page on screen, each with its boxes.
    pub(crate) fn rects(&self, page: u32) -> &[Vec<Rect>] {
        self.rects.get(&page).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(page: u32, count: usize) -> PageMatches {
        PageMatches {
            page,
            matches: (0..count)
                .map(|i| Match {
                    range: i..i + 1,
                    before: String::new(),
                    hit: format!("{page}.{i}"),
                    after: String::new(),
                })
                .collect(),
            searched: Searched::Yes,
        }
    }

    fn hit(page: u32, index: usize) -> Hit {
        Hit { page, index }
    }

    fn batch(id: u64, pages: Vec<PageMatches>, done: bool) -> Batch {
        Batch { id, pages, done }
    }

    #[test]
    fn it_begins_at_the_page_and_goes_around() {
        let mut find = Find::new("x", SearchOptions::default(), 5, 10, 1);
        assert!(find.take(batch(1, vec![matches(5, 0), matches(6, 2)], false)));
        assert_eq!(find.first(), Some(hit(6, 0)));
        find.set_at(hit(6, 0));
        assert!(find.take(batch(1, vec![matches(8, 1), matches(2, 1)], true)));
        assert_eq!(find.at(), Some(hit(6, 0)), "more matches move nothing");
        let mut walked = vec![];
        for _ in 0..4 {
            let next = find.step(true).unwrap();
            find.set_at(next);
            walked.push(next);
        }
        assert_eq!(walked, [hit(6, 1), hit(8, 0), hit(2, 0), hit(6, 0)]);
        assert_eq!(find.step(false), Some(hit(2, 0)));
        find.set_at(hit(2, 0));
        assert_eq!(find.step(false), Some(hit(8, 0)));
    }

    #[test]
    fn the_list_is_in_reading_order() {
        let mut find = Find::new("x", SearchOptions::default(), 5, 10, 1);
        find.take(batch(1, vec![matches(5, 2), matches(9, 1)], false));
        find.take(batch(1, vec![matches(0, 3)], true));
        let rows: Vec<_> = (0..find.total()).map(|r| find.row(r).unwrap()).collect();
        let hits: Vec<_> = rows.iter().map(|(h, _)| *h).collect();
        assert_eq!(
            hits,
            [hit(0, 0), hit(0, 1), hit(0, 2), hit(5, 0), hit(5, 1), hit(9, 0)]
        );
        assert_eq!(rows[4].1.hit, "5.1");
        for (row, (hit, _)) in rows.iter().enumerate() {
            assert_eq!(find.row_of(*hit), Some(row));
        }
        assert!(find.row(6).is_none());
    }

    #[test]
    fn a_file_without_text_says_so_and_an_old_search_is_ignored() {
        let mut find = Find::new("x", SearchOptions::default(), 0, 2, 2);
        assert!(!find.take(batch(1, vec![matches(0, 1)], true)));
        assert_eq!(find.total(), 0);
        let scan = |page| PageMatches {
            searched: Searched::NoText,
            ..matches(page, 0)
        };
        find.take(batch(2, vec![scan(0)], false));
        assert!(!find.nothing_to_search(), "not before the end");
        find.take(batch(2, vec![scan(1)], true));
        assert!(find.nothing_to_search());
    }

    #[test]
    fn a_file_full_of_matches_is_cut() {
        let mut find = Find::new("x", SearchOptions::default(), 0, 9, 1);
        for page in 0..6 {
            find.take(batch(1, vec![matches(page, 9_999)], false));
        }
        assert_eq!(find.total(), MAX_HITS);
        assert!(find.is_cut());
    }
}
