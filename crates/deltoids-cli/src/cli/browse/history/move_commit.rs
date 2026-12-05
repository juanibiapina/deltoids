//! The move popup: `m` on a commit of a GitButler lane offers the other
//! applied lanes, and shows the `but move` command for the selected one.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::vcs::Vcs;
use super::choice::{ChoiceKey, ChoicePopup};

pub(super) struct MovePopup {
    /// The full id of the commit to move.
    commit: String,
    /// The lanes under "Cancel", by name.
    lanes: Vec<String>,
    choice: ChoicePopup,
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
    /// The popup for `commit`, which offers `lanes`, with "Cancel"
    /// selected. With no lane, it says so and offers only "Cancel".
    pub(super) fn open(commit: &git::Commit, lanes: Vec<String>) -> Self {
        let commands = lanes
            .iter()
            .map(|lane| Vcs::move_command(&commit.id, lane))
            .collect();
        let what = if lanes.is_empty() {
            "No other lane to move it to"
        } else {
            "Move it to the top of another lane"
        };
        let intro = vec![
            format!("{} {}", commit.short_id, commit.summary),
            what.to_string(),
        ];
        let title = format!("Move {}", commit.short_id);
        Self {
            commit: commit.id.clone(),
            choice: ChoicePopup::new(title, intro, lanes.clone()).with_details(commands),
            lanes,
        }
    }

    /// `j`/`k` move between the rows, `Enter` runs the move to the
    /// selected lane or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> MoveKey {
        match self.choice.handle_key(key) {
            ChoiceKey::Stay => MoveKey::Stay,
            ChoiceKey::Close => MoveKey::Close,
            ChoiceKey::Choose(index) => MoveKey::Run {
                commit: self.commit.clone(),
                lane: self.lanes[index].clone(),
            },
        }
    }

    /// Show why the move failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.choice.fail(error);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.choice.draw(frame, area, theme);
    }
}
