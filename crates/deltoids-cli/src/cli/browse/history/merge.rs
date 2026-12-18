//! The merge popup: `m` on an applied GitButler lane shows the
//! `but merge` commands that land it, and where the land goes.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::Theme;

use super::super::confirm::{Choice, ConfirmKey, ConfirmPopup};
use super::super::vcs::{LandTarget, Vcs};

pub(super) struct MergePopup {
    branch: String,
    /// What each row runs, in the order of the rows.
    actions: Vec<LaneAction>,
    popup: ConfirmPopup,
}

/// What a row of the popup does to the lane.
#[derive(Clone)]
pub(super) enum LaneAction {
    /// Land it, alone or with its whole stack.
    Land { whole_stack: bool },
}

/// What a key did to the popup.
pub(super) enum MergeKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run `action` on `branch`.
    Run { branch: String, action: LaneAction },
}

impl MergePopup {
    /// The popup for `branch`, with "Cancel" selected, because a land
    /// can push. A lane that shares its stack can also
    /// land the whole stack. `target` is where the land goes, read when
    /// the popup opens.
    pub(super) fn open(branch: &str, stacked: bool, target: &Result<LandTarget, String>) -> Self {
        let mut actions = vec![LaneAction::Land { whole_stack: false }];
        if stacked {
            actions.push(LaneAction::Land { whole_stack: true });
        }
        let choices = actions
            .iter()
            .map(|action| Choice {
                label: action.command(branch),
                detail: String::new(),
                available: true,
            })
            .collect();
        let mut popup = ConfirmPopup::new(format!("Land or move {branch}"), "run");
        for line in where_it_lands(target) {
            popup = popup.intro(line);
        }
        Self {
            branch: branch.to_string(),
            actions,
            popup: popup.choices(choices).select_cancel(),
        }
    }

    /// `j`/`k` move between the rows, `Enter` runs the selected command
    /// or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> MergeKey {
        match self.popup.handle_key(key) {
            ConfirmKey::Stay => MergeKey::Stay,
            ConfirmKey::Close => MergeKey::Close,
            ConfirmKey::Choose(index) => MergeKey::Run {
                branch: self.branch.clone(),
                action: self.actions[index].clone(),
            },
        }
    }

    /// Show why the land failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.popup.fail(error);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.popup.draw(frame, area, theme);
    }
}

impl LaneAction {
    /// The command that does this action to `branch`, as a user types it.
    fn command(&self, branch: &str) -> String {
        match self {
            Self::Land { whole_stack } => Vcs::land_command(branch, *whole_stack),
        }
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
