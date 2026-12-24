//! Worker threads talk to the UI through one channel: listings, the watcher, tasks, previews,
//! searches and the Wayland thread all call [`send`], and [`subscription`] hands the events to
//! `update`.
//!
//! Messages in iced are cloned rarely but must be `Clone`; what can't be cloned (a batch of
//! rows, a conflict's reply) travels in a [`Take`], which the UI empties once.

use std::sync::{Arc, Mutex, OnceLock};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use haiiro_iced::iced::Subscription;

use super::Event;

struct Bus {
    tx: UnboundedSender<Event>,
    rx: Mutex<Option<UnboundedReceiver<Event>>>,
}

fn bus() -> &'static Bus {
    static BUS: OnceLock<Bus> = OnceLock::new();
    BUS.get_or_init(|| {
        let (tx, rx) = unbounded();
        Bus {
            tx,
            rx: Mutex::new(Some(rx)),
        }
    })
}

/// Sends an event to the UI, from any thread.
pub fn send(ev: Event) {
    let _ = bus().tx.unbounded_send(ev);
}

pub(super) fn stream() -> UnboundedReceiver<Event> {
    bus().rx.lock().unwrap().take().unwrap_or_else(|| unbounded().1)
}

/// Every event sent with [`send`].
pub fn subscription() -> Subscription<Event> {
    Subscription::run(stream)
}

/// A value that moves out of a cloneable message once.
pub struct Take<T>(Arc<Mutex<Option<T>>>);

impl<T> Take<T> {
    pub fn new(v: T) -> Self {
        Take(Arc::new(Mutex::new(Some(v))))
    }

    pub fn take(&self) -> Option<T> {
        self.0.lock().unwrap().take()
    }
}

impl<T> Clone for Take<T> {
    fn clone(&self) -> Self {
        Take(self.0.clone())
    }
}

impl<T> std::fmt::Debug for Take<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Take(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_gives_its_value_once_across_clones() {
        let t = Take::new(5);
        let u = t.clone();
        assert_eq!(u.take(), Some(5));
        assert_eq!(t.take(), None);
    }
}
