//! A script of inputs for the headless harness (`hecate-scry --script FILE`): keys and pad
//! input go in exactly as a person's would, with no compositor seat in between, and `mark`
//! lines tell the harness when to take a screenshot.
//!
//! ```text
//! wait 800          # milliseconds
//! key l             # a chord, in keymap syntax: <S-Left>, <Space>, g g
//! type tarn         # text into the prompt
//! pad RB            # a press and release
//! axis RT 1.0       # an axis value (sticks -1..1, triggers 0..1)
//! hover 0.6         # the pointer over the seek bar at 60 %
//! mark single       # print "MARK single" and wait for the harness (1.5 s)
//! quit
//! ```

use std::path::Path;
use std::time::{Duration, Instant};

use haiiro_iced::pad::{Axis, Button, Input};
use hecate_keys::Key;

#[derive(Debug, Clone)]
pub enum Step {
    Wait(Duration),
    Key(Vec<Key>),
    Type(String),
    Pad(Button),
    Axis(Axis, f32),
    Hover(Option<f32>),
    Mark(String),
    Quit,
}

#[derive(Debug, Clone)]
pub struct Script {
    pub steps: Vec<Step>,
    pub next: usize,
    pub at: Option<Instant>,
}

/// How long a mark holds still for the screenshot.
pub const MARK_HOLD: Duration = Duration::from_millis(1500);

fn button(s: &str) -> Option<Button> {
    Some(match s {
        "A" => Button::A,
        "B" => Button::B,
        "X" => Button::X,
        "Y" => Button::Y,
        "LB" => Button::LB,
        "RB" => Button::RB,
        "LT" => Button::LT,
        "RT" => Button::RT,
        "View" => Button::View,
        "Menu" => Button::Menu,
        "Up" => Button::Up,
        "Down" => Button::Down,
        "Left" => Button::Left,
        "Right" => Button::Right,
        _ => return None,
    })
}

fn axis(s: &str) -> Option<Axis> {
    Some(match s {
        "LeftX" => Axis::LeftX,
        "LeftY" => Axis::LeftY,
        "RightX" => Axis::RightX,
        "RightY" => Axis::RightY,
        "LT" => Axis::LT,
        "RT" => Axis::RT,
        _ => return None,
    })
}

impl Script {
    pub fn parse(text: &str) -> Result<Script, String> {
        let mut steps = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split(" #").next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let rest = rest.trim();
            let bad = || format!("script line {}: {raw}", n + 1);
            steps.push(match word {
                "wait" => Step::Wait(Duration::from_millis(rest.parse().map_err(|_| bad())?)),
                "key" => Step::Key(hecate_keys::parse_sequence(rest).map_err(|_| bad())?),
                "type" => Step::Type(rest.to_string()),
                "pad" => Step::Pad(button(rest).ok_or_else(bad)?),
                "axis" => {
                    let (a, v) = rest.split_once(' ').ok_or_else(bad)?;
                    Step::Axis(axis(a).ok_or_else(bad)?, v.trim().parse().map_err(|_| bad())?)
                }
                "hover" => Step::Hover(if rest == "off" {
                    None
                } else {
                    Some(rest.parse().map_err(|_| bad())?)
                }),
                "mark" => Step::Mark(rest.to_string()),
                "quit" => Step::Quit,
                _ => return Err(bad()),
            });
        }
        Ok(Script {
            steps,
            next: 0,
            at: None,
        })
    }

    pub fn load(path: &Path) -> Result<Script, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Script::parse(&text)
    }

    /// The steps due at `now`, holding for waits and marks.
    pub fn due(&mut self, now: Instant) -> Vec<Step> {
        let mut out = Vec::new();
        if self.at.is_some_and(|t| now < t) {
            return out;
        }
        self.at = None;
        while let Some(s) = self.steps.get(self.next).cloned() {
            self.next += 1;
            match &s {
                Step::Wait(d) => {
                    self.at = Some(now + *d);
                    return out;
                }
                Step::Mark(_) => {
                    self.at = Some(now + MARK_HOLD);
                    out.push(s);
                    return out;
                }
                _ => out.push(s),
            }
        }
        out
    }

    pub fn finished(&self) -> bool {
        self.next >= self.steps.len() && self.at.is_none()
    }
}

/// Pad press and release for a scripted button.
pub fn press(b: Button) -> [Input; 2] {
    [Input::Pressed(b), Input::Released(b)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_runs_in_steps() {
        let mut s = Script::parse("key l\nwait 100\nmark one # shot\npad RB\naxis RT 1.0\nquit\n").unwrap();
        let t = Instant::now();
        let first = s.due(t);
        assert!(matches!(first.as_slice(), [Step::Key(_)]));
        assert!(s.due(t).is_empty());
        let m = s.due(t + Duration::from_millis(150));
        assert!(matches!(m.as_slice(), [Step::Mark(n)] if n == "one"));
        let rest = s.due(t + Duration::from_secs(5));
        assert_eq!(rest.len(), 3);
        assert!(s.finished());
        assert!(Script::parse("frobnicate").is_err());
    }
}
