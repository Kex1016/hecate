//! The names touchpad gestures go by in `gesture_binds`: `"swipe:4:up"`, `"pinch:3:in"`.

use std::str::FromStr;

use super::action::Direction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pinch {
    /// The fingers come together.
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Swipe(u32, Direction),
    Pinch(u32, Pinch),
}

impl FromStr for Gesture {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let mut parts = s.split(':');
        let (Some(kind), Some(fingers), Some(way), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err("expected swipe:<fingers>:<direction> or pinch:<fingers>:<in|out>".into());
        };
        let fingers: u32 = fingers
            .parse()
            .map_err(|_| format!("{fingers:?} is not a number of fingers"))?;
        match kind {
            // Two fingers scroll.
            "swipe" if !(3..=5).contains(&fingers) => Err("a swipe has 3 to 5 fingers".into()),
            "pinch" if !(2..=5).contains(&fingers) => Err("a pinch has 2 to 5 fingers".into()),
            "swipe" => {
                let direction = match way {
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => return Err(format!("{way:?} is not left, right, up or down")),
                };
                Ok(Gesture::Swipe(fingers, direction))
            }
            "pinch" => match way {
                "in" => Ok(Gesture::Pinch(fingers, Pinch::In)),
                "out" => Ok(Gesture::Pinch(fingers, Pinch::Out)),
                _ => Err(format!("{way:?} is not in or out")),
            },
            _ => Err(format!("{kind:?} is not swipe or pinch")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!("swipe:4:up".parse(), Ok(Gesture::Swipe(4, Direction::Up)));
        assert_eq!("pinch:2:out".parse(), Ok(Gesture::Pinch(2, Pinch::Out)));
        for bad in [
            "swipe",
            "swipe:4",
            "swipe:2:up",
            "swipe:four:up",
            "swipe:4:in",
            "pinch:3:up",
            "pinch:9:in",
            "hold:3:in",
            "swipe:4:up:up",
        ] {
            assert!(bad.parse::<Gesture>().is_err(), "{bad}");
        }
    }
}
