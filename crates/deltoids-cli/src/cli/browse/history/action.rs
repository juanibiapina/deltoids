//! The action popup: confirms a write on a commit, on one file of a
//! commit, or on a branch, in a GitButler workspace.
//!
//! `d` or `m` on a commit or a branch opens it over the main view, and so
//! does `d` on a file in a commit's review. A failed run keeps the popup open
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
const LAND_NOTE: &str = "Landing can push, and but undo does not take back a push.";
const BRANCH_NOTE: &str = "Deletes the branch and its commits. but undo brings it back.";

pub(super) struct ActionPopup {
    /// What each row runs, in the order of the rows. A popup without
    /// rows runs the first on `Enter`.
    runs: Vec<Run>,
    /// The branches as the key saw them, which a run checks first: a branch
    /// runs by name, and can hold other commits by then. A commit runs by
    /// its id, and `but` refuses an id that is gone.
    branches: Vec<SeenBranch>,
    popup: ConfirmPopup,
}

struct SeenBranch {
    name: String,
    tip: Option<String>,
}

impl SeenBranch {
    fn of(branch: &Branch) -> Self {
        Self {
            name: branch.name.clone(),
            tip: branch.tip.clone(),
        }
    }

    fn check(&self, vcs: &Vcs) -> Result<(), String> {
        vcs.branch_unchanged(&self.name, self.tip.as_deref())
    }
}

/// What a row runs, selected when the key was pressed.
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
    /// Stack a lane on another, by name.
    Stack { lane: String, base: String },
    /// Take a lane out of its stack, by name.
    Unstack(String),
    /// Move a commit, by full id, to the top of a lane. The run checks the
    /// lane, because `but` makes a new one for a name that is gone.
    MoveCommit { commit: String, lane: SeenBranch },
    /// Land a lane, by name, with the lanes below it when `whole_stack`.
    Land { lane: String, whole_stack: bool },
}

/// What a key did to the popup.
pub(super) enum ActionKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `ran` when a row ran.
    Close { ran: bool },
    /// A row ran and left conflicts. The popup stays open and shows the
    /// warning until `Enter` or `Esc` closes it.
    Warned,
    /// Land `lane` on a worker thread, because it can push. The result goes
    /// to [`ActionPopup::landed`].
    Land { lane: String, whole_stack: bool },
}

impl ActionPopup {
    pub(super) fn drop_commit(commit: &git::Commit) -> Self {
        Self {
            runs: vec![
                Run::DropCommit(commit.id.clone()),
                Run::Uncommit(commit.id.clone()),
            ],
            branches: Vec::new(),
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
    pub(super) fn drop_file(commit: &git::Commit, path: &str) -> Self {
        Self {
            runs: vec![Run::DropFile {
                commit: commit.id.clone(),
                path: path.to_string(),
            }],
            branches: Vec::new(),
            popup: ConfirmPopup::new(format!("Drop file from {}", commit.short_id), "drop")
                .intro(path)
                .muted(commit.summary.clone())
                .note(FILE_NOTE),
        }
    }

    /// The popup that deletes `branch` and its commits. On an applied
    /// lane it can also uncommit or unapply the lane.
    pub(super) fn drop_branch(branch: &Branch) -> Self {
        let applied = branch.id.is_some();
        let verb = if applied { "choose" } else { "delete" };
        let mut popup = ConfirmPopup::new(format!("Delete branch {}", branch.name), verb)
            .intro(branch.name.clone());
        if !branch.summary.is_empty() {
            popup = popup.muted(branch.summary.clone());
        }
        let name = branch.name.clone();
        let seen = vec![SeenBranch::of(branch)];
        if !applied {
            return Self {
                runs: vec![Run::DeleteBranch(name)],
                branches: seen,
                popup: popup.note(BRANCH_NOTE),
            };
        }
        Self {
            runs: vec![
                Run::DeleteBranch(name.clone()),
                Run::Uncommit(name.clone()),
                Run::Unapply(name),
            ],
            branches: seen,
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

    /// The popup that stacks `lane` on one of `others`. A `stacked` lane can
    /// also leave its stack.
    pub(super) fn move_branch(lane: &Branch, stacked: bool, others: &[&Branch]) -> Self {
        let name = &lane.name;
        let mut rows: Vec<(Run, Choice)> = others
            .iter()
            .map(|other| {
                let run = Run::Stack {
                    lane: name.clone(),
                    base: other.name.clone(),
                };
                let detail = format!("Stacks {name} on top of {}.", other.name);
                (run, choice(&other.name, &detail))
            })
            .collect();
        if stacked {
            rows.push((
                Run::Unstack(name.clone()),
                choice("Unstack", &format!("Takes {name} out of its stack.")),
            ));
        }
        Self {
            branches: vec![SeenBranch::of(lane)],
            ..Self::move_to(format!("Move branch {name}"), rows)
        }
    }

    /// The popup that moves `commit` to the top of one of `others`.
    pub(super) fn move_commit(commit: &git::Commit, others: &[&Branch]) -> Self {
        let rows = others
            .iter()
            .map(|other| {
                let run = Run::MoveCommit {
                    commit: commit.id.clone(),
                    lane: SeenBranch::of(other),
                };
                let detail = format!("Moves the commit to the top of {}.", other.name);
                (run, choice(&other.name, &detail))
            })
            .collect();
        let mut popup = Self::move_to(format!("Move {}", commit.short_id), rows);
        popup.popup = popup.popup.muted(commit.summary.clone());
        popup
    }

    fn move_to(title: String, rows: Vec<(Run, Choice)>) -> Self {
        let (runs, choices): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        let popup = if choices.is_empty() {
            ConfirmPopup::notice(title).intro("There is no other applied branch.")
        } else {
            ConfirmPopup::new(title, "move").choices(choices).note(UNDO)
        };
        Self {
            runs,
            branches: Vec::new(),
            popup,
        }
    }

    /// The popup that lands the first lane of `stack`. The rest are the lanes
    /// below it, which `but` can only land along with it.
    pub(super) fn land(stack: &[Branch]) -> Option<Self> {
        let (lane, below) = stack.split_first()?;
        let mut popup = ConfirmPopup::new(format!("Land {}", lane.name), "land")
            .intro("Lands the branch on the target without a pull request.")
            .note(LAND_NOTE);
        if !below.is_empty() {
            let names: Vec<&str> = below.iter().map(|lane| lane.name.as_str()).collect();
            popup = popup.intro(format!("Also lands {}.", names.join(", ")));
        }
        Some(Self {
            runs: vec![Run::Land {
                lane: lane.name.clone(),
                whole_stack: !below.is_empty(),
            }],
            branches: stack.iter().map(SeenBranch::of).collect(),
            popup,
        })
    }

    pub(super) fn drops_file(&self) -> bool {
        matches!(self.runs.first(), Some(Run::DropFile { .. }))
    }

    /// Run the row at `index`. A run that left conflicts gives a warning.
    fn run(&self, index: usize, vcs: &Vcs) -> Result<Option<String>, String> {
        match &self.runs[index] {
            Run::DropCommit(commit) => vcs.drop_commit(commit),
            Run::DropFile { commit, path } => vcs.drop_file(commit, path),
            Run::DeleteBranch(name) => vcs.delete_branch(name),
            Run::Uncommit(target) => vcs.uncommit(target),
            Run::Unapply(name) => vcs.unapply(name),
            Run::Stack { lane, base } => vcs.stack(lane, base),
            Run::Unstack(lane) => vcs.unstack(lane),
            Run::MoveCommit { commit, lane } => {
                lane.check(vcs)?;
                vcs.move_commit(commit, &lane.name)
            }
            Run::Land { .. } => unreachable!("a landing runs on a worker thread"),
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> ActionKey {
        match self.popup.handle_key(key.code) {
            ConfirmKey::Stay => ActionKey::Stay,
            ConfirmKey::Close => ActionKey::Close { ran: false },
            ConfirmKey::Choose(index) => self.choose(index, vcs),
        }
    }

    fn choose(&mut self, index: usize, vcs: &Vcs) -> ActionKey {
        if let Err(err) = self.branches.iter().try_for_each(|b| b.check(vcs)) {
            return self.finish(index, Err(err));
        }
        if let Run::Land { lane, whole_stack } = &self.runs[index] {
            self.popup.set_status(Some("Landing…"));
            return ActionKey::Land {
                lane: lane.clone(),
                whole_stack: *whole_stack,
            };
        }
        let result = self.run(index, vcs);
        self.finish(index, result)
    }

    /// The landing that [`ActionKey::Land`] asked for ended with `result`.
    pub(super) fn landed(&mut self, result: Result<Option<String>, String>) -> ActionKey {
        self.popup.set_status(None);
        self.finish(0, result)
    }

    fn finish(&mut self, index: usize, result: Result<Option<String>, String>) -> ActionKey {
        match result {
            Ok(None) => ActionKey::Close { ran: true },
            Ok(Some(warning)) => {
                self.warn(index, &warning);
                ActionKey::Warned
            }
            Err(err) => {
                self.popup.fail(err);
                ActionKey::Stay
            }
        }
    }

    /// Turn the popup into a notice of `warning`, from the row at `index`.
    fn warn(&mut self, index: usize, warning: &str) {
        let title = format!("{} ran with a warning", self.runs[index].label());
        let note = match self.runs[index] {
            Run::Land { .. } => LAND_NOTE,
            _ => UNDO,
        };
        self.popup = warning
            .lines()
            .fold(ConfirmPopup::notice(title), ConfirmPopup::intro)
            .note(note);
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
            Self::Stack { .. } | Self::MoveCommit { .. } => "Move",
            Self::Unstack(_) => "Unstack",
            Self::Land { .. } => "Land",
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
