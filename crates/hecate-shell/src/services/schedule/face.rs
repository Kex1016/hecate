//! What other panels read without starting the service: the bar's next alarm, how much room
//! the ringing window takes, and the day a reminder's "open" asks the quick panel to show.

use std::sync::{Mutex, OnceLock};

use iced::Subscription;
use tokio::sync::watch;

use crate::panels::widgets::time::Ms;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Face {
    /// The next alarm to ring: when, and its label.
    pub next: Option<(Ms, String)>,
    /// The height the ringing window takes under the bar, its gap included; 0 when none shows.
    pub ringing: u32,
    /// The quick panel is open: it shows a ringing alarm itself, where the window would be.
    pub panel: bool,
    /// A fullscreen window is on the screen in use: it covers the quick panel, not the window.
    pub fullscreen: bool,
}

impl Face {
    /// Whether the ringing window leaves its place to the quick panel.
    pub fn in_the_panel(&self) -> bool {
        self.panel && !self.fullscreen
    }

    /// The height the ringing window takes right now.
    pub fn height(&self) -> u32 {
        if self.in_the_panel() { 0 } else { self.ringing }
    }
}

fn channel() -> &'static watch::Sender<Face> {
    static F: OnceLock<watch::Sender<Face>> = OnceLock::new();
    F.get_or_init(|| watch::Sender::new(Face::default()))
}

pub(super) fn publish(change: impl FnOnce(&mut Face)) {
    channel().send_if_modified(|face| {
        let mut next = face.clone();
        change(&mut next);
        let differs = *face != next;
        *face = next;
        differs
    });
}

pub(crate) fn quick_panel(open: bool) {
    publish(|f| f.panel = open);
}

pub fn face() -> Face {
    channel().borrow().clone()
}

/// How far down the other things at the top right have to start while an alarm rings.
pub fn ringing_height() -> u32 {
    channel().borrow().height()
}

/// Every [`Face`] from now on, the current one first. It starts nothing.
pub fn watch() -> Subscription<Face> {
    Subscription::run_with("schedule-face", |_| {
        futures::stream::unfold((channel().subscribe(), true), |(mut rx, first)| async move {
            if !first {
                rx.changed().await.ok()?;
            }
            let face = rx.borrow_and_update().clone();
            Some((face, (rx, false)))
        })
    })
}

fn asked() -> &'static Mutex<Option<Ms>> {
    static DAY: Mutex<Option<Ms>> = Mutex::new(None);
    &DAY
}

pub(crate) fn ask_for_day(at: Ms) {
    *asked().lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
}

/// The day the quick panel should open its calendar on, once.
pub fn take_asked_day() -> Option<Ms> {
    asked().lock().unwrap_or_else(|e| e.into_inner()).take()
}
