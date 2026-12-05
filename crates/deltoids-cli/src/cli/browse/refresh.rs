//! The cheap check of the refresh timer: a state of the repository that
//! each tick compares with the state of the last tick.
//!
//! The file watcher reports edits of the working tree, so a check reads
//! only the refs while the watcher runs. A full status of the working tree
//! runs only while the watcher is down. The check runs no `but` command
//! and starts no reload. A watcher batch that it takes marks the mode
//! dirty, and the main loop reloads it later.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use deltoids::git;

/// The state that a tick compares with the last tick. Two equal states
/// mean that the check saw no change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ChangeState {
    /// The number of watcher batches that asked for a reload.
    watched: u64,
    /// The state of the repository of the mode, or `None` for a static
    /// source.
    repo: Option<u64>,
}

impl ChangeState {
    pub(super) fn new(watched: u64, repo: Option<u64>) -> Self {
        Self { watched, repo }
    }
}

/// The timer of `[tui] refresh_interval`. Each due tick compares the state
/// of the repository with the state of the last tick.
pub(super) struct RefreshTimer {
    every: Duration,
    next_at: Option<Instant>,
    last: Option<ChangeState>,
}

impl RefreshTimer {
    pub(super) fn new(every: Duration) -> Self {
        Self {
            every,
            next_at: None,
            last: None,
        }
    }

    /// When the interval since the last due tick has passed, read `state`
    /// and tell whether it differs from the last state. The first tick
    /// only records a baseline.
    pub(super) fn tick(&mut self, now: Instant, state: impl FnOnce() -> ChangeState) -> bool {
        if self.next_at.is_some_and(|at| now < at) {
            return false;
        }
        self.next_at = Some(now + self.every);
        let state = Some(state());
        let last = std::mem::replace(&mut self.last, state);
        last.is_some() && last != state
    }

    /// Keep `state` as the last state, so that the next tick compares with
    /// it.
    pub(super) fn record(&mut self, state: ChangeState) {
        self.last = Some(state);
    }
}

/// The state of `repo`: its refs, and with `scan_tree` also the status
/// letters, the size and the modified time of each changed path.
pub(super) fn repo_state(repo: &git::Repo, scan_tree: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    repo.refs_fingerprint().hash(&mut hasher);
    if scan_tree {
        hash_tree(repo, &mut hasher);
    }
    hasher.finish()
}

fn hash_tree(repo: &git::Repo, hasher: &mut DefaultHasher) {
    for file in repo.working_tree_status().unwrap_or_default() {
        file.path.hash(hasher);
        file.staged.map(|change| change as u8).hash(hasher);
        file.unstaged.map(|change| change as u8).hash(hasher);
        let stat = repo
            .workdir()
            .and_then(|workdir| std::fs::symlink_metadata(workdir.join(&file.path)).ok());
        stat.map(|stat| (stat.len(), stat.modified().ok()))
            .hash(hasher);
    }
}

#[cfg(test)]
mod tests {
    use deltoids::git::Repo;

    use super::*;
    use crate::test_git::TestRepo;

    fn repo_with_a_commit(dir: &std::path::Path) -> (TestRepo, Repo) {
        let test_repo = TestRepo::init(dir);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        test_repo.stage_all();
        test_repo.commit("first");
        let repo = Repo::discover_at(dir).unwrap();
        (test_repo, repo)
    }

    fn state(repo: u64) -> ChangeState {
        ChangeState::new(0, Some(repo))
    }

    #[test]
    fn a_due_tick_on_a_changed_state_asks_for_a_reload() {
        let start = Instant::now();
        let mut timer = RefreshTimer::new(Duration::from_secs(2));
        timer.tick(start, || state(1));
        assert!(timer.tick(start + Duration::from_secs(2), || state(2)));
    }

    #[test]
    fn the_first_tick_records_a_baseline_and_asks_for_no_reload() {
        let mut timer = RefreshTimer::new(Duration::from_secs(2));
        assert!(!timer.tick(Instant::now(), || state(1)));
    }

    #[test]
    fn a_tick_before_the_interval_ends_reads_no_state() {
        let start = Instant::now();
        let mut timer = RefreshTimer::new(Duration::from_secs(2));
        timer.tick(start, || state(1));
        let mut reads = 0;
        let changed = timer.tick(start + Duration::from_millis(1999), || {
            reads += 1;
            state(2)
        });
        assert_eq!((changed, reads), (false, 0));
    }

    #[test]
    fn two_checks_of_an_unchanged_repo_give_the_same_state() {
        let dir = tempfile::tempdir().unwrap();
        let (_test_repo, repo) = repo_with_a_commit(dir.path());
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        for scan_tree in [false, true] {
            let first = repo_state(&repo, scan_tree);
            assert_eq!(repo_state(&repo, scan_tree), first, "scan: {scan_tree}");
        }
    }

    #[test]
    fn a_moved_ref_changes_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let (test_repo, repo) = repo_with_a_commit(dir.path());
        let before = repo_state(&repo, false);
        test_repo.commit("second");
        assert_ne!(repo_state(&repo, false), before, "a new commit");
        let before = repo_state(&repo, false);
        test_repo.git(&["update-ref", "refs/heads/lane", "HEAD~1"]);
        assert_ne!(repo_state(&repo, false), before, "a new lane");
    }

    #[test]
    fn with_the_tree_scanned_an_edit_of_a_tracked_file_changes_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let (_test_repo, repo) = repo_with_a_commit(dir.path());
        let before = repo_state(&repo, true);
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        assert_ne!(repo_state(&repo, true), before);
    }

    #[test]
    fn with_the_tree_scanned_a_second_edit_of_a_changed_file_changes_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let (_test_repo, repo) = repo_with_a_commit(dir.path());
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        let before = repo_state(&repo, true);
        std::fs::write(dir.path().join("a.txt"), "two\nthree\n").unwrap();
        assert_ne!(repo_state(&repo, true), before);
    }

    #[test]
    fn with_the_tree_scanned_a_new_untracked_file_changes_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let (_test_repo, repo) = repo_with_a_commit(dir.path());
        let before = repo_state(&repo, true);
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        assert_ne!(repo_state(&repo, true), before);
    }

    #[test]
    fn without_the_scan_the_state_leaves_out_the_working_tree() {
        let dir = tempfile::tempdir().unwrap();
        let (_test_repo, repo) = repo_with_a_commit(dir.path());
        let before = repo_state(&repo, false);
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        assert_eq!(repo_state(&repo, false), before);
    }
}
