//! An answer that comes later, for async code and for plain threads.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::Error;
use crate::proto::{Request, Sender};

/// The answer to a request: a future, or [`wait`](Reply::wait) for it on a thread that may
/// block. Dropping it takes the request back, also when it is already being worked on.
#[must_use = "dropping the reply cancels the request"]
pub struct Reply<T> {
    slot: Arc<Slot<T>>,
    cancel: Arc<Cancel>,
}

struct Slot<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

struct State<T> {
    result: Option<Result<T, Error>>,
    waker: Option<Waker>,
}

/// The other end of a [`Reply`]. Dropped without an answer, it answers that the engine is gone.
pub(crate) struct Answerer<T>(Option<Arc<Slot<T>>>);

pub(crate) fn reply<T>() -> (Answerer<T>, Reply<T>) {
    let slot = Arc::new(Slot {
        state: Mutex::new(State {
            result: None,
            waker: None,
        }),
        ready: Condvar::new(),
    });
    (
        Answerer(Some(slot.clone())),
        Reply {
            slot,
            cancel: Arc::default(),
        },
    )
}

impl<T> Reply<T> {
    /// Waits on this thread. Not for a thread that draws.
    pub fn wait(self) -> Result<T, Error> {
        let mut state = lock(&self.slot.state);
        loop {
            if let Some(result) = state.result.take() {
                return result;
            }
            state = self
                .slot
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn cancel_handle(&self) -> Arc<Cancel> {
        self.cancel.clone()
    }
}

impl<T> Future for Reply<T> {
    type Output = Result<T, Error>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = lock(&self.slot.state);
        match state.result.take() {
            Some(result) => Poll::Ready(result),
            None => {
                state.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl<T> Answerer<T> {
    pub fn answer(mut self, result: Result<T, Error>) {
        self.set(result);
    }

    fn set(&mut self, result: Result<T, Error>) {
        if let Some(slot) = self.0.take() {
            let waker = {
                let mut state = lock(&slot.state);
                state.result = Some(result);
                state.waker.take()
            };
            slot.ready.notify_all();
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }
}

impl<T> Drop for Answerer<T> {
    fn drop(&mut self) {
        self.set(Err(Error::Closed));
    }
}

/// How long the helper may go on with a request nobody wants. PDFium looks up from its work after
/// every hundred objects, which a heavy page can stretch to seconds, and never while it parses.
/// A new helper is quicker than waiting for that.
const GRACE: Duration = Duration::from_millis(250);

/// Takes a request back: from the queue, or out of the helper's hands.
#[derive(Default)]
pub(crate) struct Cancel(Mutex<CancelState>);

#[derive(Default)]
struct CancelState {
    cancelled: Option<Instant>,
    working: Option<(Arc<Sender>, u32)>,
}

impl Cancel {
    pub fn cancel(&self) {
        let mut state = lock(&self.0);
        state.cancelled.get_or_insert_with(Instant::now);
        if let Some((sender, id)) = state.working.take() {
            // a helper that is gone or deaf is dealt with by whoever waits for its answer
            let _ = sender.send(id, &Request::Cancel, None, Duration::ZERO);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        lock(&self.0).cancelled.is_some()
    }

    /// When whoever waits for the helper should stop waiting, if it is cancelled.
    pub fn deadline(&self) -> Option<Instant> {
        lock(&self.0).cancelled.map(|at| at + GRACE)
    }

    /// The helper starts on the request. False if nobody wants it any more.
    pub fn start(&self, sender: Arc<Sender>, id: u32) -> bool {
        let mut state = lock(&self.0);
        if state.cancelled.is_none() {
            state.working = Some((sender, id));
        }
        state.cancelled.is_none()
    }

    pub fn finish(&self) {
        lock(&self.0).working = None;
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_reach_a_waiting_thread() {
        let (answerer, reply) = reply::<u32>();
        let thread = std::thread::spawn(move || reply.wait());
        answerer.answer(Ok(7));
        assert_eq!(thread.join().unwrap(), Ok(7));
    }

    #[test]
    fn an_answer_that_never_comes_is_an_error() {
        let (answerer, reply) = reply::<u32>();
        drop(answerer);
        assert_eq!(reply.wait(), Err(Error::Closed));
    }

    #[test]
    fn dropping_the_reply_cancels() {
        let (_answerer, reply) = reply::<u32>();
        let cancel = reply.cancel_handle();
        assert!(!cancel.is_cancelled());
        drop(reply);
        assert!(cancel.is_cancelled());
    }
}
