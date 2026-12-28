//! The drop popup: confirms a write on a commit, on one file of a
//! commit, or on a branch, in a GitButler workspace.
//!
//! `d` on a commit or a branch opens it over the main view, and so does
//! `d` on a file in a commit's review. A failed run keeps the popup open
//! and shows the error until the next key. A run that left conflicts
//! turns the popup into a notice about them.

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::confirm::{Choice, ConfirmKey, ConfirmPopup};
use super::super::vcs::{Branch, Vcs};

const UNDO: &str = "Run but undo before you edit files to bring it back.";
const FILE_NOTE: &str = "Drops the file's changes from the commit. but undo brings them back.";
const BRANCH_NOTE: &str = "Deletes the branch and its commits. but undo brings it back.";

pub(super) struct DropPopup {
    /// What each row runs, in the order of the rows. A popup without
    /// rows runs the first on `Enter`.
    runs: Vec<Run>,
    /// The applied lane as `d` saw it, which a run checks first: a lane
    /// runs by name, and can hold other commits by then. A commit runs by
    /// its id, and `but` refuses an id that is gone.
    lane: Option<Lane>,
    popup: ConfirmPopup,
}

/// An applied lane, by name.
struct Lane {
    name: String,
    /// The full id of its newest commit, or `None` with no commit.
    tip: Option<String>,
}

/// What a row runs, selected when `d` was pressed.
enum Run {
    /// Drop a whole commit, by full id.
    DropCommit(String),
    /// Drop one file's changes from a commit (full id).
    DropFile { commit: String, path: String },
    /// Delete a branch and its commits, by name.
    DeleteBranch(String),
    /// Uncommit a commit, by full id, or a lane, by name, and keep
    /// its changes.
    Uncommit(String),
    /// Take a lane and its stack out of the workspace, by name.
    Unapply(String),
}

/// What a key did to the popup.
pub(super) enum DropKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `dropped` when a row ran.
    Close { dropped: bool },
    /// A row ran and left conflicts. The popup stays open and shows the
    /// warning until `Enter` or `Esc` closes it.
    Warned,
}

impl DropPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        Self {
            runs: vec![
                Run::DropCommit(commit.id.clone()),
                Run::Uncommit(commit.id.clone()),
            ],
            lane: None,
            popup: ConfirmPopup::new(format!("Drop {}", commit.short_id), "choose")
                .intro(commit.summary.clone())
                .choices(vec![
                    choice("Drop", "Drops the commit and its changes."),
                    choice(
                        "Uncommit",
                        "Moves the changes of the commit to the uncommitted changes.",
                    ),
                ])
                .note(UNDO),
        }
    }

    /// The popup that drops `path`'s changes from `commit`.
    pub(super) fn file(commit: &git::Commit, path: &str) -> Self {
        Self {
            runs: vec![Run::DropFile {
                commit: commit.id.clone(),
                path: path.to_string(),
            }],
            lane: None,
            popup: ConfirmPopup::new(format!("Drop file from {}", commit.short_id), "drop")
                .intro(path)
                .muted(commit.summary.clone())
                .note(FILE_NOTE),
        }
    }

    /// The popup that deletes `branch` and its commits. On an applied
    /// lane it can also uncommit or unapply the lane.
    pub(super) fn branch(branch: &Branch) -> Self {
        let applied = branch.id.is_some();
        let verb = if applied { "choose" } else { "delete" };
        let mut popup = ConfirmPopup::new(format!("Delete branch {}", branch.name), verb)
            .intro(branch.name.clone());
        if !branch.summary.is_empty() {
            popup = popup.muted(branch.summary.clone());
        }
        let name = branch.name.clone();
        if !applied {
            return Self {
                runs: vec![Run::DeleteBranch(name)],
                lane: None,
                popup: popup.note(BRANCH_NOTE),
            };
        }
        Self {
            runs: vec![
                Run::DeleteBranch(name.clone()),
                Run::Uncommit(name.clone()),
                Run::Unapply(name.clone()),
            ],
            lane: Some(Lane {
                name,
                tip: branch.commits.first().map(|tip| tip.commit.id.clone()),
            }),
            popup: popup
                .choices(vec![
                    choice("Delete", "Deletes the branch and its commits."),
                    choice(
                        "Uncommit",
                        "Deletes the branch and keeps its changes as uncommitted changes.",
                    ),
                    choice(
                        "Unapply",
                        "Takes the branch and its stack out of the workspace. but apply brings it back.",
                    ),
                ])
                .note(UNDO),
        }
    }

    pub(super) fn drops_file(&self) -> bool {
        matches!(self.runs.first(), Some(Run::DropFile { .. }))
    }

    /// Run the row at `index`. A run that left conflicts gives a warning.
    fn run(&self, index: usize, vcs: &Vcs) -> Result<Option<String>, String> {
        if let Some(Lane { name, tip }) = &self.lane {
            vcs.lane_unchanged(name, tip.as_deref())?;
        }
        match &self.runs[index] {
            Run::DropCommit(commit) => vcs.drop_commit(commit),
            Run::DropFile { commit, path } => vcs.drop_file(commit, path),
            Run::DeleteBranch(name) => vcs.delete_branch(name),
            Run::Uncommit(target) => vcs.uncommit(target),
            Run::Unapply(name) => vcs.unapply(name),
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> DropKey {
        match self.popup.handle_key(key.code) {
            ConfirmKey::Stay => DropKey::Stay,
            ConfirmKey::Close => DropKey::Close { dropped: false },
            ConfirmKey::Choose(index) => match self.run(index, vcs) {
                Ok(None) => DropKey::Close { dropped: true },
                Ok(Some(warning)) => {
                    self.warn(index, &warning);
                    DropKey::Warned
                }
                Err(err) => {
                    self.popup.fail(err);
                    DropKey::Stay
                }
            },
        }
    }

    /// Turn the popup into a notice of `warning`, from the row at `index`.
    fn warn(&mut self, index: usize, warning: &str) {
        let title = format!("{} ran with a warning", self.runs[index].label());
        self.popup = warning
            .lines()
            .fold(ConfirmPopup::notice(title), ConfirmPopup::intro)
            .note(UNDO);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.popup.draw(frame, area, theme);
    }
}

impl Run {
    /// The label of the row that runs it.
    fn label(&self) -> &'static str {
        match self {
            Self::DropCommit(_) => "Drop",
            Self::DropFile { .. } => "Drop file",
            Self::DeleteBranch(_) => "Delete",
            Self::Uncommit(_) => "Uncommit",
            Self::Unapply(_) => "Unapply",
        }
    }
}

/// An available row labelled `label`, which shows `detail` while it is
/// selected.
fn choice(label: &str, detail: &str) -> Choice {
    Choice {
        label: label.to_string(),
        detail: detail.to_string(),
        available: true,
    }
}
