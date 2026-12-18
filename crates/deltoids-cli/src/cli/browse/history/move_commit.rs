//! The move popup: `m` on a commit of an applied GitButler lane offers
//! the other applied lanes, and shows the `but move` command for the
//! selected one.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::confirm::{Choice, ConfirmKey, ConfirmPopup};
use super::super::vcs::Vcs;

pub(super) struct MovePopup {
    /// The full id of the commit to move.
    commit: String,
    /// The lanes of the rows, by name.
    lanes: Vec<String>,
    popup: ConfirmPopup,
}

/// What a key did to the popup.
pub(super) enum MoveKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Move `commit` to the top of `lane`.
    Run { commit: String, lane: String },
}

impl MovePopup {
    /// The popup for `commit`, with a row for each lane of `lanes`. With
    /// no lane, it says so, and `Enter` closes it.
    pub(super) fn open(commit: &git::Commit, lanes: Vec<String>) -> Self {
        let choices = lanes
            .iter()
            .map(|lane| Choice {
                label: lane.clone(),
                detail: Vcs::move_command(&commit.id, lane),
                available: true,
            })
            .collect();
        let (what, verb) = if lanes.is_empty() {
            ("No other lane to move it to", "close")
        } else {
            ("Move it to the top of another lane", "move")
        };
        let popup = ConfirmPopup::new(format!("Move {}", commit.short_id), verb)
            .intro(commit.summary.clone())
            .muted(what)
            .choices(choices);
        Self {
            commit: commit.id.clone(),
            lanes,
            popup,
        }
    }

    /// `j`/`k` move between the rows, `Enter` moves the commit to the
    /// selected lane or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> MoveKey {
        match self.popup.handle_key(key) {
            ConfirmKey::Stay => MoveKey::Stay,
            ConfirmKey::Close => MoveKey::Close,
            ConfirmKey::Choose(index) => match self.lanes.get(index) {
                Some(lane) => MoveKey::Run {
                    commit: self.commit.clone(),
                    lane: lane.clone(),
                },
                None => MoveKey::Close,
            },
        }
    }

    /// Show why the move failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.popup.fail(error);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.popup.draw(frame, area, theme);
    }
}
