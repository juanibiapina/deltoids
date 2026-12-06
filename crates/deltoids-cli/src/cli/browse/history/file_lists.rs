//! The file lists of commits, read on a worker thread, so the branches
//! section never waits for `but`.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};

use super::tree::FileLists;

/// The commits asked for, and the lists that one read gave.
type Arrival = (Vec<String>, FileLists);

pub(super) struct Loader {
    sender: Sender<Arrival>,
    receiver: Receiver<Arrival>,
    /// The commits asked for whose lists have not come yet.
    waiting: HashSet<String>,
}

impl Default for Loader {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            waiting: HashSet::new(),
        }
    }
}

impl Loader {
    /// When `lists` lacks the list of a commit of `ids` that no thread
    /// reads yet, start one thread that runs `read`. It gives the lists
    /// of every commit at once. A commit that the read lacks, or a read
    /// that fails, gives an empty list.
    pub(super) fn load<'a>(
        &mut self,
        read: impl FnOnce() -> Result<FileLists, String> + Send + 'static,
        ids: impl Iterator<Item = &'a str>,
        lists: &FileLists,
    ) {
        let ids: Vec<String> = ids
            .filter(|id| !lists.contains_key(*id) && !self.waiting.contains(*id))
            .map(str::to_string)
            .collect();
        if ids.is_empty() {
            return;
        }
        self.waiting.extend(ids.iter().cloned());
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send((ids, read().unwrap_or_default()));
        });
    }

    /// Move the lists that came into `lists`. Returns whether any came.
    pub(super) fn collect(&mut self, lists: &mut FileLists) -> bool {
        let mut came = false;
        while let Ok((ids, read)) = self.receiver.try_recv() {
            for id in &ids {
                self.waiting.remove(id);
                lists.entry(id.clone()).or_default();
            }
            lists.extend(read);
            came = true;
        }
        came
    }

    /// Whether a list asked for has not come yet.
    pub(super) fn pending(&self) -> bool {
        !self.waiting.is_empty()
    }
}
