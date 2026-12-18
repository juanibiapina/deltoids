//! A closure on a worker thread, so the screen keeps drawing.

use std::sync::mpsc::{self, Receiver, TryRecvError};

/// What the work gave: on success, a warning to show when it has one,
/// or else why it failed.
pub(super) type Outcome = Result<Option<String>, String>;

/// Work that runs on a worker thread, and its result once it comes.
pub(super) struct Job {
    receiver: Receiver<Outcome>,
}

impl Job {
    /// Run `work` on a new worker thread.
    pub(super) fn start(work: impl FnOnce() -> Outcome + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        Self { receiver }
    }

    /// The result, once the work ended. `None` while it runs. A worker
    /// that stopped with no result gives an error.
    pub(super) fn poll(&self) -> Option<Outcome> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("The action stopped with no result".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests;
