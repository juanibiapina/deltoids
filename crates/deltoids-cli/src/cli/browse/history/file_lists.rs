//! The file lists of commits, read on a worker thread, so the branches
//! section never waits for `but`.

use std::sync::mpsc::{self, Receiver, Sender};

use super::tree::FileLists;

/// A read of the lists of every commit, to run on a worker thread.
type Read = Box<dyn FnOnce() -> Result<FileLists, String> + Send>;

/// The lists that one read gave, or `None` when it failed.
type Arrival = Option<FileLists>;

pub(super) struct Loader {
    sender: Sender<Arrival>,
    receiver: Receiver<Arrival>,
    /// Whether a read runs.
    running: bool,
    /// The read to start when the running one comes.
    next: Option<Read>,
}

impl Default for Loader {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            running: false,
            next: None,
        }
    }
}

impl Loader {
    /// Start `read` on a thread. It gives the lists of every commit at
    /// once. While a read runs, `read` waits for it, in place of any read
    /// that waits already, so one read runs at a time.
    pub(super) fn load(
        &mut self,
        read: impl FnOnce() -> Result<FileLists, String> + Send + 'static,
    ) {
        if self.running {
            self.next = Some(Box::new(read));
            return;
        }
        self.start(Box::new(read));
    }

    /// Put the lists of the read that came in place of `lists`, and start
    /// the read that waits. A read that fails keeps `lists`, and the next
    /// `load` reads again. Returns whether `lists` changed.
    pub(super) fn collect(&mut self, lists: &mut FileLists) -> bool {
        let mut came = false;
        while let Ok(read) = self.receiver.try_recv() {
            self.running = false;
            if let Some(read) = read {
                *lists = read;
                came = true;
            }
        }
        if !self.running
            && let Some(next) = self.next.take()
        {
            self.start(next);
        }
        came
    }

    /// Whether a read runs or waits.
    pub(super) fn pending(&self) -> bool {
        self.running || self.next.is_some()
    }

    fn start(&mut self, read: Read) {
        self.running = true;
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send(read().ok());
        });
    }
}
