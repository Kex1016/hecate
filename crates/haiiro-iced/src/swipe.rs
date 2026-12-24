//! [`Swipe`]: a finger on a part that draws rows of its own (a file list, a text) and scrolls them
//! itself: it is a tap, or it moves the rows. Lists made of parts have [`crate::scroll`] for that.

use iced::{Event, Point, Size, touch};

use crate::pointer::{Act, By, Taps, act};
use crate::scroll::SLOP;

/// What the finger did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swiped {
    /// It is on the part, and there is nothing to do yet.
    Held,
    /// It was lifted where it was put down, here; `count` is 2 for the second tap in a row, then 3.
    Tap { at: Point, count: u8 },
    /// It moved this many whole rows and columns further, towards the end when positive.
    By { rows: i32, cols: i32 },
}

/// The finger a part holds. Whatever [`Swipe::on`] returns, the event was the part's: capture it.
#[derive(Debug, Default)]
pub struct Swipe {
    held: Option<Held>,
    taps: Taps,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    finger: touch::Finger,
    from: Point,
    going: Option<Way>,
    /// The rows or columns told so far.
    told: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Rows,
    Cols,
}

impl Swipe {
    /// `over` says whether the pointer is on the part, `cell` how large a row and a column are.
    pub fn on(&mut self, event: &Event, over: bool, cell: Size) -> Option<Swiped> {
        let (Act::Down(By::Finger(finger))
        | Act::Moved(By::Finger(finger), _)
        | Act::Up(By::Finger(finger))
        | Act::Lost(By::Finger(finger))) = act(event)?
        else {
            return None;
        };
        if let Event::Touch(touch::Event::FingerPressed { position, .. }) = event {
            if self.held.is_some_and(|h| h.finger != finger) {
                return over.then_some(Swiped::Held);
            }
            // held already: its lift never came
            self.held = over.then_some(Held {
                finger,
                from: *position,
                going: None,
                told: 0,
            });
            return over.then_some(Swiped::Held);
        }
        let held = self.held.as_mut().filter(|h| h.finger == finger)?;
        match event {
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                let by = held.from - *position;
                let way = match held.going {
                    Some(way) => way,
                    None if by.x.abs().max(by.y.abs()) < SLOP => return Some(Swiped::Held),
                    None if by.y.abs() >= by.x.abs() => Way::Rows,
                    None => Way::Cols,
                };
                held.going = Some(way);
                let all = match way {
                    Way::Rows => by.y / cell.height,
                    Way::Cols => by.x / cell.width,
                } as i32;
                let more = all - held.told;
                held.told = all;
                Some(match way {
                    _ if more == 0 => Swiped::Held,
                    Way::Rows => Swiped::By { rows: more, cols: 0 },
                    Way::Cols => Swiped::By { rows: 0, cols: more },
                })
            }
            Event::Touch(touch::Event::FingerLifted { .. }) => {
                let Held { from, going, .. } = *held;
                self.held = None;
                Some(match going {
                    Some(_) => Swiped::Held,
                    None => Swiped::Tap {
                        at: from,
                        count: self.taps.count(By::Finger(finger), from),
                    },
                })
            }
            _ => {
                self.held = None;
                Some(Swiped::Held)
            }
        }
    }
}
