//! The commands of a shell that marks them (OSC 133), and where each began.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::vt::Terminal;
use crate::vt::effect::SemanticPromptKind as Kind;
use crate::vt::grid_ref::TrackedGridRef;
use crate::vt::point::{Coordinate, Point, Space};

/// Commands remembered. Each holds on to a row, which costs a little on every scroll.
const MOST: usize = 500;

/// How a command is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandState {
    Running,
    /// With the code it ended with, when the shell said so.
    Ended(Option<i32>),
}

impl CommandState {
    pub fn failed(self) -> bool {
        matches!(self, CommandState::Ended(Some(code)) if code != 0)
    }
}

/// A command that was run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// Counts up, from 1.
    pub id: u64,
    /// What was typed, when the shell told it.
    pub text: String,
    pub state: CommandState,
    /// How long it ran, or has run so far.
    pub took: Duration,
}

struct Kept {
    command: Command,
    began: Instant,
    /// `None` once a reset took its rows.
    row: Option<TrackedGridRef<'static>>,
}

impl Kept {
    fn row(&self) -> Option<u64> {
        self.row.as_ref().and_then(row_of)
    }

    fn runs(&self) -> bool {
        self.command.state == CommandState::Running
    }
}

/// The row of the whole screen, `None` when it isn't kept any more.
fn row_of(place: &TrackedGridRef<'static>) -> Option<u64> {
    let at = place.point(Space::Screen).ok()??;
    Some(u64::from(at.y))
}

#[derive(Default)]
pub(super) struct Marks {
    kept: VecDeque<Kept>,
    last: u64,
    /// Where the line being typed starts.
    line: Option<TrackedGridRef<'static>>,
}

/// What a shell said at one point of its output.
#[derive(Clone, Debug)]
pub(super) struct Mark {
    pub kind: Kind,
    pub code: Option<i32>,
    pub text: String,
}

impl Marks {
    /// Takes a mark in, with the cursor still where it was said. Gives the command that changed.
    pub fn mark(&mut self, term: &Terminal<'static>, mark: Mark, now: Instant) -> Option<Command> {
        let here = || {
            let at = Coordinate {
                x: 0,
                y: u32::from(term.cursor_y().ok()?),
            };
            term.track_grid_ref(Point::Active(at)).ok()
        };
        match mark.kind {
            Kind::PromptStart => {
                self.line = here();
                // the shell didn't say how the last one ended, but it is done with it
                let ended = self.end(None, now);
                // Commands are above the prompt. One that isn't was cleared away with its rows.
                let row = self.line.as_ref().and_then(row_of);
                while self.kept.back().is_some_and(|k| k.row() >= row) {
                    self.kept.pop_back();
                }
                ended
            }
            Kind::InputStart => {
                self.line = here().or(self.line.take());
                None
            }
            Kind::OutputStart => {
                // With no prompt since the last one it is the same command, told twice: nushell marks
                // the output itself, after the mark that carries the command's words.
                if self.line.is_none() && self.kept.back().is_some_and(Kept::runs) {
                    return None;
                }
                self.end(None, now);
                let row = self.line.take().or_else(here)?;
                self.last += 1;
                let command = Command {
                    id: self.last,
                    text: mark.text,
                    state: CommandState::Running,
                    took: Duration::ZERO,
                };
                if self.kept.len() == MOST {
                    self.kept.pop_front();
                }
                self.kept.push_back(Kept {
                    command: command.clone(),
                    began: now,
                    row: Some(row),
                });
                Some(command)
            }
            Kind::CommandEnd => self.end(mark.code, now),
            _ => None,
        }
    }

    fn end(&mut self, code: Option<i32>, now: Instant) -> Option<Command> {
        let last = self.kept.back_mut()?;
        if !last.runs() {
            return None;
        }
        last.command.state = CommandState::Ended(code);
        last.command.took = now.saturating_duration_since(last.began);
        Some(last.command.clone())
    }

    /// The screen was reset. A command that still runs is kept, without a row, so that its end is
    /// heard.
    pub fn clear(&mut self) {
        self.kept.retain(Kept::runs);
        for k in &mut self.kept {
            k.row = None;
        }
        self.line = None;
    }

    /// The commands from the oldest one whose row is still kept, each with its row of the whole screen.
    pub fn all(&self, now: Instant) -> impl DoubleEndedIterator<Item = (u64, Command)> + '_ {
        self.kept.iter().filter_map(move |k| {
            let mut command = k.command.clone();
            if command.state == CommandState::Running {
                command.took = now.saturating_duration_since(k.began);
            }
            Some((k.row()?, command))
        })
    }

    /// The commands that began in `count` rows from `top`, each row once.
    pub fn within(&mut self, top: u64, count: u16) -> Vec<(u16, CommandState)> {
        // One that runs stays, row or not: whoever heard that it began waits for its end.
        while self.kept.front().is_some_and(|k| !k.runs() && k.row().is_none()) {
            self.kept.pop_front();
        }
        // They are in the order they were run in, and so are their rows.
        let first = self.kept.partition_point(|k| k.row().is_none_or(|row| row < top));
        let mut out: Vec<(u16, CommandState)> = Vec::new();
        for k in self.kept.range(first..) {
            let Some(row) = k.row() else { continue };
            let Some(row) = row.checked_sub(top).filter(|r| *r < u64::from(count)) else {
                break;
            };
            let row = row as u16;
            out.retain(|(r, _)| *r != row);
            out.push((row, k.command.state));
        }
        out
    }
}
