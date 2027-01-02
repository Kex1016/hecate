//! What the model knows, without the lock and without the calls out of it.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use nucleo_matcher::{Matcher, chars};

use super::history::History;
use super::rank::{self, Typing};
use super::words::parts;
use super::{Did, Event, Key, Lookup};
use crate::suggest::{
    Act, Arguments, Enter, Hello, Kind, List, Look, MOST_ROWS, ParameterKind, Past, PlaceKind, Popover, Ran,
    Reply, Row, Settings, Signature, Source, Suggestion, TELL_AGAIN, Told, Typed, When,
};

/// How long a question waits for the shell to tell its line.
const QUESTION: Duration = Duration::from_secs(1);
/// How long a program that is asked isn't asked once more.
const ANSWER: Duration = Duration::from_secs(3);
/// How long Tab waits for what may come before the folder's files. Mostly that takes some 50 ms.
const BETTER: Duration = Duration::from_secs(1);

/// Why the list is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shut {
    /// It isn't.
    No,
    /// Until the line is changed.
    Edit,
    /// Until the next word begins.
    Word,
}

/// A list, and the line it is for.
struct Held {
    told: Told,
    /// Where the word began that was being typed.
    word: usize,
    list: List,
}

/// A row to be taken once the shell has told its line.
enum Want {
    First,
    Row(Typed),
}

pub struct State {
    settings: Settings,
    details: bool,
    history: History,
    matcher: Matcher,
    /// The line in the shell. None while there is no prompt.
    now: Option<Told>,
    /// Where the word begins that is being typed.
    word: usize,
    number: u64,
    /// What the shell looks up for the line.
    look: Look,
    shut: Shut,
    /// For the [`Lookup`] of this line.
    stop: Arc<AtomicBool>,
    /// The shell may answer twice, which is looked up once.
    looked_up: bool,

    shell: Option<Held>,
    quiet: Option<Held>,
    /// What was answered when somebody asked. It is good for as long as the word is typed.
    asked: Option<Held>,

    /// Somebody asks, and the shell hasn't told its line yet.
    question: Option<Instant>,
    asked_at: Instant,
    /// Somebody walks through the shell's own history.
    browsing: bool,
    /// Keys that went to the shell and that no line has come for. Rather too many than too few, as one line
    /// can be for several.
    on_way: u32,
    /// How often the shell was sent [`TELL_AGAIN`] since the last key, without an answer so far.
    again: u32,
    /// The same, from before the last key. Those are answered with the line before it.
    again_before: u32,
    again_at: Instant,
    want: Option<Want>,
    /// Since when Tab waits for what comes before the folder's files.
    better: Option<Instant>,
    /// What stands before the cursor once the row that was taken has arrived.
    taking: Option<String>,

    chosen: usize,
    moved: bool,
    lists: u64,
    popover: Option<Arc<Popover>>,
    events: Vec<Event>,
}

impl State {
    pub fn new(settings: Settings) -> State {
        State {
            settings,
            details: settings.details,
            history: History::default(),
            matcher: rank::matcher(),
            now: None,
            word: 0,
            number: 0,
            look: Look::No,
            shut: Shut::No,
            stop: Arc::default(),
            looked_up: false,
            shell: None,
            quiet: None,
            asked: None,
            question: None,
            asked_at: Instant::now(),
            browsing: false,
            on_way: 0,
            again: 0,
            again_before: 0,
            again_at: Instant::now(),
            want: None,
            better: None,
            taking: None,
            chosen: 0,
            moved: false,
            lists: 0,
            popover: None,
            events: vec![],
        }
    }

    pub fn popover(&self) -> Option<Arc<Popover>> {
        self.popover.clone()
    }

    /// What is to be told since the last time.
    pub fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn hello(&mut self, hello: Hello) {
        self.history = History::new(hello.history);
    }

    pub fn ran(&mut self, line: Option<String>) {
        self.close(Shut::No);
        let told = self.now.take();
        self.taking = None;
        (self.on_way, self.again, self.again_before) = (0, 0, 0);
        self.history.add(line.map(|line| Past {
            line,
            ran: Ran {
                when: Some(SystemTime::now()),
                folder: told.map(|told| Ran::folder(&told.folder)),
                ..Ran::default()
            },
        }));
    }

    pub fn ended(&mut self, took: Duration, status: Option<i32>) {
        self.history.ended(took, status);
    }

    pub fn hide(&mut self) {
        (self.question, self.want, self.better) = (None, None, None);
        if self.shut == Shut::No {
            self.close(Shut::Edit);
        }
    }

    pub fn set(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if old.details != settings.details {
            self.details = settings.details;
        }
        if old.when != settings.when {
            self.close(match settings.when {
                When::Typing => Shut::Edit,
                When::Asked | When::Never => Shut::Word,
            });
        }
        self.refresh();
    }

    pub fn told(&mut self, told: Told) -> Reply {
        self.number += 1;
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        self.looked_up = false;

        let (word, could_be_any) = {
            let parts = parts(told.before());
            let words = &parts[parts.len() - 1];
            let last = &words[words.len() - 1];
            (last.start, words.len() == 1 && last.is_empty())
        };
        let old = self.now.take();
        let same = old.as_ref() == Some(&told);
        // put in or taken away right before the cursor. Else the cursor moved, or vi took something away
        let edited = old
            .as_ref()
            .is_none_or(|old| old.line() != told.line() && old.before() != told.before());
        let another = old
            .as_ref()
            .is_none_or(|old| word != self.word || old.before().get(..word) != told.before().get(..word));
        // more than one letter at once, so more than one key
        let several = old.as_ref().is_none_or(|old| {
            let letters = |told: &Told| told.line().chars().count();
            letters(old).abs_diff(letters(&told)) > 1
        });
        self.word = word;
        if !same {
            (self.chosen, self.moved) = (0, false);
            self.better = None;
            self.on_way = self.on_way.saturating_sub(1);
        }
        let settled = same && self.settles();

        // Any other line can be one of several that are still coming, and programs are asked for the last
        self.question = self.question.filter(|at| at.elapsed() < QUESTION);
        let question = settled && self.question.take().is_some();
        let asked = question || same && self.look == Look::Asked && self.want.is_none();
        let arrived = self.taking.as_deref().map(|text| text == told.before());
        match arrived {
            _ if question => {
                self.taking = None;
                self.shut = Shut::No;
            }
            Some(false) => {}
            Some(true) => {
                self.taking = None;
                self.on_way = 0;
                // a folder goes on, and so does a command
                if told.before().ends_with(['/', ' ']) {
                    self.shut = self.at_first();
                }
            }
            None if asked => self.shut = Shut::No,
            None if self.browsing => self.shut = Shut::Edit,
            None if !edited && !same => self.shut = Shut::Edit,
            None if another => self.shut = self.at_first(),
            None if edited && self.shut == Shut::Edit => self.shut = self.at_first(),
            None => {}
        }
        self.look = match self.shut {
            Shut::Edit | Shut::Word => Look::No,
            Shut::No if asked => Look::Asked,
            Shut::No if could_be_any => Look::No,
            Shut::No => Look::Quiet,
        };
        if self.look == Look::No {
            self.forget_lists();
        } else {
            for held in [&mut self.shell, &mut self.quiet, &mut self.asked] {
                *held = held.take().and_then(|held| held.follow(&told, word));
            }
            self.asked = self.asked.take().filter(|held| held.word == word);
        }

        let end = told.pos() == told.line().len() && !told.line().trim().is_empty();
        let rest = end
            .then(|| self.history.rests(told.before()).next().map(|(rest, _)| rest))
            .flatten();
        self.now = Some(told);
        self.refresh();
        if settled
            && let Some(want) = self.want.take()
            && let Did::Type(keys) = self.take_wanted(&want)
        {
            self.events.push(Event::Type(keys));
        }
        if (self.want.is_some() || self.question.is_some()) && (same || several || self.on_way == 0) {
            // The last one may have come along with the letters of this line, and then it has no other answer.
            // Not at every line, as each answer starts the lookup again
            let keys = self.tell_again();
            self.events.push(Event::Type(keys));
        }
        Reply {
            number: self.number,
            rest,
            look: self.look,
        }
    }

    /// The same line came again. Whether that is the answer to a [`TELL_AGAIN`] sent after the last key, so
    /// that the shell has everything that was typed.
    fn settles(&mut self) -> bool {
        if self.again_before > 0 {
            self.again_before -= 1;
            return false;
        }
        self.again = self.again.saturating_sub(1);
        self.on_way = 0;
        true
    }

    fn tell_again(&mut self) -> Vec<u8> {
        self.again += 1;
        self.again_at = Instant::now();
        TELL_AGAIN.into()
    }

    pub fn list(&mut self, list: List) {
        let Some(told) = self.now.clone() else { return };
        if list.number != self.number || self.look == Look::No {
            return;
        }
        let held = Held {
            list: list.fit(&told),
            word: self.word,
            told,
        };
        match held.list.source {
            Source::Quiet => self.quiet = Some(held),
            Source::Shell => {
                match &held.list.place {
                    Some(_) if self.looked_up => {}
                    Some(place) => {
                        self.looked_up = true;
                        self.events.push(Event::Look(Lookup {
                            number: self.number,
                            told: held.told.clone(),
                            place: place.clone(),
                            stop: self.stop.clone(),
                        }));
                    }
                    // nobody will look, so what there is from before is over
                    None => self.quiet = self.quiet.take().filter(|q| q.list.number == self.number),
                }
                if self.look == Look::Asked {
                    (self.asked, self.shell) = (Some(held), None);
                } else {
                    self.shell = Some(held);
                }
            }
        }
        self.refresh();
        if let Some(since) = self.better
            && !self.better_may_come()
        {
            self.better = None;
            if since.elapsed() < BETTER
                && let Did::Type(keys) = self.take_first()
            {
                self.events.push(Event::Type(keys));
            }
        }
    }

    /// What a program takes comes before the files that the shell knows, and that is still looked up.
    fn better_may_come(&self) -> bool {
        let here = |held: &&Held| held.list.number == self.number;
        self.at_program() && self.quiet.as_ref().filter(here).is_none()
    }

    /// The word is for a program that the shell knows nothing of.
    fn at_program(&self) -> bool {
        let lists = [&self.asked, &self.shell].into_iter().flatten();
        let mut places = lists.filter_map(|held| held.list.place.as_ref());
        places.any(|place| matches!(place.kind, PlaceKind::External(_)))
    }

    pub fn key(&mut self, key: Key) -> Did {
        let did = self.key_at_prompt(key);
        if did == Did::Pass {
            self.browsing = matches!(key, Key::Up | Key::Down);
            self.question = None;
            self.want = None;
            self.better = None;
            self.taking = None;
            // what goes to a program never comes back as a line
            self.on_way += u32::from(self.now.is_some());
            self.again_before += std::mem::take(&mut self.again);
            // one that had no line of its own is not waited for forever
            if self.again_at.elapsed() > QUESTION {
                self.again_before = 0;
            }
            if self.moved {
                (self.chosen, self.moved) = (0, false);
                self.refresh();
            }
        }
        did
    }

    fn key_at_prompt(&mut self, key: Key) -> Did {
        if self.now.is_none() {
            return Did::Pass;
        }
        if key != Key::Tab {
            self.better = None;
        }
        let open = self.popover.clone();
        let rows = open.as_ref().map_or(0, |list| list.rows.len());
        let offers = self.offers();
        match key {
            Key::Tab if !self.moved => self.take_first(),
            Key::Tab => self.take_chosen(),
            Key::Down | Key::Up if rows > 0 && (self.moved || key == Key::Down) => {
                self.chosen = match key {
                    _ if !self.moved => 0,
                    Key::Down => (self.chosen + 1) % rows,
                    _ => (self.chosen + rows - 1) % rows,
                };
                self.moved = true;
                self.refresh();
                Did::Keep
            }
            Key::Enter if rows > 0 && self.moved && self.settings.enter == Enter::Chosen => {
                self.take_chosen()
            }
            Key::Down | Key::Up | Key::Enter => {
                self.hide();
                Did::Pass
            }
            Key::Escape => {
                let was_open = open.is_some();
                if was_open || self.asking() {
                    self.close(Shut::Word);
                }
                if was_open { Did::Keep } else { Did::Pass }
            }
            Key::Ask if open.is_none() || offers => self.ask(),
            Key::Ask => self.fold(),
            Key::Other => Did::Pass,
        }
    }

    pub fn act(&mut self, act: Act) -> Did {
        let Some(open) = self.popover.clone() else {
            return Did::Keep;
        };
        match act {
            Act::Take(id) => match open.row(id) {
                Some(row) => self.take_or_wait(Want::Row(row.suggestion.text.clone())),
                None => Did::Keep,
            },
            Act::Ask => self.ask(),
            Act::Details => self.fold(),
            Act::Close => {
                self.close(Shut::Word);
                Did::Keep
            }
        }
    }

    /// A program could be asked.
    fn offers(&self) -> bool {
        let open = self.popover.as_ref();
        open.is_some_and(|list| list.only.is_some() && !list.asking)
    }

    /// Tab, as long as nobody moved in the list.
    fn take_first(&mut self) -> Did {
        let none = self.popover.as_ref().is_none_or(|list| list.rows.is_empty());
        if none || self.offers() {
            return self.ask();
        }
        self.take_or_wait(Want::First)
    }

    fn fold(&mut self) -> Did {
        self.details = !self.details;
        self.events.push(Event::Details(self.details));
        self.refresh();
        Did::Keep
    }

    fn ask(&mut self) -> Did {
        if self.asking() && self.asked_at.elapsed() < ANSWER {
            return Did::Keep;
        }
        self.asked_at = Instant::now();
        self.question = Some(self.asked_at);
        (self.want, self.better) = (None, None);
        self.refresh();
        Did::Type(self.tell_again())
    }

    fn asking(&self) -> bool {
        let answered = self
            .asked
            .as_ref()
            .is_some_and(|held| held.list.number == self.number);
        self.question.is_some() || self.look == Look::Asked && !answered
    }

    fn take_chosen(&mut self) -> Did {
        match self.popover.as_ref().and_then(|list| list.chosen()) {
            Some(row) => self.take_or_wait(Want::Row(row.suggestion.text.clone())),
            None => Did::Keep,
        }
    }

    /// Takes the row now if the shell has told all that was typed.
    fn take_or_wait(&mut self, want: Want) -> Did {
        if self.on_way == 0 {
            return self.take_wanted(&want);
        }
        self.want = Some(want);
        self.question = None;
        Did::Type(self.tell_again())
    }

    fn take_wanted(&mut self, want: &Want) -> Did {
        let first = self.popover.as_ref().and_then(|list| list.rows.first());
        let file = first.is_some_and(|row| is_file(&row.suggestion));
        if matches!(want, Want::First) && file && self.better_may_come() {
            // a file that is about to move down isn't what Tab was pressed for
            let since = *self.better.get_or_insert_with(Instant::now);
            if since.elapsed() < BETTER {
                return Did::Keep;
            }
        }
        self.better = None;
        let rows = self.popover.iter().flat_map(|list| &list.rows);
        let at = match want {
            Want::First => Some(0),
            Want::Row(text) => rows.map(|r| &r.suggestion.text).position(|t| t == text),
        };
        at.map_or(Did::Keep, |at| self.take(at))
    }

    /// What is to be typed for a row: a backspace for each letter it stands in for, and its text as a paste.
    /// Of a word that it begins with only the rest is typed.
    fn take(&mut self, at: usize) -> Did {
        let list = self.popover.clone();
        let (Some(row), Some(told)) = (list.as_ref().and_then(|l| l.rows.get(at)), &self.now) else {
            return Did::Keep;
        };
        let row = &row.suggestion;
        let (before, word) = told.before().split_at(row.replaces.start);
        let (back, text) = match row.text.strip_prefix(word) {
            Some(rest) => (0, rest),
            // as many as nushell's backspace counts
            None => (chars::graphemes(word).count(), &*row.text),
        };
        let behind = &told.line()[told.pos()..];
        let space = if row.space && !behind.starts_with(' ') {
            " "
        } else {
            ""
        };
        let arrives = format!("{before}{}{space}", &*row.text);
        let mut keys = "\x7f".repeat(back);
        if !text.is_empty() || !space.is_empty() {
            keys += &format!("\x1b[200~{text}{space}\x1b[201~");
        }
        self.close(Shut::Edit);
        if keys.is_empty() {
            return Did::Keep;
        }
        self.taking = Some(arrives);
        self.again_before += std::mem::take(&mut self.again);
        // the shell tells some of the lines on the way there
        self.on_way = self
            .on_way
            .saturating_add(u32::try_from(back).unwrap_or(u32::MAX))
            .saturating_add(1);
        Did::Type(keys.into_bytes())
    }

    /// How a word begins.
    fn at_first(&self) -> Shut {
        match self.settings.when {
            When::Typing => Shut::No,
            When::Asked | When::Never => Shut::Word,
        }
    }

    fn close(&mut self, shut: Shut) {
        self.shut = shut;
        self.look = Look::No;
        self.stop.store(true, Ordering::Relaxed);
        (self.question, self.want, self.better) = (None, None, None);
        (self.chosen, self.moved) = (0, false);
        self.forget_lists();
        self.refresh();
    }

    fn forget_lists(&mut self) {
        (self.shell, self.quiet, self.asked) = (None, None, None);
    }

    /// Makes what is to be drawn from what is known.
    fn refresh(&mut self) {
        let mut next = self.build();
        if let Some(next) = &mut next {
            let same = |old: &Popover| {
                let names = |rows: &[Row]| -> Vec<(Kind, Typed)> {
                    let name = |r: &Row| (r.suggestion.kind, r.suggestion.text.clone());
                    rows.iter().map(name).collect()
                };
                names(&old.rows) == names(&next.rows)
            };
            if !self.popover.as_deref().is_some_and(same) {
                self.lists += 1;
            }
            next.list = self.lists;
        }
        if next.as_ref() != self.popover.as_deref() {
            self.popover = next.map(Arc::new);
            self.events.push(Event::Changed);
        }
    }

    fn build(&mut self) -> Option<Popover> {
        let told = self.now.as_ref()?;
        if self.look == Look::No {
            return None;
        }
        // what a program was asked for fits better than what is there anyway
        let program = self.at_program();
        let lists = match program {
            true => [&self.asked, &self.quiet, &self.shell],
            false => [&self.asked, &self.shell, &self.quiet],
        };
        let under = lists.iter().copied().flatten().find_map(Held::start);
        let under = under.unwrap_or(self.word);
        let mut rows = gather(
            &mut self.matcher,
            &self.history,
            told,
            lists,
            under,
            self.asked.is_some() || self.shell.is_some(),
            program,
        );
        if self.moved
            && let Some(old) = &self.popover
        {
            let mut still = old.rows.clone();
            rows.retain(|row| {
                let there = still
                    .iter_mut()
                    .find(|s| same_row(&s.suggestion, &row.suggestion));
                // it may know more by now
                there.map(|there| *there = row.clone()).is_none()
            });
            rows.splice(0..0, still);
        }
        let whole = |row: &Row| *row.suggestion.text == told.before()[row.suggestion.replaces.clone()];
        if !self.moved && rows.iter().all(whole) {
            rows.clear();
        }
        let more = rows.len() > MOST_ROWS || lists.iter().copied().flatten().any(|held| held.list.more);
        rows.truncate(MOST_ROWS);

        let arguments = [&self.shell, &self.asked].into_iter().flatten().find_map(|held| {
            let signature = held.list.signature.as_ref()?;
            let place = held.list.place.as_ref();
            let flag = rows.get(self.chosen).filter(|_| self.moved);
            let flag = flag.and_then(|row| flag_of(signature, &row.suggestion));
            (!signature.parameters.is_empty()).then(|| Arguments {
                at: flag.or_else(|| place.and_then(|place| signature.at(place))),
                signature: signature.clone(),
            })
        });
        let only = self.quiet.as_ref().filter(|_| self.asked.is_none());
        let only = only.and_then(|held| held.list.only.clone());
        let says = only.is_some() || arguments.as_ref().is_some_and(|a| a.at.is_some());
        (!rows.is_empty() || says).then(|| Popover {
            list: 0,
            told: told.clone(),
            under,
            rows,
            chosen: self.chosen,
            moved: self.moved,
            more,
            details: self.details,
            arguments,
            only,
            asking: self.asking(),
        })
    }

    #[cfg(test)]
    pub fn waited_long(&mut self) {
        self.better = self.better.and_then(|at| at.checked_sub(BETTER));
    }

    #[cfg(test)]
    pub fn asked_long_ago(&mut self) {
        self.question = self.question.and_then(|at| at.checked_sub(QUESTION));
    }
}

impl Held {
    /// The same for the line as it is now: without what was for another word. None if nothing is left.
    fn follow(mut self, told: &Told, word: usize) -> Option<Held> {
        let begins = |start: usize| {
            let old = self.told.before().get(..start);
            old.is_some() && old == told.before().get(..start)
        };
        if self.told.folder != told.folder {
            return None;
        }
        self.list.rows.retain(|row| begins(row.replaces.start));
        self.list.place = self.list.place.filter(|place| begins(place.word.start));
        let same_word = self.word == word && begins(word);
        if !same_word {
            self.list.only = None;
            self.list.place = None;
        }
        if self.list.place.is_none() {
            self.list.signature = None;
        }
        (same_word || !self.list.rows.is_empty()).then_some(self)
    }

    /// Where the names of its rows begin.
    fn start(&self) -> Option<usize> {
        let row = self.list.rows.first().map(|row| row.replaces.start);
        row.or_else(|| self.list.place.as_ref().map(|place| place.word.start))
    }
}

/// The rows of `lists` that fit `told`, and lines of the history if they are to be there, the best first.
/// `program`: it is for one that the shell knows nothing of. All the shell has then is the folder's files, so they
/// come after what somebody knows to fit.
fn gather(
    matcher: &mut Matcher,
    history: &History,
    told: &Told,
    lists: [&Option<Held>; 3],
    under: usize,
    lines: bool,
    program: bool,
) -> Vec<Row> {
    let before = told.before();
    let parts = parts(before);
    let words: &[Range<usize>] = &parts[parts.len() - 1];
    let word = words[words.len() - 1].start;
    let mut rows: Vec<(rank::Rank, Row)> = vec![];
    for held in lists.into_iter().flatten() {
        let fresh = held.told == *told;
        for row in &held.list.rows {
            let start = row.replaces.start;
            if let Some(name) = row.text.strip_prefix(['^', '%'])
                && !before[start..].starts_with(['^', '%'])
                && held.list.rows.iter().any(|other| *other.text == *name)
            {
                // the same command, called as a program or as the built-in one
                continue;
            }
            if let Some((_, there)) = rows
                .iter_mut()
                .find(|(_, there)| same_row(&there.suggestion, row))
            {
                // the same from two sources: the one that knows what it is. What a program named isn't just a file
                if there.suggestion.kind == Kind::Value
                    && row.kind != Kind::Value
                    && !(program && is_file(row))
                {
                    there.suggestion.kind = row.kind;
                    if there.suggestion.about.is_empty() {
                        there.suggestion.about = row.about.clone();
                    }
                }
                if there.suggestion.signature.is_none() {
                    there.suggestion.signature = row.signature.clone();
                }
                if there.suggestion.facts.is_empty() {
                    there.suggestion.facts = row.facts.clone();
                }
                continue;
            }
            let typing = Typing::new(&before[start..]);
            // one that is for the word before this fits only if it goes on with both
            let fits = fresh || held.word == word || typing.begins(&row.label);
            let found = typing.find(matcher, &row.label).filter(|_| fits);
            let (score, lit) = match found {
                Some(found) => found,
                // the source knows better why
                None if fresh => (0, vec![]),
                None => continue,
            };
            let command = match words {
                [first, ..] if start > first.start => &before[first.clone()],
                _ => "",
            };
            let used = history.used(command, row.text.trim_end());
            let rank = typing.rank(row, score, used);
            let mut suggestion = row.clone();
            suggestion.replaces = start..told.pos();
            rows.push((rank, Row { suggestion, lit }));
        }
    }
    if program {
        let spare: Vec<bool> = rows.iter().map(|(_, row)| is_file(&row.suggestion)).collect();
        if spare.contains(&false) {
            for ((rank, _), _) in rows.iter_mut().zip(spare).filter(|(_, spare)| *spare) {
                rank.later();
            }
        }
    }
    if lines && told.pos() == told.line().len() {
        let typing = Typing::new(&before[under..]);
        let mut left = rank::MOST_LINES;
        for (rest, ran) in history.rests(before) {
            let text = format!("{}{}", &before[under..], &*rest);
            if rows
                .iter()
                .any(|(_, r)| r.suggestion.text.trim_end() == text.trim_end())
            {
                continue;
            }
            let mut suggestion =
                Suggestion::new(&text, Kind::History, under..told.pos()).about("A line you ran before.");
            suggestion.ran = (*ran != Ran::default()).then(|| Box::new(ran.clone()));
            let lit = typing.find(matcher, &suggestion.label).map_or(vec![], |f| f.1);
            rows.push((typing.rank(&suggestion, 0, None), Row { suggestion, lit }));
            left -= 1;
            if left == 0 {
                break;
            }
        }
    }
    rank::sort(rows)
}

fn is_file(row: &Suggestion) -> bool {
    matches!(row.kind, Kind::File | Kind::Folder)
}

fn same_row(a: &Suggestion, b: &Suggestion) -> bool {
    a.text == b.text && a.replaces.start == b.replaces.start
}

/// The parameter that a row names.
fn flag_of(signature: &Signature, row: &Suggestion) -> Option<usize> {
    let text = row.text.trim_end();
    let long = text.strip_prefix("--");
    let mut short = text.strip_prefix('-')?.chars();
    let short = short.next().filter(|_| short.next().is_none());
    signature.parameters.iter().position(|p| {
        matches!(p.kind, ParameterKind::Named | ParameterKind::Switch)
            && match long {
                Some(name) => *p.name == *name,
                None => short.is_some() && p.short == short,
            }
    })
}
