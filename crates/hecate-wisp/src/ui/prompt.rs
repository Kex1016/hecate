//! The prompt line and the menus: what is typed, how it is read, and what a menu offers.

use std::time::Instant;

use crate::act::{IoClass, Request, Signal, Who};
use crate::config::{BOXES, Layout};

/// What the line at the bottom asks.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    /// The filter is typed into `App::filter` as it goes.
    Filter,
    Nice {
        who: Vec<Who>,
        label: String,
        text: String,
        /// Raising priority or another user's process: it asks for the password.
        privileged: bool,
    },
    Io {
        who: Vec<Who>,
        label: String,
        text: String,
        privileged: bool,
    },
    Weights {
        unit: String,
        user: Option<u32>,
        text: String,
    },
    /// A second question: `text` says what, `because` why it is asked.
    Confirm {
        text: String,
        because: String,
        request: Request,
        /// When it was asked: the pad's A is ignored for a moment after.
        since: Instant,
    },
}

impl Prompt {
    /// The typed text, for the prompts that have some.
    pub fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            Prompt::Nice { text, .. } | Prompt::Io { text, .. } | Prompt::Weights { text, .. } => Some(text),
            _ => None,
        }
    }
}

/// `-5` to nice -5, within -20 to 19.
pub fn parse_nice(s: &str) -> Result<i32, String> {
    let n: i32 = s
        .trim()
        .parse()
        .map_err(|_| "a number from -20 to 19".to_string())?;
    if (-20..=19).contains(&n) {
        Ok(n)
    } else {
        Err("a number from -20 to 19".into())
    }
}

/// `be 4`, `best-effort`, `idle`, `rt 2`, `2 4`: a class and a level (0 to 7).
pub fn parse_io(s: &str) -> Result<(IoClass, u32), String> {
    let mut words = s.split_whitespace();
    let class = words
        .next()
        .and_then(IoClass::parse)
        .ok_or_else(|| "realtime, best-effort or idle, and a level 0 to 7".to_string())?;
    let level = match (class, words.next()) {
        (IoClass::Idle, _) => 0,
        (_, None) => 4,
        (_, Some(l)) => l
            .parse::<u32>()
            .ok()
            .filter(|l| *l <= 7)
            .ok_or_else(|| "a level from 0 to 7".to_string())?,
    };
    Ok((class, level))
}

/// `200 100`: the CPU and I/O weights of a unit (1 to 10000); one number sets both.
pub fn parse_weights(s: &str) -> Result<(u64, u64), String> {
    let ok = |w: &str| w.parse::<u64>().ok().filter(|w| (1..=10_000).contains(w));
    let mut words = s.split_whitespace();
    let cpu = words.next().and_then(ok).ok_or("weights from 1 to 10000")?;
    let io = match words.next() {
        None => cpu,
        Some(w) => ok(w).ok_or("weights from 1 to 10000")?,
    };
    Ok((cpu, io))
}

/// What choosing a menu entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Signal(Signal),
    StopUnit,
    /// Opens the priority menu.
    Priority,
    Nice,
    Io,
    Weights,
    Box(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: String,
    pub meta: String,
    /// The keys that choose it, each with what it does; Enter does the first.
    pub keys: Vec<(char, Act)>,
    /// Drawn with a check: the boxes menu.
    pub checked: Option<bool>,
    /// A rule is drawn above it.
    pub rule: bool,
    pub love: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<Item>,
    pub cursor: usize,
    /// Choosing an entry leaves the menu open (the boxes).
    pub stays: bool,
}

fn item(label: &str, meta: &str, keys: &[(char, Act)]) -> Item {
    Item {
        label: label.into(),
        meta: meta.into(),
        keys: keys.to_vec(),
        checked: None,
        rule: false,
        love: false,
    }
}

impl Menu {
    /// K: the signals, and the unit and priority entries when they apply. `unit` is the unit's
    /// name and how many processes it has.
    pub fn signal(target: &str, unit: Option<(&str, usize)>) -> Menu {
        use Act::Signal as S;
        let mut items = vec![
            item("end it", "TERM, lets it save", &[('t', S(Signal::Term))]),
            Item {
                love: true,
                ..item("kill it", "KILL, at once", &[('k', S(Signal::Kill))])
            },
            item("pause", "STOP", &[('s', S(Signal::Stop))]),
            item("resume", "CONT", &[('c', S(Signal::Cont))]),
            item("reload", "HUP", &[('h', S(Signal::Hup))]),
            item(
                "interrupt",
                "INT · USR1 · USR2",
                &[
                    ('i', S(Signal::Int)),
                    ('1', S(Signal::Usr1)),
                    ('2', S(Signal::Usr2)),
                ],
            ),
        ];
        if let Some((name, n)) = unit {
            items.push(Item {
                rule: true,
                ..item(
                    "stop the whole unit",
                    &format!("{name}, {n} process{}", if n == 1 { "" } else { "es" }),
                    &[('u', Act::StopUnit)],
                )
            });
        }
        items.push(Item {
            rule: unit.is_none(),
            ..item("priority…", "nice, io, unit weight", &[('n', Act::Priority)])
        });
        Menu {
            title: format!("signal {target}"),
            items,
            cursor: 0,
            stays: false,
        }
    }

    /// P: nice, I/O priority, and a unit's weights.
    pub fn priority(target: &str, unit: bool) -> Menu {
        let mut items = vec![
            item("nice", "-20 to 19, lower runs first", &[('n', Act::Nice)]),
            item("io", "class and level", &[('i', Act::Io)]),
        ];
        if unit {
            items.push(item(
                "unit weight",
                "CPUWeight and IOWeight",
                &[('w', Act::Weights)],
            ));
        }
        Menu {
            title: format!("priority {target}"),
            items,
            cursor: 0,
            stays: false,
        }
    }

    /// B: which boxes the overview shows.
    pub fn boxes(layout: &Layout) -> Menu {
        let items = BOXES
            .iter()
            .map(|b| Item {
                checked: Some(layout.shown(b)),
                ..item(b, "", &[(b.chars().next().unwrap_or('?'), Act::Box(b))])
            })
            .collect();
        Menu {
            title: "boxes".into(),
            items,
            cursor: 0,
            stays: true,
        }
    }

    pub fn step(&mut self, delta: isize) {
        let n = self.items.len() as isize;
        if n > 0 {
            self.cursor = (self.cursor as isize + delta).rem_euclid(n) as usize;
        }
    }

    /// What a typed character chooses.
    pub fn choose(&self, c: char) -> Option<Act> {
        self.items
            .iter()
            .flat_map(|i| i.keys.iter())
            .find(|(k, _)| *k == c)
            .map(|(_, a)| *a)
    }

    /// What Enter chooses.
    pub fn current(&self) -> Option<Act> {
        self.items
            .get(self.cursor)
            .and_then(|i| i.keys.first())
            .map(|(_, a)| *a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_is_a_number_in_range() {
        assert_eq!(parse_nice(" -5 "), Ok(-5));
        assert_eq!(parse_nice("19"), Ok(19));
        assert!(parse_nice("20").is_err());
        assert!(parse_nice("-21").is_err());
        assert!(parse_nice("x").is_err());
        assert!(parse_nice("").is_err());
    }

    #[test]
    fn io_is_a_class_and_a_level() {
        assert_eq!(parse_io("be 4"), Ok((IoClass::BestEffort, 4)));
        assert_eq!(parse_io("best-effort"), Ok((IoClass::BestEffort, 4)));
        assert_eq!(parse_io("idle 6"), Ok((IoClass::Idle, 0)));
        assert_eq!(parse_io("rt 0"), Ok((IoClass::Realtime, 0)));
        assert_eq!(parse_io("2 7"), Ok((IoClass::BestEffort, 7)));
        assert!(parse_io("be 8").is_err());
        assert!(parse_io("fast").is_err());
        assert!(parse_io("").is_err());
    }

    #[test]
    fn weights_are_one_or_two_numbers() {
        assert_eq!(parse_weights("200"), Ok((200, 200)));
        assert_eq!(parse_weights("200 50"), Ok((200, 50)));
        assert!(parse_weights("0").is_err());
        assert!(parse_weights("10001").is_err());
        assert!(parse_weights("1 x").is_err());
    }

    #[test]
    fn the_signal_menu_has_the_keys_of_the_board() {
        let m = Menu::signal("deepwell.x86_64 (5120)", Some(("app-steam.scope", 4)));
        assert_eq!(m.choose('t'), Some(Act::Signal(Signal::Term)));
        assert_eq!(m.choose('k'), Some(Act::Signal(Signal::Kill)));
        assert_eq!(m.choose('1'), Some(Act::Signal(Signal::Usr1)));
        assert_eq!(m.choose('u'), Some(Act::StopUnit));
        assert_eq!(m.choose('n'), Some(Act::Priority));
        assert_eq!(m.choose('z'), None);
        assert_eq!(m.current(), Some(Act::Signal(Signal::Term)));
        assert_eq!(m.items[6].meta, "app-steam.scope, 4 processes");
        assert!(Menu::signal("x", None).choose('u').is_none());
    }

    #[test]
    fn the_cursor_wraps() {
        let mut m = Menu::priority("x", false);
        assert_eq!(m.items.len(), 2);
        m.step(-1);
        assert_eq!(m.cursor, 1);
        m.step(1);
        assert_eq!(m.cursor, 0);
        assert_eq!(Menu::priority("x", true).choose('w'), Some(Act::Weights));
    }

    #[test]
    fn the_boxes_menu_shows_what_is_on() {
        let mut l = Layout::default();
        l.toggle("gpu");
        let m = Menu::boxes(&l);
        assert_eq!(m.items.len(), BOXES.len());
        let gpu = m.items.iter().find(|i| i.label == "gpu").unwrap();
        assert_eq!(gpu.checked, Some(false));
        assert_eq!(m.choose('g'), Some(Act::Box("gpu")));
        assert!(m.stays);
    }
}
