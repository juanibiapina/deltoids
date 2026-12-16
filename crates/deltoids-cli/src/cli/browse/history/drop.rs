//! The drop popup: confirms dropping a commit, one file's changes from
//! a commit, or a branch, in a GitButler workspace.
//!
//! `d` on a commit opens it over the main view, and so do `d` on a
//! file in a commit's review and `d` on a branch. `Enter` drops the
//! commit and its changes through [`Vcs::drop_commit`], the file's
//! changes through [`Vcs::drop_file`], or deletes the branch and its
//! commits through [`Vcs::delete_branch`], and `Esc` cancels. A failed
//! drop keeps the popup open and shows the error until the next key.

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::confirm::{ConfirmKey, ConfirmPopup};
use super::super::vcs::{Branch, Vcs};

const NOTE: &str = "Drops the commit and its changes. but undo brings it back.";
const FILE_NOTE: &str = "Drops the file's changes from the commit. but undo brings them back.";
const BRANCH_NOTE: &str = "Deletes the branch and its commits. but undo brings it back.";

pub(super) struct DropPopup {
    target: Target,
    popup: ConfirmPopup,
}

/// What `Enter` drops, selected when `d` was pressed.
enum Target {
    /// A whole commit, by full id.
    Commit(String),
    /// One file's changes from a commit (full id).
    File { commit: String, path: String },
    /// A branch and its commits, by name.
    Branch(String),
}

/// What a key did to the popup.
pub(super) enum DropKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `dropped` when the commit, the file or the branch was
    /// dropped.
    Close { dropped: bool },
}

impl DropPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        Self {
            target: Target::Commit(commit.id.clone()),
            popup: ConfirmPopup::new(format!("Drop {}", commit.short_id), "drop")
                .intro(commit.summary.clone())
                .note(NOTE),
        }
    }

    /// The popup that drops `path`'s changes from `commit`.
    pub(super) fn file(commit: &git::Commit, path: &str) -> Self {
        Self {
            target: Target::File {
                commit: commit.id.clone(),
                path: path.to_string(),
            },
            popup: ConfirmPopup::new(format!("Drop file from {}", commit.short_id), "drop")
                .intro(path)
                .muted(commit.summary.clone())
                .note(FILE_NOTE),
        }
    }

    /// The popup that deletes `branch` and its commits.
    pub(super) fn branch(branch: &Branch) -> Self {
        let mut popup = ConfirmPopup::new(format!("Delete branch {}", branch.name), "delete")
            .intro(branch.name.clone());
        if !branch.summary.is_empty() {
            popup = popup.muted(branch.summary.clone());
        }
        Self {
            target: Target::Branch(branch.name.clone()),
            popup: popup.note(BRANCH_NOTE),
        }
    }

    pub(super) fn drops_file(&self) -> bool {
        matches!(self.target, Target::File { .. })
    }

    fn run(&self, vcs: &Vcs) -> Result<(), String> {
        match &self.target {
            Target::Commit(commit) => vcs.drop_commit(commit),
            Target::File { commit, path } => vcs.drop_file(commit, path),
            Target::Branch(name) => vcs.delete_branch(name),
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> DropKey {
        match self.popup.handle_key(key.code) {
            ConfirmKey::Stay => DropKey::Stay,
            ConfirmKey::Close => DropKey::Close { dropped: false },
            ConfirmKey::Choose(_) => match self.run(vcs) {
                Ok(()) => DropKey::Close { dropped: true },
                Err(err) => {
                    self.popup.fail(err);
                    DropKey::Stay
                }
            },
        }
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.popup.draw(frame, area, theme);
    }
}
