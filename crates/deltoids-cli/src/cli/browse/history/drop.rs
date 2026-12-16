//! The drop popup: confirms dropping a commit, or one file's changes
//! from a commit, in a GitButler workspace.
//!
//! `d` on a commit opens it over the main view, and so does `d` on a
//! file in a commit's review. `Enter` drops the commit and its changes
//! through [`Vcs::drop_commit`], or the file's changes through
//! [`Vcs::drop_file`], and `Esc` cancels. A failed drop keeps the popup
//! open and shows the error until the next key.

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::confirm::{ConfirmKey, ConfirmPopup};
use super::super::vcs::Vcs;

const NOTE: &str = "Drops the commit and its changes. but undo brings it back.";
const FILE_NOTE: &str = "Drops the file's changes from the commit. but undo brings them back.";

pub(super) struct DropPopup {
    /// The commit selected when `d` was pressed.
    commit: git::Commit,
    /// The file to drop from the commit, or `None` for the whole commit.
    path: Option<String>,
    popup: ConfirmPopup,
}

/// What a key did to the popup.
pub(super) enum DropKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `dropped` when the commit or the file was dropped.
    Close { dropped: bool },
}

impl DropPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        Self {
            commit: commit.clone(),
            path: None,
            popup: ConfirmPopup::new(format!("Drop {}", commit.short_id), "drop")
                .intro(commit.summary.clone())
                .note(NOTE),
        }
    }

    /// The popup that drops `path`'s changes from `commit`.
    pub(super) fn file(commit: &git::Commit, path: &str) -> Self {
        Self {
            commit: commit.clone(),
            path: Some(path.to_string()),
            popup: ConfirmPopup::new(format!("Drop file from {}", commit.short_id), "drop")
                .intro(path)
                .muted(commit.summary.clone())
                .note(FILE_NOTE),
        }
    }

    pub(super) fn drops_file(&self) -> bool {
        self.path.is_some()
    }

    fn run(&self, vcs: &Vcs) -> Result<(), String> {
        match &self.path {
            Some(path) => vcs.drop_file(&self.commit.id, path),
            None => vcs.drop_commit(&self.commit.id),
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
