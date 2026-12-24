//! Highlights and notes: made from marked text, drawn as marks, written into a copy, and found
//! again by their words in a file that changed.

use std::collections::HashMap;
use std::sync::Arc;

use hecate_lectern::engine::{Document, Highlight, PageText, Priority};
use hecate_lectern::viewer::{Colour, Mark, Part};

use super::state::{Note, new_id};

/// How many pages up and down a note's words are looked for.
const REACH: u32 = 12;

pub fn made(part: Part, colour: Colour, note: &str, now: i64) -> Note {
    Note {
        id: new_id(),
        page: part.page,
        from: part.chars.start,
        to: part.chars.end,
        rects: part.rects,
        colour: colour.into(),
        quote: part.text,
        note: note.to_owned(),
        made: now,
        lost: false,
    }
}

pub fn marks(notes: &[Note]) -> Vec<Mark> {
    let there = notes.iter().filter(|n| !n.lost);
    there
        .map(|n| Mark {
            id: n.id,
            page: n.page,
            rects: n.rects.clone(),
            colour: n.colour.into(),
            note: !n.note.is_empty(),
        })
        .collect()
}

/// For a copy with the notes in it.
pub fn highlights(notes: &[Note]) -> Vec<Highlight> {
    let there = notes.iter().filter(|n| !n.lost);
    there
        .map(|n| Highlight {
            page: n.page,
            rects: n.rects.clone(),
            colour: match n.colour.into() {
                Colour::Gold => [0xf6, 0xc1, 0x77],
                Colour::Foam => [0x9c, 0xcf, 0xd8],
                Colour::Rose => [0xeb, 0xbc, 0xba],
            },
            note: n.note.clone(),
        })
        .collect()
}

/// Looks for the notes' words in a file that changed, on their pages first and then around them.
/// Those that aren't found are marked as lost. The words of a locked file aren't kept, so its notes
/// stay where they were as long as the page has that much text. This reads pages, so not in the
/// window's thread.
pub fn place_again(document: &Document, notes: Vec<Note>) -> Vec<Note> {
    let mut pages: HashMap<u32, Option<Page>> = HashMap::new();
    let count = document.page_count();
    notes
        .into_iter()
        .map(|note| {
            if note.quote.is_empty() {
                let page = note.page;
                let there = page < count;
                let read = there.then(|| pages.entry(page).or_insert_with(|| Page::read(document, page)));
                return match read {
                    Some(Some(read)) if note.from < note.to && note.to <= read.text.len() => Note {
                        rects: read.text.rects(note.from..note.to),
                        lost: false,
                        ..note
                    },
                    _ => Note { lost: true, ..note },
                };
            }
            let words = letters(&note.quote);
            let near = (0..=REACH).flat_map(|d| [note.page.checked_add(d), note.page.checked_sub(d.max(1))]);
            for page in near.flatten().filter(|p| *p < count) {
                let read = pages.entry(page).or_insert_with(|| Page::read(document, page));
                let Some(read) = read else { continue };
                // on its own page the place it had decides between several
                let about = if page == note.page { note.from } else { 0 };
                if let Some(chars) = read.find(&words, about) {
                    return Note {
                        page,
                        from: chars.start,
                        to: chars.end,
                        rects: read.text.rects(chars),
                        lost: false,
                        ..note
                    };
                }
            }
            Note { lost: true, ..note }
        })
        .collect()
}

/// The letters and digits alone: spaces, line breaks and hyphens move when a file is made anew.
fn letters(text: &str) -> Vec<char> {
    let only: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
    if only.is_empty() {
        return text.chars().filter(|c| !c.is_whitespace()).collect();
    }
    only
}

struct Page {
    text: Arc<PageText>,
    /// Its characters without spaces, and where each is.
    chars: Vec<(char, usize)>,
}

impl Page {
    fn read(document: &Document, page: u32) -> Option<Page> {
        let text = document.text(page, Priority::Soon).wait().ok()?;
        let chars = (0..text.len())
            .filter_map(|i| {
                let c = text.text(i..i + 1).chars().next()?;
                (!c.is_whitespace()).then_some((c, i))
            })
            .collect();
        Some(Page { text, chars })
    }

    fn find(&self, words: &[char], about: usize) -> Option<std::ops::Range<usize>> {
        let first = *words.first()?;
        let plain = words.iter().all(|c| c.is_alphanumeric());
        let kept: Vec<(char, usize)> = self
            .chars
            .iter()
            .filter(|(c, _)| !plain || c.is_alphanumeric())
            .copied()
            .collect();
        kept.windows(words.len())
            .filter(|w| w[0].0 == first && w.iter().zip(words).all(|((c, _), want)| c == want))
            .map(|w| w[0].1..w[w.len() - 1].1 + 1)
            .min_by_key(|r| r.start.abs_diff(about))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_compared_without_what_moves() {
        assert_eq!(letters("for a-\nwhile"), "forawhile".chars().collect::<Vec<_>>());
        assert_eq!(letters(" -- "), ['-', '-']);
    }
}
