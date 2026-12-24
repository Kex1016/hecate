//! The two sounds reminders and alarms make, through the shell's player
//! ([`crate::services::sounds`]).

use crate::config::Config;
use crate::services::sounds::{self, Playing};

/// What the settings offer.
pub const SOUNDS: [&str; 2] = ["bell", "chime"];

fn theme_name(name: &str) -> &'static str {
    match name {
        // the theme's own "bell" is too short to wake anyone, and it has no "chime"
        "chime" => "complete",
        _ => "alarm-clock-elapsed",
    }
}

/// Plays `name` once.
pub fn play(name: &str, config: &Config) {
    sounds::play(theme_name(name), config);
}

/// [`play`], stopped at once when the answer is dropped.
#[must_use = "dropping it stops the sound"]
pub fn start(name: &str, config: &Config) -> Option<Playing> {
    sounds::start(theme_name(name), config)
}
