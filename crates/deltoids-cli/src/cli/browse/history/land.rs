//! The land popup: `m` on a GitButler lane shows the `but merge`
//! command that lands it, and where the land goes.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::Theme;

use super::super::vcs::{LandTarget, Vcs};
use super::choice::{ChoiceKey, ChoicePopup};

pub(super) struct LandPopup {
    branch: String,
    /// The commands under "Cancel", by whether each lands the whole
    /// stack.
    whole_stack: Vec<bool>,
    choice: ChoicePopup,
}

/// What a key did to the popup.
pub(super) enum LandKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run the land of `branch`, alone or with its whole stack.
    Run { branch: String, whole_stack: bool },
}

impl LandPopup {
    /// The popup for `branch`, with "Cancel" selected. A lane that
    /// shares its stack can also land the whole stack. `target` is
    /// where the land goes, read when the popup opens.
    pub(super) fn open(branch: &str, stacked: bool, target: Result<LandTarget, String>) -> Self {
        let whole_stack = if stacked {
            vec![false, true]
        } else {
            vec![false]
        };
        let commands = whole_stack
            .iter()
            .map(|&whole_stack| Vcs::land_command(branch, whole_stack))
            .collect();
        let title = format!("Land {branch}");
        Self {
            branch: branch.to_string(),
            whole_stack,
            choice: ChoicePopup::new(title, where_it_lands(&target), commands),
        }
    }

    /// `j`/`k` move between the rows, `Enter` runs the selected command
    /// or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> LandKey {
        match self.choice.handle_key(key) {
            ChoiceKey::Stay => LandKey::Stay,
            ChoiceKey::Close => LandKey::Close,
            ChoiceKey::Choose(index) => LandKey::Run {
                branch: self.branch.clone(),
                whole_stack: self.whole_stack[index],
            },
        }
    }

    /// Show why the land failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.choice.fail(error);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.choice.draw(frame, area, theme);
    }
}

/// The target, and whether the land pushes.
fn where_it_lands(target: &Result<LandTarget, String>) -> Vec<String> {
    match target {
        Ok(target) => vec![
            format!("Target: {}", target.branch),
            match &target.remote {
                Some(remote) => format!("This land pushes to {remote}"),
                None => "This land stays local and pushes nothing".to_string(),
            },
        ],
        Err(err) => vec![format!("Cannot read the target: {err}")],
    }
}
