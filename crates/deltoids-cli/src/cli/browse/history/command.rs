//! The command popup: `m` on a GitButler lane shows the `but merge`
//! commands that land it, and where the land goes. It also shows the
//! `but move` commands that stack the lane above another lane, or take
//! it out of its stack.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::Theme;

use super::super::vcs::{LandTarget, Vcs};
use super::choice::{ChoiceKey, ChoicePopup};

pub(super) struct CommandPopup {
    branch: String,
    /// The actions under "Cancel".
    actions: Vec<LaneAction>,
    choice: ChoicePopup,
}

/// What a choice of the popup does to the lane.
#[derive(Clone)]
pub(super) enum LaneAction {
    /// Land it, alone or with its whole stack.
    Land { whole_stack: bool },
    /// Stack it above this other lane.
    StackAbove(String),
    /// Take it out of its stack.
    Unstack,
}

/// What a key did to the popup.
pub(super) enum CommandKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run `action` on `branch`.
    Run { branch: String, action: LaneAction },
}

impl CommandPopup {
    /// The popup for `branch`, with "Cancel" selected. A lane that
    /// shares its stack can also land the whole stack, or leave the
    /// stack. Each lane of `others` gives a choice to stack `branch`
    /// above it. `target` is where the land goes, read when the popup
    /// opens.
    pub(super) fn open(
        branch: &str,
        stacked: bool,
        others: Vec<String>,
        target: Result<LandTarget, String>,
    ) -> Self {
        let mut actions = vec![LaneAction::Land { whole_stack: false }];
        if stacked {
            actions.push(LaneAction::Land { whole_stack: true });
        }
        actions.extend(others.into_iter().map(LaneAction::StackAbove));
        if stacked {
            actions.push(LaneAction::Unstack);
        }
        let commands = actions
            .iter()
            .map(|action| action.command(branch))
            .collect();
        let title = format!("Land or move {branch}");
        Self {
            branch: branch.to_string(),
            actions,
            choice: ChoicePopup::new(title, where_it_lands(&target), commands),
        }
    }

    /// `j`/`k` move between the rows, `Enter` runs the selected command
    /// or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> CommandKey {
        match self.choice.handle_key(key) {
            ChoiceKey::Stay => CommandKey::Stay,
            ChoiceKey::Close => CommandKey::Close,
            ChoiceKey::Choose(index) => CommandKey::Run {
                branch: self.branch.clone(),
                action: self.actions[index].clone(),
            },
        }
    }

    /// Show why the land or the move failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.choice.fail(error);
    }

    /// Show a warning of a move that ran. The popup stays open.
    pub(super) fn warn(&mut self, warning: String) {
        self.choice.fail(warning);
    }

    /// Draw the popup centered over `area`.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.choice.draw(frame, area, theme);
    }
}

impl LaneAction {
    /// The command that does this action to `branch`, as a user types it.
    fn command(&self, branch: &str) -> String {
        match self {
            Self::Land { whole_stack } => Vcs::land_command(branch, *whole_stack),
            Self::StackAbove(base) => Vcs::move_lane_command(branch, Some(base)),
            Self::Unstack => Vcs::move_lane_command(branch, None),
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
