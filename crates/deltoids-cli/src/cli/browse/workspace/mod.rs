//! The root mode the shell drives: lazygit's layout with one side panel.
//!
//! The left column shows the Status panel ([`StatusPanel`]): the
//! uncommitted changes above the branches and their commits, drawn like
//! `but status`. The right pane is the main view, showing what the
//! selection drives. While a review of a commit or a branch is open, the
//! review takes the left column ([`SnapshotPanel`]); `Esc` closes it and
//! returns to the Status panel, still on the reviewed row. In a GitButler
//! workspace, `d` on a file in the review of a commit from the branches
//! opens the branches' drop popup over the main view to drop that file's
//! changes from the commit. The popup takes every key until it closes.
//!
//! Focus is on the side panel or on the main view. `Tab` and
//! `Shift+Tab` switch between them, `Enter` on a file focuses its diff,
//! a click focuses the half under the pointer, and `Esc` leaves the main
//! view. Every other key goes to the shown panel,
//! which owns both of its halves through the [`Panel`] seam.
//!
//! The working tree is the one watched source. A reload rebuilds its
//! diff and re-reads the branches. Changes that appear on a clean tree
//! take the cursor and focus.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};

use deltoids::{Theme, git};

use super::files::{FilesMode, SnapshotPanel};
use super::history::History;
use super::mode::{AppCommand, BackgroundWork, CommandTarget, DrawBudget, Mode, Viewport};
use super::pane;
use super::panel::{Panel, panel_title};
use super::status::StatusPanel;
use super::vcs::{Backend, Vcs};
use super::watch::ChangeReceiver;

pub(super) struct Workspace {
    status: StatusPanel,
    /// A review shown in the left column in place of `status`.
    review: Option<SnapshotPanel>,
    main_focused: bool,
    side_rect: Rect,
    main_rect: Rect,
    /// The `but` program the branches run, when not the one on `PATH`.
    but: Option<OsString>,
    /// The mode from the settings: `deltoids.tui.vcs` in the local git
    /// config of the repository at the working directory, else `vcs` under
    /// `[tui]`. The branches follow the repository that the build finds.
    backend: Backend,
}

impl Workspace {
    pub(super) fn new(files: FilesMode, backend: Backend) -> Self {
        Self::with_but(files, None, backend)
    }

    fn with_but(files: FilesMode, but: Option<OsString>, backend: Backend) -> Self {
        let branches = open_branches(&files, but.clone());
        Self {
            status: StatusPanel::new(files, branches),
            review: None,
            main_focused: false,
            side_rect: Rect::default(),
            main_rect: Rect::default(),
            but,
            backend,
        }
    }

    fn panel(&mut self) -> &mut dyn Panel {
        match &mut self.review {
            Some(review) => review,
            None => &mut self.status,
        }
    }

    fn panel_ref(&self) -> &dyn Panel {
        match &self.review {
            Some(review) => review,
            None => &self.status,
        }
    }

    /// Build the working tree and the branches of the repository enclosing `path`.
    fn open_at(&mut self, path: &Path, theme: &Theme, diff_width: usize) {
        self.adopt_files(FilesMode::discover_at(
            path,
            theme,
            diff_width,
            self.backend,
        ));
    }

    /// Replace the startup placeholder with the built working tree.
    fn adopt_files(&mut self, files: FilesMode) {
        let branches = open_branches(&files, self.but.clone());
        self.status.replace(files, branches);
        self.focus(false);
    }

    /// Give focus to the shown panel's side (`false`) or its main view.
    fn focus(&mut self, main: bool) {
        self.main_focused = main;
        self.panel().focus_main(main);
    }

    /// Hand a key to the shown panel, then follow any focus move it
    /// made on its own.
    fn forward_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        let command = self.panel().handle_key(key, height);
        self.main_focused = self.panel().main_focused();
        self.open_review();
        command
    }

    /// Show the review the branches asked for and focus it. The review
    /// already open stays, comments and all, when it shows the same
    /// snapshot.
    fn open_review(&mut self) {
        let Some(snapshot) = self.status.take_review_request() else {
            return;
        };
        let Some(branches) = self.status.branches() else {
            return;
        };
        if !self.review.as_ref().is_some_and(|r| r.shows(&snapshot)) {
            self.review = Some(branches.review(snapshot));
        }
        if let (Some(review), Some(file)) = (self.review.as_mut(), branches.selected_file()) {
            review.show_file(Some(file));
        }
        self.focus(false);
    }

    /// The commit and file `d` drops: the file row selected in the
    /// focused file tree of a commit review, when the branches can drop
    /// from that commit.
    fn drop_target(&self) -> Option<(git::Commit, String)> {
        let (commit, path) = self.review.as_ref()?.selected_commit_file()?;
        self.status
            .branches()?
            .can_drop_from(commit)
            .then(|| (commit.clone(), path.to_string()))
    }

    /// `d` on a review's file: open the drop popup on it. `false` when
    /// there is nothing to drop.
    fn open_file_drop(&mut self) -> bool {
        let Some((commit, path)) = self.drop_target() else {
            return false;
        };
        self.status
            .branches_mut()
            .is_some_and(|branches| branches.open_file_drop(&commit, &path))
    }

    /// Whether the branches' popup is open over a review.
    fn review_popup_open(&self) -> bool {
        self.review.is_some() && self.status.branches().is_some_and(History::has_popup)
    }

    /// A key for the popup over a review. A drop asks to review the
    /// rewritten commit.
    fn review_popup_key(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        let Some(branches) = self.status.branches_mut() else {
            return AppCommand::Continue;
        };
        let command = branches.handle_key_event(key, height);
        self.open_review();
        command
    }

    /// Inner height of the half with focus; `main` is the main view's.
    fn focused_height(&self, main: usize) -> usize {
        if self.main_focused {
            main
        } else {
            pane::body_height(self.side_rect)
        }
    }
}

/// The branches of the working tree's repository, in the mode of that
/// repository; `None` outside one.
fn open_branches(files: &FilesMode, but: Option<OsString>) -> Option<History> {
    let backend = files.backend()?;
    let servers = files.servers();
    let marks = files.review_marks();
    files
        .repo_dir()
        .and_then(|dir| Vcs::discover_at(&dir))
        .map(|vcs| vcs.with_backend(backend))
        .map(|vcs| match but {
            Some(program) => vcs.with_but(program),
            None => vcs,
        })
        .map(|vcs| {
            History::branches(vcs)
                .with_servers(servers)
                .with_review_marks(marks)
        })
}

impl Mode for Workspace {
    fn background(&mut self, active: bool) -> BackgroundWork {
        // Unfocused or behind a review, edits still reach the servers.
        self.status.changes().poll_servers();
        let mut work = self.status.background(active);
        if let Some(review) = self.review.as_mut() {
            let more = review.background(active);
            work.changed |= more.changed;
            work.pending |= more.pending;
        }
        work
    }

    fn build(&mut self, theme: &Theme, diff_width: usize) {
        self.open_at(Path::new("."), theme, diff_width);
    }

    fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        left: Rect,
        right: Rect,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        self.side_rect = left;
        self.main_rect = right;
        let main_focused = self.main_focused;
        let panel = self.panel();
        let title = panel_title(&panel.label());
        panel.draw_side(frame, left, title, !main_focused, theme);
        panel.draw_main(frame, right, main_focused, theme, budget);
        if self.review_popup_open()
            && let Some(branches) = self.status.branches_mut()
        {
            branches.draw_popup(frame, right, theme);
        }
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        if self.review_popup_open() {
            return self.review_popup_key(key, height);
        }
        // An open editor sees every modifier: `Alt+Enter` is not `Enter`.
        let editing = self.captures_text_input();
        if !editing && !key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.handle_key(key.code, height);
        }
        let height = self.focused_height(height);
        let command = self.panel().handle_key_event(key, height);
        self.main_focused = self.panel().main_focused();
        command
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        let height = self.focused_height(height);
        if self.review_popup_open() {
            return self.review_popup_key(KeyEvent::from(key), height);
        }
        if self.captures_text_input() {
            return self.forward_key(key, height);
        }
        match key {
            KeyCode::Esc if self.panel().escape() => {}
            KeyCode::Esc if self.main_focused => self.focus(false),
            KeyCode::Esc if self.review.is_some() => {
                self.review = None;
                self.focus(false);
            }
            KeyCode::Esc if !self.status.drilled_in() => return AppCommand::EscapeAtTop,
            KeyCode::Tab | KeyCode::BackTab => self.focus(!self.main_focused),
            KeyCode::Char('d') if self.open_file_drop() => {}
            _ => return self.forward_key(key, height),
        }
        AppCommand::Continue
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        (key == KeyCode::Char('d') && self.drop_target().is_some())
            || self.panel_ref().reserves_key(key)
    }

    fn take_refresh_request(&mut self) -> bool {
        self.status.changes_mut().take_refresh_request()
    }

    fn captures_text_input(&self) -> bool {
        self.review_popup_open() || self.panel_ref().captures_text_input()
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        self.panel().report_copy(result);
    }

    fn report_command(&mut self, result: Result<(), String>) {
        self.panel().report_command(result);
    }

    fn report_edit(&mut self, result: Result<(), String>) {
        self.panel().report_edit(result);
    }

    /// A click focuses the half under the pointer; the event then goes
    /// to the shown panel. The wheel scrolls whatever is under the
    /// pointer without moving focus.
    fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        if self.captures_text_input() {
            return AppCommand::Continue;
        }
        let position = Position::new(mouse.column, mouse.row);
        let click = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
        let panel_height = if self.main_rect.contains(position) {
            if click {
                self.focus(true);
            }
            height
        } else if self.side_rect.contains(position) {
            if click {
                self.focus(false);
            }
            pane::body_height(self.side_rect)
        } else if mouse.kind == MouseEventKind::Moved {
            height
        } else {
            return AppCommand::Continue;
        };
        let command = self.panel().handle_mouse(mouse, panel_height);
        self.open_review();
        command
    }

    fn watch(&mut self) -> Result<Option<ChangeReceiver>, String> {
        self.status.changes_mut().watch()
    }

    fn should_reload(&self, paths: &[PathBuf]) -> bool {
        self.status.changes().should_reload(paths)
    }

    fn retry_reload(&self) -> bool {
        self.status.changes().retry_reload()
    }

    /// Rebuild the working tree's diff and re-read the branches. Commits
    /// and branches move with the working tree (a commit empties the
    /// index), so this always asks for a frame. Changes on a clean tree
    /// take the cursor and focus, unless an editor is open: moving the
    /// cursor would hide it and send the next letters to the files.
    fn reload(&mut self, viewport: Viewport, theme: &Theme) -> Result<bool, String> {
        let was_clean = self.status.changes().is_clean();
        let changed = self.status.changes_mut().reload(viewport, theme)?;
        let branches = match self.status.branches_mut() {
            Some(branches) => {
                branches.refresh();
                true
            }
            None => false,
        };
        let takes_cursor = was_clean && !self.status.changes().is_clean();
        if self.review.is_none() && takes_cursor && !self.captures_text_input() {
            self.status.focus_changes();
            self.main_focused = false;
        } else {
            self.status.settle();
            self.main_focused = self.panel().main_focused();
        }
        Ok(changed || branches)
    }

    fn command_target(&self) -> Option<CommandTarget> {
        self.panel_ref().command_target()
    }

    fn change_state(&self, scan_tree: bool) -> Option<u64> {
        self.status.changes().change_state(scan_tree)
    }
}

#[cfg(test)]
mod tests;
