//! What can be known about a line without running anything that the folder brings: names read from
//! git's files, and carapace where it can start no program.
//!
//! This is looked for at every key, in whatever folder the shell is in, so the folder decides nothing
//! here: not what runs ([`carapace`]), not what is obeyed or how much is read ([`names`]), and not how
//! long it takes ([`aside`]).

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::OsString;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::{Kind, List, MOST_ROWS, Place, PlaceKind, Source, Suggestion, Told, Words};
use git::{Question, There, Wants};
use names::Names;

mod aside;
mod carapace;
mod git;
mod names;

/// What a row says of where it is from.
const READ: &str = "from the folder’s files: git was not started";
/// The remotes that one row names.
const NAMED: usize = 3;

/// Looks for what fits at `place`, which is the shell's reading of the line with this `number`. `env` is
/// what the tab's shell was started with.
///
/// It reads files and may take a while: it is called on a thread of its own. Once `stop` is set the
/// answer is of no use to anybody.
pub fn look(
    number: u64,
    told: &Told,
    place: &Place,
    env: &[(OsString, OsString)],
    stop: &AtomicBool,
) -> List {
    let mut list = List::new(number, Source::Quiet);
    // of other commands the shell knows all there is
    if !matches!(place.kind, PlaceKind::External(_)) || place.word.end != told.pos() {
        return list;
    }
    let (Some(raw), Some((_, before))) = (told.line().get(place.word.clone()), place.command.split_last())
    else {
        return list;
    };
    // an open quote is fine, and what only the shell can work out is looked for as it stands
    let word = unquote(raw).unwrap_or_else(|| raw.to_owned());
    let mut words: Vec<Option<String>> = before.iter().map(|word| unquote(word)).collect();
    // what stands behind these is a command of its own
    while let [Some(program), Some(next), ..] = &words[..]
        && matches!(&**program, "sudo" | "doas")
        && !next.starts_with('-')
    {
        words.remove(0);
    }
    let Some(program) = words.first().and_then(|word| carapace::name(word.as_deref()?)) else {
        return list;
    };

    let mut rows = Rows::new(raw, &word, place.word.clone());
    let (found, more) = match git::question(&words[1..], &word).filter(|_| program == "git") {
        Some(Question {
            folders,
            git_dir,
            wants,
            at,
        }) => {
            let folder = folders
                .iter()
                .fold(told.folder.clone(), |at, next| at.join(home(next, env)));
            let git_dir = git_dir.map(|dir| home(&dir, env));
            if !folder.is_absolute() {
                return list;
            }
            let names = aside::run(&told.folder, names::LIMIT, stop, move |given_up| {
                names::read(&folder, git_dir.as_deref(), given_up)
            });
            match names {
                Some(Some(names)) => {
                    list.more = names.more;
                    if names.elsewhere && !wants.remotes {
                        list.only = Some(Words::new("git", Suggestion::LABEL));
                    }
                    rows.names(&names, &wants, at);
                    let (found, more) = rows.best();
                    (known(found, &names, wants.branches), more)
                }
                // no repository, so there is nothing to ask for either
                Some(None) => return list,
                None => {
                    list.only = Some(Words::new("git", Suggestion::LABEL));
                    return list;
                }
            }
        }
        None => {
            let Some(question) = carapace::Question::new(&words, &word, env) else {
                return list;
            };
            let answer = question.known().or_else(|| {
                aside::run(
                    Path::new(&question.path.clone()),
                    carapace::LIMIT,
                    stop,
                    move |given_up| question.ask(given_up),
                )
                .flatten()
            });
            if let Some(answer) = answer {
                list.only = answer
                    .only
                    .as_deref()
                    .map(|name| Words::new(name, Suggestion::LABEL));
                for found in &answer.found {
                    rows.add(&found.text, 0, found.kind, &found.about, found.space);
                }
            }
            let (found, more) = rows.best();
            let from = |row: Suggestion| match row.kind {
                Kind::Flag => row.fact("from", "carapace, which starts nothing here"),
                _ => row.fact("from", "carapace"),
            };
            (found.into_iter().map(from).collect(), more)
        }
    };
    list.rows = found;
    list.more |= more;
    list.fit(told)
}

/// The rows that fit what is typed.
struct Rows<'a> {
    /// The typed word as it stands, without its quotes, and where.
    raw: &'a str,
    word: &'a str,
    part: Range<usize>,
    found: Vec<(Fit, Suggestion)>,
}

/// How well something fits, the best last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Scattered,
    Inside,
    Start,
}

impl<'a> Rows<'a> {
    fn new(raw: &'a str, word: &'a str, part: Range<usize>) -> Rows<'a> {
        Rows {
            raw,
            word,
            part,
            found: vec![],
        }
    }

    fn names(&mut self, names: &Names, wants: &Wants, at: usize) {
        if wants.branches {
            for name in &names.branches {
                let here = names.current.as_ref() == Some(name);
                let about = if here { "The branch you are on." } else { "" };
                self.add(name, at, Kind::Branch, about, true);
            }
        }
        if wants.there != There::None {
            // one that is on two remotes is one name
            let mut there: Vec<&str> = names
                .away
                .iter()
                .filter(|(remote, name)| match &wants.there {
                    There::On(on) => remote == on,
                    _ => names.branches.binary_search(name).is_err(),
                })
                .map(|(_, name)| &**name)
                .collect();
            there.sort_unstable();
            there.dedup();
            for name in there {
                self.add(name, at, Kind::Branch, "", true);
            }
        }
        if wants.away {
            for (remote, name) in &names.away {
                self.add(&format!("{remote}/{name}"), at, Kind::Branch, "", true);
            }
        }
        if wants.tags {
            for name in &names.tags {
                self.add(name, at, Kind::Tag, "", true);
            }
        }
        if wants.remotes {
            for name in &names.remotes {
                self.add(name, at, Kind::Remote, "", true);
            }
        }
    }

    /// Adds `text` if it fits what is typed from `at` on.
    fn add(&mut self, text: &str, at: usize, kind: Kind, about: &str, space: bool) {
        let Some(fit) = fit(text, &self.word[at..]) else {
            return;
        };
        // what is drawn has to be all there is, and as it is
        if *Words::new(text, Suggestion::LABEL) != *text {
            return;
        }
        let Some(written) = quote(text) else { return };
        // a quote can't start in the middle of a word
        if at > 0 && (written != text || self.raw != self.word) {
            return;
        }
        let mut row = Suggestion::new(&written, kind, self.part.start + at..self.part.end).about(about);
        row.label = Words::new(text, Suggestion::LABEL);
        row.space = space;
        self.found.push((fit, row));
    }

    /// As many as a list may have, and whether there were more.
    fn best(mut self) -> (Vec<Suggestion>, bool) {
        self.found.sort_by_key(|(fit, _)| Reverse(*fit));
        let more = self.found.len() > MOST_ROWS;
        (
            self.found
                .into_iter()
                .take(MOST_ROWS)
                .map(|(_, row)| row)
                .collect(),
            more,
        )
    }
}

/// The rows with what else is known of a name from git. `here`: branches of this repository are among them.
/// Only what is in the list is looked up, since there can be any number of names.
fn known(rows: Vec<Suggestion>, names: &Names, here: bool) -> Vec<Suggestion> {
    let branches = rows.iter().filter(|row| row.kind == Kind::Branch);
    let mut on: HashMap<String, Vec<&str>> = branches.map(|row| (row.label.to_string(), vec![])).collect();
    for (remote, name) in &names.away {
        if let Some(on) = on.get_mut(name) {
            on.push(remote);
        }
    }
    rows.into_iter()
        .map(|row| {
            let on = on.get(&*row.label).filter(|_| row.kind == Kind::Branch);
            let here = here
                && names
                    .branches
                    .binary_search_by(|name| (**name).cmp(&row.label))
                    .is_ok();
            match on.filter(|on| !on.is_empty()) {
                Some(on) => row.fact(if here { "also on" } else { "on" }, &few(on)),
                None => row,
            }
            .fact("read", READ)
        })
        .collect()
}

/// The first of `names`, and how many more there are.
fn few(names: &[&str]) -> String {
    let (named, more) = names.split_at(names.len().min(NAMED));
    match more.len() {
        0 => named.join(", "),
        more => format!("{} and {more} more", named.join(", ")),
    }
}

/// Large and small letters count as the same.
fn fit(text: &str, typed: &str) -> Option<Fit> {
    let lower = |text: &str| text.chars().flat_map(char::to_lowercase).collect::<String>();
    let (text, typed) = (lower(text), lower(typed));
    if text.starts_with(&typed) {
        return Some(Fit::Start);
    }
    if text.contains(&typed) {
        return Some(Fit::Inside);
    }
    let mut left = text.chars();
    typed
        .chars()
        .all(|c| left.any(|l| l == c))
        .then_some(Fit::Scattered)
}

/// A folder that starts with `~` is below the home of whoever types.
fn home(path: &Path, env: &[(OsString, OsString)]) -> PathBuf {
    let home = || {
        env.iter()
            .rev()
            .find(|(name, _)| name == "HOME")
            .map(|(_, home)| home)
    };
    match (path.strip_prefix("~"), home()) {
        (Ok(below), Some(home)) => Path::new(home).join(below),
        _ => path.to_owned(),
    }
}

/// `text` as one word of a nushell line. Names come from the folder, and `(x)` in one would be a command.
fn quote(text: &str) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || "_-./@+=:,%".contains(c);
    if text.contains(char::is_control) {
        return None;
    }
    Some(if !text.is_empty() && text.chars().all(plain) {
        text.to_owned()
    } else if !text.contains('\'') {
        format!("'{text}'")
    } else {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    })
}

/// What a word of a nushell line stands for. The last quote may still be open. `None` if only the shell can
/// say, as for `$x` and `(x)`.
fn unquote(word: &str) -> Option<String> {
    let mut out = String::new();
    let mut open = None;
    let mut letters = word.chars();
    while let Some(c) = letters.next() {
        match (open, c) {
            (None, '$' | '(') => return None,
            (None, '\'' | '"' | '`') => open = Some(c),
            (Some(quote), c) if quote == c => open = None,
            (Some('"'), '\\') => match letters.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('u') => return None,
                Some(c) => out.push(c),
                None => {}
            },
            _ => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
