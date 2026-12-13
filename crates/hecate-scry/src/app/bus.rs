//! What threads send the window: one channel, read by one subscription.

use std::sync::{Mutex, OnceLock};

use haiiro_iced::iced::Subscription;
use haiiro_iced::iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

use super::Event;

type Rx = UnboundedReceiver<Event>;
type Slot = Mutex<(Option<UnboundedSender<Event>>, Option<Rx>)>;

fn slot() -> &'static Slot {
    static S: OnceLock<Slot> = OnceLock::new();
    S.get_or_init(|| {
        let (tx, rx) = unbounded();
        Mutex::new((Some(tx), Some(rx)))
    })
}

/// A sender for workers.
#[derive(Clone)]
pub struct Bus(UnboundedSender<Event>);

impl Bus {
    pub fn get() -> Bus {
        Bus(slot().lock().unwrap().0.clone().expect("the bus sender"))
    }

    pub fn send(&self, e: Event) {
        let _ = self.0.unbounded_send(e);
    }
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bus")
    }
}

/// Everything sent on the bus. Subscribed to once, from the app.
pub fn subscription() -> Subscription<Event> {
    Subscription::run(|| {
        use haiiro_iced::iced::futures::StreamExt;
        let rx = slot().lock().unwrap().1.take();
        haiiro_iced::iced::futures::stream::iter(rx).flatten()
    })
}
