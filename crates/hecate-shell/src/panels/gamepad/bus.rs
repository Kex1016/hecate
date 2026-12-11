//! A static in-process channel, so the shell button (G7) and the pad service (G1) can reach the
//! home and the square menu without a round trip through the shell's socket. Posting is
//! fire-and-forget and works from any thread; with no panel listening it is dropped.

use std::sync::OnceLock;

use futures::{SinkExt, Stream};
use tokio::sync::broadcast;

pub struct Bus<T>(OnceLock<broadcast::Sender<T>>);

impl<T: Clone + Send + 'static> Bus<T> {
    pub const fn new() -> Bus<T> {
        Bus(OnceLock::new())
    }

    fn tx(&self) -> &broadcast::Sender<T> {
        self.0.get_or_init(|| broadcast::channel(64).0)
    }

    pub fn post(&self, value: T) {
        let _ = self.tx().send(value);
    }

    /// Everything posted from now on, for tests.
    #[cfg(test)]
    pub fn subscribe(&self) -> broadcast::Receiver<T> {
        self.tx().subscribe()
    }

    /// Everything posted from now on. A listener that falls behind skips what it missed.
    pub fn stream(&'static self) -> impl Stream<Item = T> + use<T> {
        let mut rx = self.tx().subscribe();
        iced::stream::channel(16, async move |mut out| {
            loop {
                match rx.recv().await {
                    Ok(v) => {
                        if out.send(v).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}

impl<T: Clone + Send + 'static> Default for Bus<T> {
    fn default() -> Self {
        Bus::new()
    }
}
