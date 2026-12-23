//! Alarms and calendar reminders on one scheduler that sleeps until the next. Empty until it is built: nothing runs.

use crate::config::schema::section;

section! {
    /// Reminders and alarms (`schedule`).
    pub struct Config {}
}
