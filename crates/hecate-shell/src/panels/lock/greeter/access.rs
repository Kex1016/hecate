//! The login screen's accessibility list, bottom left: what somebody needs to be able to log in
//! at all. hecate-greetd keeps it and carries it out ([`super::link::Up::Access`]); this is the
//! list on the screen.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    #[default]
    Normal,
    Large,
    Larger,
}

/// hecate's `accessibility.color_filter.kind`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    #[default]
    None,
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Grey,
    Inverted,
}

/// What is on. hecate-greetd's `Access`, field for field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub zoom: bool,
    pub text_size: TextSize,
    pub stronger_contrast: bool,
    pub reduced_motion: bool,
    pub sticky_keys: bool,
    pub slow_keys: bool,
    pub mouse_keys: bool,
    pub color_filter: Filter,
}

/// A line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    Zoom,
    Text,
    Contrast,
    Motion,
    Sticky,
    Slow,
    Mouse,
    Colour,
}

impl Row {
    pub const ALL: [Row; 8] = [
        Row::Zoom,
        Row::Text,
        Row::Contrast,
        Row::Motion,
        Row::Sticky,
        Row::Slow,
        Row::Mouse,
        Row::Colour,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Row::Zoom => "screen zoom",
            Row::Text => "larger text",
            Row::Contrast => "stronger contrast",
            Row::Motion => "reduced motion",
            Row::Sticky => "sticky keys",
            Row::Slow => "slow keys",
            Row::Mouse => "mouse keys",
            Row::Colour => "colour filter",
        }
    }

    /// A line is drawn over it.
    pub fn starts_group(self) -> bool {
        matches!(self, Row::Sticky | Row::Colour)
    }
}

/// `all` one step on (or back) from `now`, around the end.
fn step<T: Copy + PartialEq>(all: &[T], now: T, by: isize) -> T {
    let at = all.iter().position(|v| *v == now).unwrap_or(0) as isize;
    all[(at + by).rem_euclid(all.len() as isize) as usize]
}

impl Access {
    /// One step of `row`: a switch flips either way.
    pub fn change(&mut self, row: Row, by: isize) {
        match row {
            Row::Zoom => self.zoom = !self.zoom,
            Row::Text => {
                self.text_size = step(
                    &[TextSize::Normal, TextSize::Large, TextSize::Larger],
                    self.text_size,
                    by,
                );
            }
            Row::Contrast => self.stronger_contrast = !self.stronger_contrast,
            Row::Motion => self.reduced_motion = !self.reduced_motion,
            Row::Sticky => self.sticky_keys = !self.sticky_keys,
            Row::Slow => self.slow_keys = !self.slow_keys,
            Row::Mouse => self.mouse_keys = !self.mouse_keys,
            Row::Colour => {
                self.color_filter = step(
                    &[
                        Filter::None,
                        Filter::Protanopia,
                        Filter::Deuteranopia,
                        Filter::Tritanopia,
                        Filter::Grey,
                        Filter::Inverted,
                    ],
                    self.color_filter,
                    by,
                );
            }
        }
    }

    /// Whether `row` is on, and in what words.
    pub fn state(&self, row: Row) -> (bool, &'static str) {
        let switch = |on: bool| (on, if on { "on" } else { "off" });
        match row {
            Row::Zoom => switch(self.zoom),
            Row::Text => match self.text_size {
                TextSize::Normal => (false, "off"),
                TextSize::Large => (true, "large"),
                TextSize::Larger => (true, "larger"),
            },
            Row::Contrast => switch(self.stronger_contrast),
            Row::Motion => switch(self.reduced_motion),
            Row::Sticky => switch(self.sticky_keys),
            Row::Slow => switch(self.slow_keys),
            Row::Mouse => switch(self.mouse_keys),
            Row::Colour => match self.color_filter {
                Filter::None => (false, "none"),
                Filter::Protanopia => (true, "protanopia"),
                Filter::Deuteranopia => (true, "deuteranopia"),
                Filter::Tritanopia => (true, "tritanopia"),
                Filter::Grey => (true, "grey"),
                Filter::Inverted => (true, "inverted"),
            },
        }
    }
}

/// The list as it is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct List {
    pub now: Access,
    /// Tab is on the button.
    pub button: bool,
    /// The selected line, while the window is open.
    pub open: Option<usize>,
}

impl List {
    pub fn go(&mut self, by: isize) {
        if let Some(at) = &mut self.open {
            *at = (*at as isize + by).clamp(0, Row::ALL.len() as isize - 1) as usize;
        }
    }

    /// Change the selected line. Returns what to ask for.
    pub fn change(&mut self, by: isize) -> Option<Access> {
        let row = *Row::ALL.get(self.open?)?;
        self.now.change(row, by);
        Some(self.now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_changes_its_own_setting_and_comes_back() {
        for (i, row) in Row::ALL.into_iter().enumerate() {
            let mut list = List {
                open: Some(i),
                ..List::default()
            };
            assert!(!list.now.state(row).0);
            assert_eq!(list.change(1), Some(list.now));
            assert!(list.now.state(row).0, "{row:?}");
            for other in Row::ALL.into_iter().filter(|r| *r != row) {
                assert!(!list.now.state(other).0, "{row:?} changed {other:?}");
            }
            list.change(-1);
            assert_eq!(list.now, Access::default(), "{row:?}");
        }
        assert_eq!(List::default().change(1), None, "closed");
    }

    #[test]
    fn the_selection_stops_at_the_ends() {
        let mut list = List {
            open: Some(0),
            ..List::default()
        };
        list.go(-1);
        assert_eq!(list.open, Some(0));
        list.go(100);
        assert_eq!(list.open, Some(Row::ALL.len() - 1));
    }
}
