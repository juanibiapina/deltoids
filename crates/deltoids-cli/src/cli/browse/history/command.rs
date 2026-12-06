//! The command popup: `m` on a GitButler lane shows the `but merge`
//! commands that land it, and where the land goes. It also shows the
//! `but move` commands that stack the lane above another lane, or take
//! it out of its stack. `d` on a GitButler lane shows the `but discard`,
//! `but unapply` and `but uncommit` commands for the lane, and `d` on a
//! commit of a lane shows `but discard` and `but uncommit` for the
//! commit. `o` on a lane whose pull request cannot open shows why.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;

use deltoids::{Theme, git};

use super::super::vcs::{LandTarget, LanePush, Removal, Vcs};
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
    /// Land it, alone or with its whole stack, while its newest commit
    /// is still `tip`.
    Land {
        whole_stack: bool,
        tip: Option<String>,
    },
    /// Stack it above the lane `base`, while its newest commit is still
    /// `tip`.
    StackAbove { base: String, tip: Option<String> },
    /// Take it out of its stack, while its newest commit is still `tip`.
    Unstack { tip: Option<String> },
    /// Discard, unapply or uncommit it, while its newest commit is
    /// still `tip`, the full id it had when the popup opened.
    RemoveLane {
        removal: Removal,
        tip: Option<String>,
    },
    /// Discard or uncommit the commit of the lane with this full id.
    RemoveCommit { removal: Removal, commit: String },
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
    /// above it. `tip` is the full id of its newest commit. `target` is
    /// where the land goes, read when the popup opens.
    pub(super) fn open(
        branch: &str,
        tip: Option<&str>,
        stacked: bool,
        others: Vec<String>,
        target: Result<LandTarget, String>,
    ) -> Self {
        let tip = || tip.map(str::to_string);
        let land = |whole_stack| LaneAction::Land {
            whole_stack,
            tip: tip(),
        };
        let mut actions = vec![land(false)];
        if stacked {
            actions.push(land(true));
        }
        actions.extend(
            others
                .into_iter()
                .map(|base| LaneAction::StackAbove { base, tip: tip() }),
        );
        if stacked {
            actions.push(LaneAction::Unstack { tip: tip() });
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

    /// The popup that discards, unapplies or uncommits `branch`, with
    /// "Cancel" selected. The selected choice shows what it does.
    /// `tip` is the full id of its newest commit. `push` tells what
    /// stays on the remote.
    pub(super) fn remove_lane(
        branch: &str,
        tip: Option<&str>,
        push: &Result<LanePush, String>,
    ) -> Self {
        let choices = [
            (
                Removal::Discard,
                "Delete the lane and its commits. The remote branch stays.",
            ),
            (
                Removal::Unapply,
                "Take the lane and its stack out of the workspace. `but apply <top>` brings it back.",
            ),
            (
                Removal::Uncommit,
                "Delete the lane and keep its changes as uncommitted changes.",
            ),
        ]
        .map(|(removal, detail)| {
            let tip = tip.map(str::to_string);
            (LaneAction::RemoveLane { removal, tip }, detail)
        });
        let title = format!("Discard, unapply or uncommit {branch}");
        Self::removal(branch, title, Vec::new(), push, &choices)
    }

    /// The popup that discards or uncommits `commit` of the lane
    /// `branch`, with "Cancel" selected. The selected choice shows what
    /// it does. `push` tells what stays on the remote.
    pub(super) fn remove_commit(
        branch: &str,
        commit: &git::Commit,
        push: &Result<LanePush, String>,
    ) -> Self {
        let choices = [
            (
                Removal::Discard,
                "Drop the commit. Commits above it rebase and can conflict.",
            ),
            (
                Removal::Uncommit,
                "Move the changes of the commit to uncommitted changes.",
            ),
        ]
        .map(|(removal, detail)| {
            let commit = commit.id.clone();
            (LaneAction::RemoveCommit { removal, commit }, detail)
        });
        let intro = vec![format!("{} {}", commit.short_id, commit.summary)];
        let title = format!("Discard or uncommit {}", commit.short_id);
        Self::removal(branch, title, intro, push, &choices)
    }

    /// The popup titled `title` that runs one of the actions of
    /// `choices` on `branch`, each shown with its detail, under `intro`,
    /// what stays on the remote, and how to revert it.
    fn removal(
        branch: &str,
        title: String,
        mut intro: Vec<String>,
        push: &Result<LanePush, String>,
        choices: &[(LaneAction, &str)],
    ) -> Self {
        intro.extend(what_stays(branch, push));
        let actions: Vec<LaneAction> = choices.iter().map(|(action, _)| action.clone()).collect();
        let commands = actions
            .iter()
            .map(|action| action.command(branch))
            .collect();
        let details = choices
            .iter()
            .map(|(_, detail)| (*detail).to_string())
            .collect();
        Self {
            branch: branch.to_string(),
            actions,
            choice: ChoicePopup::new(title, intro, commands)
                .with_details(details)
                .with_note("Run `but undo` before you edit files to revert it.".to_string()),
        }
    }

    /// The popup titled `title` that shows `intro` and why `branch`
    /// failed, and offers only "Cancel".
    pub(super) fn failure(branch: &str, title: String, intro: Vec<String>, error: String) -> Self {
        let mut choice = ChoicePopup::new(title, intro, Vec::new());
        choice.fail(error);
        Self {
            branch: branch.to_string(),
            actions: Vec::new(),
            choice,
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

    /// Show a warning of a move or a removal that ran. The popup stays
    /// open. After a removal it offers only "Cancel", because its
    /// choices name what the removal changed.
    pub(super) fn warn(&mut self, warning: String) {
        if self.removes() {
            self.actions.clear();
            self.choice.clear_choices();
        }
        self.choice.fail(warning);
    }

    /// Whether the choices of the popup discard, unapply or uncommit.
    pub(super) fn removes(&self) -> bool {
        self.actions.iter().any(|action| {
            matches!(
                action,
                LaneAction::RemoveLane { .. } | LaneAction::RemoveCommit { .. }
            )
        })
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
            Self::Land { whole_stack, .. } => Vcs::land_command(branch, *whole_stack),
            Self::StackAbove { base, .. } => Vcs::move_lane_command(branch, Some(base)),
            Self::Unstack { .. } => Vcs::move_lane_command(branch, None),
            Self::RemoveLane { removal, .. } => Vcs::removal_command(*removal, branch),
            Self::RemoveCommit { removal, commit } => Vcs::removal_command(*removal, commit),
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

/// What a removal of the lane `branch` leaves on the remote, read from
/// `push`. `None` for a lane that was never pushed and has no pull
/// request.
fn what_stays(branch: &str, push: &Result<LanePush, String>) -> Option<String> {
    match push {
        Ok(LanePush {
            remote,
            pr: Some(pr),
            ..
        }) => Some(format!(
            "The remote branch {remote}/{branch} and PR {pr} stay."
        )),
        Ok(LanePush {
            remote,
            pushed: true,
            ..
        }) => Some(format!("The remote branch {remote}/{branch} stays.")),
        Ok(_) => None,
        Err(err) => Some(format!("Cannot read the push state: {err}")),
    }
}
