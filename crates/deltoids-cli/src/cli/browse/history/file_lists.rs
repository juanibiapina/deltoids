//! The file lists of commits, read on a worker thread, so the branches
//! section never waits for git.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use deltoids::git;

use super::tree::FileLists;

/// A commit's git ID and the paths it changes.
type Arrival = (String, Vec<String>);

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
    /// Read the file list of each commit of `ids` that `lists` lacks and
    /// no thread reads yet. One new thread reads them all, in the
    /// repository at `repo_dir`. A list that fails to read comes empty.
    pub(super) fn load<'a>(
        &mut self,
        repo_dir: PathBuf,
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
        std::thread::spawn(move || read_lists(&repo_dir, ids, &sender));
    }

    /// Move the lists that came into `lists`. Returns whether any came.
    pub(super) fn collect(&mut self, lists: &mut FileLists) -> bool {
        let mut came = false;
        while let Ok((id, files)) = self.receiver.try_recv() {
            self.waiting.remove(&id);
            lists.insert(id, files);
            came = true;
        }
        came
    }

    /// Whether a list asked for has not come yet.
    pub(super) fn pending(&self) -> bool {
        !self.waiting.is_empty()
    }
}

/// Send the file list of each commit of `ids`, read in the repository at
/// `repo_dir`, until nobody listens.
fn read_lists(repo_dir: &Path, ids: Vec<String>, sender: &Sender<Arrival>) {
    let repo = git::Repo::discover_at(repo_dir);
    for id in ids {
        let files = repo.as_ref().and_then(|repo| repo.commit_files(&id).ok());
        if sender.send((id, files.unwrap_or_default())).is_err() {
            return;
        }
    }
}
