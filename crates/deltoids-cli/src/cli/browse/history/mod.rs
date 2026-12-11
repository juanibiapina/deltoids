//! The branches section of the Status panel.
//!
//! [`History`] shows what [`Vcs::overview`] gives, drawn like `but
//! status` ([`tree`]): stacks of branches with their commits, closed by
//! the common base, then the other branches. In git the one stack is the
//! checked-out branch. The uncommitted changes sit above it in the
//! Status panel. The cursor stops on branches, commits and the common
//! base. On a branch the main view shows its log, and on the base the
//! log from the base commit down; on a commit, a preview that
//! reads like `git show` (header, message, every file's diff), built as a
//! read-only [`SnapshotPanel`]. `Enter` on a commit asks the workspace
//! to review it, and `Enter` on a stacked branch asks for a review of
//! all its commits as one diff ([`History::take_review_request`]).
//! `Enter` on the base or any other branch lists its commits over the
//! whole column, newest first and loaded a page at a time, and the main
//! view previews the selected commit's diff. `Esc` steps back up to the
//! branches, keeping the selection. A double click on a branch or commit
//! does what `Enter` does on it. `r` on a commit opens
//! [`reword::RewordPopup`] over the main view to edit its message. In
//! GitButler mode, `r` on an applied lane opens the same popup to rename
//! the lane. `m` on an applied lane opens [`command::CommandPopup`]. Once the
//! user confirms, it runs `but merge` on the lane, or `but move` to stack
//! the lane above another lane or take it out of its stack. `m` on a
//! commit of an applied lane opens [`move_commit::MovePopup`], which
//! lists the other applied lanes. Once the user confirms, it runs `but
//! move <commit> -b <lane>`. The commit goes on top of that lane. `d`
//! on an applied lane opens the command popup with `but discard`, `but
//! unapply` and `but uncommit` for the lane. `d` on a commit of an
//! applied lane opens it with `but discard` and `but uncommit` for the
//! commit. `m` and `d` do nothing on a branch outside the applied
//! stacks, or in Git mode.
//!
//! The lists are a snapshot; [`History::refresh`] re-reads them and keeps
//! each selection on the same branch or commit.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use deltoids::render_tui::rgb_to_color;
use deltoids::{Theme, git};

use super::double_click::DoubleClick;
use super::files::{ReviewMarks, Snapshot, SnapshotPanel, pull_request_header};
use super::mode::{AppCommand, BackgroundWork, DrawBudget};
use super::pane;
use super::panel::{Panel, panel_title};
use super::status::{self, Section};
use super::vcs::{Backend, Branch, PullRequest, Vcs, Writer};
use crate::pull_request::PullRequestInfo;

mod browser;
mod choice;
mod command;
mod cursor;
mod file_lists;
mod job;
mod log_view;
mod move_commit;
mod reword;
mod tree;

use browser::{Browser, Opening};
use command::{CommandKey, CommandPopup, LaneAction};
use cursor::Cursor;
use job::Job;
use log_view::LogView;
use move_commit::{MoveKey, MovePopup};
use reword::{RewordKey, RewordPopup};
use tree::{FileLists, Key, Tree};

/// How many commits one page of a commit list loads.
const PAGE: usize = 200;

/// Which step of the drill-down the panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Branches,
    Commits,
}

/// What the main view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainView {
    /// The selected branch's log under its pull request header.
    Log,
    /// The selected commit's preview.
    Commit,
}

/// The commits of one branch, loaded a page at a time.
struct CommitList {
    /// The row the list opened from.
    key: Key,
    branch: Branch,
    commits: Result<Vec<git::Commit>, String>,
    /// Whether the last load returned fewer commits than it asked for.
    exhausted: bool,
    cursor: Cursor,
}

impl CommitList {
    fn load(vcs: &Vcs, key: Key, branch: Branch) -> Self {
        let commits = vcs.commits(&branch, PAGE);
        Self {
            key,
            exhausted: commits.as_ref().map_or(true, |c| c.len() < PAGE),
            branch,
            commits,
            cursor: Cursor::default(),
        }
    }

    fn len(&self) -> usize {
        self.commits.as_ref().map_or(0, Vec::len)
    }

    fn selected(&self) -> Option<&git::Commit> {
        self.commits.as_ref().ok()?.get(self.cursor.selected)
    }

    /// Load the next page once the selection reaches the last commit.
    fn load_more(&mut self, vcs: &Vcs) {
        if self.exhausted || self.cursor.selected + 1 < self.len() {
            return;
        }
        let want = self.len() + PAGE;
        if let Ok(more) = vcs.commits(&self.branch, want) {
            self.exhausted = more.len() < want;
            self.commits = Ok(more);
        }
    }

    /// Re-read as many commits as are loaded, keeping the selection on
    /// the same commit when it is still there.
    fn refresh(&mut self, vcs: &Vcs) {
        let selected = self.selected().map(|c| c.id.clone());
        let want = self.len().max(PAGE);
        self.commits = vcs.commits(&self.branch, want);
        self.exhausted = self.len() < want;
        if let Some(index) = selected.and_then(|id| {
            let commits = self.commits.as_ref().ok()?;
            commits.iter().position(|c| c.id == id)
        }) {
            self.cursor.selected = index;
        }
    }
}

pub(super) struct History {
    vcs: Vcs,
    screen: Screen,
    main_focused: bool,
    tree: Result<Tree, String>,
    /// Whether each commit of the branches screen lists its files.
    show_files: bool,
    /// The file lists of each commit by git ID, from the latest
    /// `but status -f` read that did not fail.
    file_lists: FileLists,
    /// Reads the lists of every commit again on each refresh. The result
    /// replaces `file_lists`.
    file_loader: file_lists::Loader,
    branch_cursor: Cursor,
    /// Each row's log for the branches screen's main view.
    logs: HashMap<Key, Result<Vec<git::Commit>, String>>,
    /// The branch log's scroll in the main view.
    log: LogView,
    commits: Option<CommitList>,
    /// The selected commit's diff, previewed in the main view.
    preview: Option<SnapshotPanel>,
    /// A review `Enter` asked for, until the workspace takes it.
    review_request: Option<Snapshot>,
    double_click: DoubleClick,
    /// Seconds since the epoch at the last read; commit ages count from
    /// here.
    now: i64,
    /// The list's rows at the last draw, for clicks.
    list_body: Rect,
    main_rect: Rect,
    /// Language servers commit previews navigate with.
    servers: Option<(crate::lsp::Lsp, std::path::PathBuf)>,
    /// The session's reviewed marks, shared with commit previews.
    review_marks: ReviewMarks,
    /// The open reword popup, which owns every key.
    reword: Option<RewordPopup>,
    /// The open command popup, which owns every key.
    command: Option<CommandPopup>,
    /// The open move popup, which owns every key.
    move_popup: Option<MovePopup>,
    /// The command that runs on a worker thread, until its result
    /// comes.
    job: Option<Job>,
    /// Opens the pull request of a lane.
    browser: Browser,
    /// The opener that runs, with the lane and the URL it opens.
    opening: Option<(String, String, Opening)>,
}

impl History {
    /// Navigate commit previews with `servers`, shared with the Files
    /// panel.
    /// Mark files reviewed with `marks`, shared with the Files panel.
    pub(super) fn with_review_marks(mut self, marks: ReviewMarks) -> Self {
        self.review_marks = marks;
        self
    }

    pub(super) fn with_servers(
        mut self,
        servers: Option<(crate::lsp::Lsp, std::path::PathBuf)>,
    ) -> Self {
        self.servers = servers;
        self
    }

    /// Open URLs with `program` in place of the opener of the platform.
    #[cfg(test)]
    pub(in crate::cli::browse) fn open_urls_with(&mut self, program: std::ffi::OsString) {
        self.browser = Browser::with_program(program);
    }

    /// The branches panel.
    pub(super) fn branches(mut vcs: Vcs) -> Self {
        let tree = vcs.overview().map(|content| Tree::new(content, None));
        let mut branch_cursor = Cursor::default();
        if let Ok(tree) = &tree {
            branch_cursor.selected = tree.snap(0, true);
        }
        Self {
            tree,
            show_files: false,
            file_lists: FileLists::new(),
            file_loader: file_lists::Loader::default(),
            vcs,
            screen: Screen::Branches,
            main_focused: false,
            branch_cursor,
            logs: HashMap::new(),
            log: LogView::default(),
            commits: None,
            preview: None,
            review_request: None,
            double_click: DoubleClick::default(),
            now: now(),
            list_body: Rect::default(),
            main_rect: Rect::default(),
            servers: None,
            review_marks: ReviewMarks::default(),
            reword: None,
            command: None,
            move_popup: None,
            job: None,
            browser: Browser::default(),
            opening: None,
        }
    }

    /// Re-read branches and commits, keeping each selection on the same
    /// branch or commit when it still exists. An open commit stays open:
    /// a commit never changes.
    pub(super) fn refresh(&mut self) {
        self.rebuild_tree();
        self.load_files();
        self.logs.clear();
        if let Some(list) = self.commits.as_mut() {
            list.refresh(&self.vcs);
        }
    }

    /// Re-read the branches into a new tree. The selection stays on the
    /// same branch or commit, or near its row when that is gone.
    fn rebuild_tree(&mut self) {
        self.now = now();
        let row = self.branch_cursor.selected;
        let key = self.selected_key();
        let files = self.show_files.then_some(&self.file_lists);
        self.tree = self.vcs.overview().map(|content| Tree::new(content, files));
        if let Ok(tree) = &self.tree {
            self.branch_cursor.selected = key
                .and_then(|key| tree.find(&key))
                .unwrap_or_else(|| tree.snap(row, true));
        }
        if let Some(list) = self.commits.as_mut()
            && let Some(branch) = self
                .tree
                .as_ref()
                .ok()
                .and_then(|tree| tree.branch(tree.find(&list.key)?))
        {
            list.branch = branch.clone();
        }
    }

    /// Whether `z` toggles the files: with side focus on the branches
    /// screen, in GitButler mode.
    fn toggles_files(&self) -> bool {
        let gitbutler = self.vcs.backend() == Backend::GitButler;
        gitbutler && self.screen == Screen::Branches && !self.main_focused
    }

    /// `z`: list the files of each commit below it, or hide them again.
    fn toggle_files(&mut self) {
        if !self.toggles_files() {
            return;
        }
        self.show_files = !self.show_files;
        self.rebuild_tree();
        self.load_files();
    }

    /// Start a read of the file lists of every commit, while the files
    /// show. The lists that came before stay until it comes, so no row
    /// goes back to `Loading…`.
    fn load_files(&mut self) {
        if !self.show_files || self.tree.is_err() {
            return;
        }
        if let Some(read) = self.vcs.file_lists_reader() {
            self.file_loader.load(read);
        }
    }

    /// Take the file lists that came, and list them while the files
    /// show. Returns whether the rows changed.
    fn collect_files(&mut self) -> bool {
        let listed = self.file_loader.collect(&mut self.file_lists) && self.show_files;
        if listed {
            self.rebuild_tree();
        }
        listed
    }

    /// Re-read the branches once a lane's review arrives. `true` when it
    /// did, so the main view needs a new frame.
    pub(super) fn show_reviews(&mut self) -> bool {
        let arrived = self.vcs.poll_reviews();
        if arrived {
            self.refresh();
        }
        arrived
    }

    fn branch_count(&self) -> usize {
        self.tree.as_ref().map_or(0, Tree::len)
    }

    fn selected_branch(&self) -> Option<&Branch> {
        self.tree.as_ref().ok()?.branch(self.branch_cursor.selected)
    }

    /// What the branches screen's selection holds on to.
    fn selected_key(&self) -> Option<Key> {
        self.tree.as_ref().ok()?.key(self.branch_cursor.selected)
    }

    /// The commit selected on the branches screen.
    fn tree_commit(&self) -> Option<&git::Commit> {
        self.tree.as_ref().ok()?.commit(self.branch_cursor.selected)
    }

    /// The commit the main view shows: from the branches screen, where a
    /// file row shows the commit that changes it, or from a branch's
    /// commit list.
    fn selected_commit(&self) -> Option<&git::Commit> {
        match self.screen {
            Screen::Branches => {
                let tree = self.tree.as_ref().ok()?;
                let row = self.branch_cursor.selected;
                tree.commit(row).or_else(|| tree.file_commit(row))
            }
            Screen::Commits => self.commits.as_ref()?.selected(),
        }
    }

    /// The commit that `r` rewords: the selected commit row, or the
    /// selected commit of a commit list. `None` on a file row.
    fn reword_commit(&self) -> Option<&git::Commit> {
        match self.screen {
            Screen::Branches => self.tree_commit(),
            Screen::Commits => self.commits.as_ref()?.selected(),
        }
    }

    /// The preview, while it shows the selected commit.
    fn preview(&mut self) -> Option<&mut SnapshotPanel> {
        let selected = Snapshot::Commit(self.selected_commit()?.clone());
        self.preview.as_mut().filter(|p| p.shows(&selected))
    }

    fn preview_ref(&self) -> Option<&SnapshotPanel> {
        let selected = Snapshot::Commit(self.selected_commit()?.clone());
        self.preview.as_ref().filter(|p| p.shows(&selected))
    }

    /// The review of `snapshot`, sharing this list's language servers
    /// and reviewed marks.
    pub(in crate::cli::browse) fn review(&self, snapshot: Snapshot) -> SnapshotPanel {
        SnapshotPanel::review(self.vcs.repo_dir(), snapshot)
            .with_servers(self.servers.clone())
            .with_review_marks(self.review_marks.clone())
    }

    /// Start building the selected commit's preview, unless it is already
    /// there. Never waits for the build.
    fn ensure_preview(&mut self) {
        let Some(selected) = self.selected_commit().cloned() else {
            self.preview = None;
            return;
        };
        let selected = Snapshot::Commit(selected);
        if !self.preview.as_ref().is_some_and(|p| p.shows(&selected)) {
            let repo_dir = self.vcs.repo().git_dir().to_path_buf();
            let mut preview = SnapshotPanel::preview(repo_dir, selected)
                .with_servers(self.servers.clone())
                .with_review_marks(self.review_marks.clone());
            // Keys reach the preview only from the main view, where it
            // reads like `git show`.
            preview.focus_main(true);
            preview.show_whole(true);
            self.preview = Some(preview);
        }
    }

    fn open_branch_commits(&mut self) {
        let (Some(branch), Some(key)) = (self.selected_branch().cloned(), self.selected_key())
        else {
            return;
        };
        if self.commits.as_ref().is_none_or(|list| list.key != key) {
            self.commits = Some(CommitList::load(&self.vcs, key, branch));
        }
        self.screen = Screen::Commits;
    }

    /// `Enter` on a branch: a stacked branch whose commits the tree lists
    /// in full asks for a review of all of them; any other lists its
    /// commits.
    fn open_branch(&mut self) {
        let Some(branch) = self.selected_branch() else {
            return;
        };
        let stacked = branch.id.is_some() || !branch.commits.is_empty();
        if stacked && !branch.truncated {
            self.review_request = Snapshot::of_branch(branch);
        } else {
            self.open_branch_commits();
        }
    }

    /// Whether a branch's commit list covers the whole column.
    pub(super) fn drilled_in(&self) -> bool {
        self.screen == Screen::Commits
    }

    /// `Enter` on the selected row: a commit asks for its review, and a
    /// branch opens ([`Self::open_branch`]).
    fn open_selected(&mut self) {
        match self.selected_commit() {
            Some(commit) => self.review_request = Some(Snapshot::Commit(commit.clone())),
            None if self.screen == Screen::Branches => self.open_branch(),
            None => {}
        }
    }

    /// The review `Enter` asked for since the last call.
    pub(super) fn take_review_request(&mut self) -> Option<Snapshot> {
        self.review_request.take()
    }

    fn move_list(&mut self, key: KeyCode, height: usize) {
        match self.screen {
            Screen::Branches => {
                let len = self.branch_count();
                let before = self.branch_cursor.selected;
                self.branch_cursor.handle_key(key, len, height);
                if let Ok(tree) = &self.tree {
                    let row = self.branch_cursor.selected;
                    self.branch_cursor.selected = tree.snap(row, row >= before);
                }
                self.log.reset();
            }
            Screen::Commits => {
                if let Some(list) = self.commits.as_mut() {
                    let len = list.len();
                    list.cursor.handle_key(key, len, height);
                    list.load_more(&self.vcs);
                }
            }
        }
    }

    fn main_view(&self) -> MainView {
        match self.screen {
            Screen::Branches if self.selected_commit().is_none() => MainView::Log,
            Screen::Branches | Screen::Commits => MainView::Commit,
        }
    }

    /// The selected branch's log, loaded on first view.
    fn branch_log(&mut self) -> Option<&Result<Vec<git::Commit>, String>> {
        let branch = self.selected_branch()?.clone();
        let key = self.selected_key()?;
        let vcs = &self.vcs;
        Some(
            self.logs
                .entry(key)
                .or_insert_with(|| vcs.commits(&branch, PAGE)),
        )
    }

    /// The tree's rows and whether the cursor's row can be highlighted,
    /// or the message in their place.
    fn tree_rows(&self, theme: &Theme) -> (Result<Vec<Line<'static>>, String>, bool) {
        match &self.tree {
            Ok(tree) if tree.len() == 0 => (Err("No branches.".to_string()), false),
            Ok(tree) => (
                Ok(tree.lines(self.now, theme)),
                tree.is_selectable(self.branch_cursor.selected),
            ),
            Err(err) => (Err(err.clone()), false),
        }
    }

    fn draw_commits(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: Line<'static>,
        focused: bool,
        theme: &Theme,
    ) {
        let now = self.now;
        let footer = self.selected_commit().map(|c| commit_footer(c, now, theme));
        let Some(list) = self.commits.as_mut() else {
            return;
        };
        let rows = match &list.commits {
            Ok(commits) if commits.is_empty() => Err("No commits.".to_string()),
            Ok(commits) => Ok(commits.iter().map(|c| commit_row(c, now, theme)).collect()),
            Err(err) => Err(err.clone()),
        };
        let chrome = pane::Chrome::new(title, focused).footer(footer);
        let body = pane::draw(frame, area, chrome, theme);
        let area = ListArea {
            body,
            scrollbar_x: area.right().saturating_sub(1),
            highlight: true,
            focused,
        };
        draw_rows(frame, area, rows, &mut list.cursor, theme);
        self.list_body = body;
    }

    fn draw_branch_log(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        focused: bool,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        if budget == DrawBudget::Full
            && let Some(branch) = self.selected_branch().cloned()
        {
            self.vcs.request_review(&branch);
        }
        let width = usize::from(pane::body(area).width);
        let (title, mut lines) = match self.selected_branch().and_then(|b| b.pr.as_ref()) {
            Some(pr) => (
                tree::pr_title(pr, width, theme),
                pull_request_info(pr)
                    .map_or_else(Vec::new, |info| pull_request_header(&info, width, theme)),
            ),
            None => (panel_title("Log"), Vec::new()),
        };
        let now = self.now;
        match self.branch_log() {
            Some(Ok(commits)) => lines.extend(commits.iter().map(|c| commit_row(c, now, theme))),
            Some(Err(err)) => lines.push(Line::from(err.clone())),
            None => {}
        }
        self.log
            .draw(frame, area, pane::Chrome::new(title, focused), lines, theme);
    }

    fn draw_commit_diff(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        focused: bool,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        // Building a commit's diff costs real time: in the list, wait for
        // held keys to settle before starting the newly selected one.
        if budget == DrawBudget::Full {
            self.ensure_preview();
        }
        let selected = self.selected_commit().is_some();
        if let Some(preview) = self.preview() {
            preview.draw_main(frame, area, focused, theme, budget);
            return;
        }
        let text = if selected { "Loading…" } else { "" };
        let body = pane::draw(
            frame,
            area,
            pane::Chrome::new(panel_title("Diff"), focused),
            theme,
        );
        let muted = Style::default().fg(rgb_to_color(theme.muted));
        frame.render_widget(Paragraph::new(text).style(muted), body);
    }

    /// Select the list row under a click in the side panel. Returns the
    /// row it selected, or `None` when the click hit nothing selectable.
    fn click_row(&mut self, row: u16) -> Option<usize> {
        let inner = self.list_body;
        if row < inner.y || row >= inner.bottom() {
            return None;
        }
        let offset = (row - inner.y) as usize;
        match self.screen {
            Screen::Branches => {
                let len = self.branch_count();
                let before = self.branch_cursor.selected;
                let hit = self.branch_cursor.click(offset, len);
                self.log.reset();
                let selectable = self
                    .tree
                    .as_ref()
                    .is_ok_and(|tree| tree.is_selectable(self.branch_cursor.selected));
                if !selectable {
                    self.branch_cursor.selected = before;
                }
                hit.filter(|_| selectable)
            }
            Screen::Commits => {
                let list = self.commits.as_mut()?;
                let len = list.len();
                let hit = list.cursor.click(offset, len);
                list.load_more(&self.vcs);
                hit
            }
        }
    }

    /// `r`: open the reword popup on the selected commit. On an applied
    /// lane, open it to rename the lane. Nothing on another branch row.
    fn open_reword(&mut self) {
        if let Some(commit) = self.reword_commit() {
            self.reword = Some(RewordPopup::open(commit));
        } else if let Some((branch, _)) = self.selected_lane() {
            let name = branch.name.clone();
            let push = self.vcs.lane_push(&name);
            self.reword = Some(RewordPopup::rename(&name, push));
        }
    }

    /// `m`: open the command popup on the selected applied lane, which also
    /// offers to stack it above each other applied lane. On a commit
    /// of an applied lane, open the move popup, which lists the other
    /// applied lanes. Nothing on a branch outside the applied stacks.
    fn open_lane_action(&mut self) {
        let Some((branch, stack_size)) = self.selected_lane() else {
            return;
        };
        let lanes = self.tree.as_ref().map_or_else(
            |_| Vec::new(),
            |tree| {
                tree.applied_lanes()
                    .filter(|lane| *lane != branch.name)
                    .map(str::to_string)
                    .collect()
            },
        );
        if let Some(commit) = self.tree_commit() {
            self.move_popup = Some(MovePopup::open(commit, lanes));
            return;
        }
        let name = branch.name.clone();
        let tip = branch.commits.first().map(|tip| tip.commit.id.clone());
        let target = self.vcs.land_target();
        let popup = CommandPopup::open(&name, tip.as_deref(), stack_size > 1, lanes, target);
        self.command = Some(popup);
    }

    /// `d`: open the command popup that discards, unapplies or
    /// uncommits the selected applied lane, or that discards or
    /// uncommits the selected commit of one. Nothing on another row.
    fn open_removal(&mut self) {
        let Some((branch, _)) = self.selected_lane() else {
            return;
        };
        let push = self.vcs.lane_push(&branch.name);
        let popup = match self.tree_commit() {
            Some(commit) => CommandPopup::remove_commit(&branch.name, commit, &push),
            None => {
                let tip = branch.commits.first().map(|tip| tip.commit.id.as_str());
                CommandPopup::remove_lane(&branch.name, tip, &push)
            }
        };
        self.command = Some(popup);
    }

    /// `o`: open the pull request of the selected applied lane in the
    /// browser. A failure to start the browser shows in a popup, and
    /// [`Self::collect_opening`] shows a failure of the browser.
    fn open_pull_request(&mut self) {
        let Some((branch, url)) = self.selected_pull_request() else {
            return;
        };
        let (lane, url) = (branch.name.clone(), url.to_string());
        match self.browser.open(&url) {
            Ok(opening) => self.opening = Some((lane, url, opening)),
            Err(error) => self.show_open_failure(&lane, &url, error),
        }
    }

    /// Show why the browser did not open `url`, the PR of `lane`.
    fn show_open_failure(&mut self, lane: &str, url: &str, error: String) {
        let title = format!("Open the PR of {lane}");
        let popup = CommandPopup::failure(lane, title, vec![url.to_string()], error);
        self.command = Some(popup);
    }

    /// Take the result of the opener, once it ended and no popup is
    /// open. A failure shows in a popup. Returns whether a popup opened.
    fn collect_opening(&mut self) -> bool {
        if self.command.is_some() || self.move_popup.is_some() || self.reword.is_some() {
            return false;
        }
        let Some(result) = self
            .opening
            .as_ref()
            .and_then(|(_, _, opening)| opening.poll())
        else {
            return false;
        };
        let Some((lane, url, _)) = self.opening.take() else {
            return false;
        };
        match result {
            Ok(()) => false,
            Err(error) => {
                self.show_open_failure(&lane, &url, error);
                true
            }
        }
    }

    /// The applied lane of the selected lane row and the URL of its pull
    /// request. `None` on a commit row, and for a lane with no URL.
    fn selected_pull_request(&self) -> Option<(&Branch, &str)> {
        if self.tree_commit().is_some() {
            return None;
        }
        let (branch, _) = self.selected_lane()?;
        let url = branch.pr.as_ref()?.url.as_deref()?;
        Some((branch, url))
    }

    /// The applied lane of the selected row on the branches screen, with
    /// the number of lanes in its stack.
    fn selected_lane(&self) -> Option<(&Branch, usize)> {
        if self.screen != Screen::Branches {
            return None;
        }
        let tree = self.tree.as_ref().ok()?;
        tree.lane(self.branch_cursor.selected)
            .filter(|(branch, _)| branch.id.is_some())
    }

    /// A key for the open command popup. While a land runs, the popup
    /// takes no key.
    fn command_key(&mut self, key: KeyCode) -> AppCommand {
        if self.job.is_some() {
            return AppCommand::Continue;
        }
        let Some(popup) = self.command.as_mut() else {
            return AppCommand::Continue;
        };
        match popup.handle_key(key) {
            CommandKey::Stay => {}
            CommandKey::Close => self.command = None,
            CommandKey::Run { branch, action } => self.start_job(move |writer| match action {
                LaneAction::Land { whole_stack, tip } => writer
                    .land(&branch, tip.as_deref(), whole_stack)
                    .map(|()| None),
                LaneAction::StackAbove { base, tip } => {
                    writer.move_lane(&branch, tip.as_deref(), Some(&base))
                }
                LaneAction::Unstack { tip } => writer.move_lane(&branch, tip.as_deref(), None),
                LaneAction::RemoveLane { removal, tip } => {
                    writer.remove_lane(removal, &branch, tip.as_deref())
                }
                LaneAction::RemoveCommit { removal, commit } => {
                    writer.remove_commit(removal, &commit)
                }
            }),
        }
        AppCommand::Continue
    }

    /// A key for the open move popup. While a move runs, the popup takes
    /// no key.
    fn move_key(&mut self, key: KeyCode) -> AppCommand {
        if self.job.is_some() {
            return AppCommand::Continue;
        }
        let Some(popup) = self.move_popup.as_mut() else {
            return AppCommand::Continue;
        };
        match popup.handle_key(key) {
            MoveKey::Stay => {}
            MoveKey::Close => self.move_popup = None,
            MoveKey::Run { commit, lane } => {
                self.start_job(move |writer| writer.move_commit(&commit, &lane).map(|()| None));
            }
        }
        AppCommand::Continue
    }

    /// Run `work` with the writer of this repository on the worker job.
    /// Nothing for a bare repository, which has no writer.
    fn start_job(&mut self, work: impl FnOnce(Writer) -> job::Outcome + Send + 'static) {
        if let Some(writer) = self.vcs.writer() {
            self.job = Some(Job::start(move || work(writer)));
        }
    }

    /// Take the result of the command, when it came. Success closes the
    /// popup and reads the branches again. A warning then shows as
    /// [`Self::show_warning`] says. A failure shows in the popup. Returns whether a result came.
    fn collect_job(&mut self) -> bool {
        let Some(result) = self.job.as_ref().and_then(Job::poll) else {
            return false;
        };
        self.job = None;
        match result {
            Ok(warning) => {
                let ran = self.command.take();
                self.move_popup = None;
                self.refresh();
                if let Some(warning) = warning {
                    self.show_warning(warning, ran);
                }
            }
            Err(error) => {
                if let Some(popup) = self.command.as_mut() {
                    popup.fail(error);
                } else if let Some(popup) = self.move_popup.as_mut() {
                    popup.fail(error);
                }
            }
        }
        true
    }

    /// Show `warning`. After a move, the popup of the selected lane
    /// opens again, on the branches as read now, and shows it. After a
    /// removal, or when the selection is no longer a lane, `ran`, the
    /// popup that ran the command, shows it.
    fn show_warning(&mut self, warning: String, ran: Option<CommandPopup>) {
        let removed = ran.as_ref().is_some_and(CommandPopup::removes);
        if !removed && self.tree_commit().is_none() {
            self.open_lane_action();
        }
        if self.command.is_none() {
            self.command = ran;
        }
        if let Some(popup) = self.command.as_mut() {
            popup.warn(warning);
        }
    }

    /// A key for the open reword popup. A save re-reads the branches at
    /// once, so the new message shows without waiting for the watcher.
    fn reword_key(&mut self, key: KeyEvent) -> AppCommand {
        let Some(popup) = self.reword.as_mut() else {
            return AppCommand::Continue;
        };
        match popup.handle_key(key, &self.vcs) {
            RewordKey::Stay => {}
            RewordKey::Close { saved } => {
                self.reword = None;
                if saved {
                    self.refresh();
                }
            }
            RewordKey::Edit(path) => return AppCommand::Edit(path),
        }
        AppCommand::Continue
    }

    /// A mouse event over the main view, for the view it shows.
    fn main_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        match self.main_view() {
            MainView::Commit => self.preview().map_or(AppCommand::Continue, |preview| {
                preview.handle_mouse(mouse, height)
            }),
            MainView::Log => {
                self.log.handle_mouse(mouse, height);
                AppCommand::Continue
            }
        }
    }

    fn forward_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        match self.main_view() {
            // A lane has no preview: Shift+J/K scroll its log instead.
            MainView::Log => {
                if matches!(key, KeyCode::Char('J' | 'K')) {
                    self.log.handle_key(key, height);
                }
                AppCommand::Continue
            }
            MainView::Commit => self.preview().map_or(AppCommand::Continue, |preview| {
                preview.handle_key(key, height)
            }),
        }
    }
}

/// The branches section of the Status panel: the tree.
impl Section for History {
    fn list_rows(&self) -> usize {
        self.tree.as_ref().map_or(1, |tree| tree.len().max(1))
    }

    fn draw_list(&mut self, frame: &mut Frame<'_>, list: status::ListArea, theme: &Theme) {
        self.list_body = list.body;
        let (rows, highlight) = self.tree_rows(theme);
        let area = ListArea {
            body: list.body,
            scrollbar_x: list.scrollbar_x,
            highlight: highlight && list.cursor_here,
            focused: list.focused,
        };
        draw_rows(frame, area, rows, &mut self.branch_cursor, theme);
    }

    /// The author and age of the selected commit, after `files` while
    /// the files show.
    fn footer(&self, theme: &Theme) -> Option<Line<'static>> {
        let commit = self
            .selected_commit()
            .map(|c| commit_footer(c, self.now, theme));
        if !self.show_files {
            return commit;
        }
        let flag = Style::default()
            .fg(rgb_to_color(theme.border_active))
            .add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(" files", flag)];
        spans.extend(commit.map_or_else(|| vec![Span::raw(" ")], |line| line.spans));
        Some(Line::from(spans))
    }

    fn has_selectable(&self) -> bool {
        self.tree
            .as_ref()
            .is_ok_and(|tree| (0..tree.len()).any(|row| tree.is_selectable(row)))
    }

    fn at_edge(&self, down: bool) -> bool {
        let row = self.branch_cursor.selected;
        self.tree.as_ref().map_or(true, |tree| {
            if down {
                !tree.has_selectable_after(row)
            } else {
                !tree.has_selectable_before(row)
            }
        })
    }

    fn enter(&mut self, from_top: bool, _height: usize) {
        if let Ok(tree) = &self.tree {
            let start = if from_top { 0 } else { tree.len() };
            self.branch_cursor.selected = tree.snap(start, from_top);
            self.log.reset();
        }
    }
}

impl Panel for History {
    fn label(&self) -> String {
        match (self.screen, &self.commits) {
            (Screen::Commits, Some(list)) => format!("Commits ({})", list.branch.name),
            _ => "Branches".to_string(),
        }
    }

    fn draw_side(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: Line<'static>,
        focused: bool,
        theme: &Theme,
    ) {
        match self.screen {
            Screen::Branches => {
                let body = pane::draw(frame, area, pane::Chrome::new(title, focused), theme);
                let list = status::ListArea {
                    body,
                    scrollbar_x: area.right().saturating_sub(1),
                    cursor_here: true,
                    focused,
                };
                self.draw_list(frame, list, theme);
            }
            Screen::Commits => self.draw_commits(frame, area, title, focused, theme),
        }
    }

    fn draw_main(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        focused: bool,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        self.main_rect = area;
        match self.main_view() {
            MainView::Log => self.draw_branch_log(frame, area, focused, theme, budget),
            MainView::Commit => self.draw_commit_diff(frame, area, focused, theme, budget),
        }
        if let Some(popup) = self.reword.as_mut() {
            popup.draw(frame, area, theme);
        }
        if let Some(popup) = self.command.as_ref() {
            popup.draw(frame, area, theme);
        }
        if let Some(popup) = self.move_popup.as_ref() {
            popup.draw(frame, area, theme);
        }
    }

    fn focus_main(&mut self, main: bool) {
        self.main_focused = main;
    }

    fn main_focused(&self) -> bool {
        self.main_focused
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        if self.command.is_some() {
            return self.command_key(key);
        }
        if self.move_popup.is_some() {
            return self.move_key(key);
        }
        if self.reword.is_some() {
            return self.reword_key(KeyEvent::from(key));
        }
        if self.captures_text_input() {
            return self.forward_key(key, height);
        }
        if self.main_focused {
            return match self.main_view() {
                MainView::Log => {
                    self.log.handle_key(key, height);
                    AppCommand::Continue
                }
                MainView::Commit => self.forward_key(key, height),
            };
        }
        match key {
            KeyCode::Esc => self.screen = Screen::Branches,
            KeyCode::Enter => self.open_selected(),
            KeyCode::Char('r') => self.open_reword(),
            KeyCode::Char('m') => self.open_lane_action(),
            KeyCode::Char('d') => self.open_removal(),
            KeyCode::Char('o') => self.open_pull_request(),
            KeyCode::Char('z') => self.toggle_files(),
            // Shift+J/K scroll the preview, as they scroll the diff from
            // the Files panel.
            KeyCode::Char('J' | 'K') => return self.forward_key(key, height),
            _ => self.move_list(key, height),
        }
        AppCommand::Continue
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        if self.reword.is_some() {
            return self.reword_key(key);
        }
        if self.main_focused && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.preview().map_or(AppCommand::Continue, |preview| {
                preview.handle_key_event(key, height)
            });
        }
        self.handle_key(key.code, height)
    }

    fn escape(&mut self) -> bool {
        self.main_focused && self.preview().is_some_and(Panel::escape)
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        let double = self.double_click.press(&mouse);
        let position = Position::new(mouse.column, mouse.row);
        let in_main = self.main_rect.contains(position);
        if in_main {
            return self.main_mouse(mouse, height);
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.click_row(mouse.row).is_some() && double {
                    self.open_selected();
                }
            }
            MouseEventKind::ScrollDown => self.move_list(KeyCode::Down, height),
            MouseEventKind::ScrollUp => self.move_list(KeyCode::Up, height),
            _ => {}
        }
        AppCommand::Continue
    }

    fn background(&mut self, active: bool) -> BackgroundWork {
        let finished = self.collect_job() | self.collect_opening() | self.collect_files();
        let mut work = self
            .preview()
            .map_or_else(BackgroundWork::default, |preview| {
                preview.background(active)
            });
        work.changed |= finished;
        work.pending |= self.job.is_some() || self.file_loader.pending();
        work
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        let rewords = self.reword_commit().is_some() || self.selected_lane().is_some();
        if key == KeyCode::Char('r') && !self.main_focused && rewords {
            return true;
        }
        let on_lane = !self.main_focused && self.selected_lane().is_some();
        if matches!(key, KeyCode::Char('m' | 'd')) && on_lane {
            return true;
        }
        let opens = self.selected_pull_request().is_some();
        if key == KeyCode::Char('o') && !self.main_focused && opens {
            return true;
        }
        if key == KeyCode::Char('z') && self.toggles_files() {
            return true;
        }
        self.preview_ref()
            .filter(|_| self.main_focused)
            .is_some_and(|preview| preview.reserves_key(key))
    }

    fn captures_text_input(&self) -> bool {
        self.reword.is_some()
            || self.command.is_some()
            || self.move_popup.is_some()
            || self.preview_ref().is_some_and(Panel::captures_text_input)
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        if let Some(preview) = self.preview() {
            preview.report_copy(result);
        }
    }

    fn report_edit(&mut self, result: Result<(), String>) {
        if let Some(popup) = self.reword.as_mut() {
            popup.report_edit(result);
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The header of `pr` for the main view, once its review gave a title.
/// `but` gives no author or branches, so the header leaves them out.
fn pull_request_info(pr: &PullRequest) -> Option<PullRequestInfo> {
    Some(PullRequestInfo {
        number: pr.number,
        title: pr.title.clone()?,
        author: String::new(),
        url: pr.url.clone().unwrap_or_default(),
        base: String::new(),
        head: String::new(),
        body: pr.body.clone().unwrap_or_default(),
    })
}

/// Where a list draws: its rows, its scrollbar's column, whether the
/// cursor's row is highlighted, and whether its pane has focus.
struct ListArea {
    body: Rect,
    scrollbar_x: u16,
    highlight: bool,
    focused: bool,
}

/// Draw `rows` into a list's body, or a muted message in their place,
/// with the cursor's row highlighted across the full width.
fn draw_rows(
    frame: &mut Frame<'_>,
    area: ListArea,
    rows: Result<Vec<Line<'static>>, String>,
    cursor: &mut Cursor,
    theme: &Theme,
) {
    let ListArea {
        body,
        scrollbar_x,
        highlight,
        focused,
    } = area;
    let rows = match rows {
        Ok(rows) => rows,
        Err(message) => {
            let muted = Style::default().fg(rgb_to_color(theme.muted));
            frame.render_widget(Paragraph::new(message).style(muted), body);
            return;
        }
    };
    let height = body.height as usize;
    let width = body.width as usize;
    let visible = cursor.visible(rows.len(), height);
    let selected_bg = Style::default().bg(rgb_to_color(theme.selection_bg));
    let lines: Vec<Line<'static>> = rows[visible.clone()]
        .iter()
        .zip(visible.clone())
        .map(|(row, index)| {
            if index != cursor.selected || !highlight {
                return row.clone();
            }
            let mut row = row.clone().patch_style(selected_bg);
            let pad = width.saturating_sub(row.width());
            row.spans.push(Span::styled(" ".repeat(pad), selected_bg));
            row
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    pane::draw_scrollbar_beside(
        frame,
        body,
        scrollbar_x,
        rows.len(),
        cursor.selected,
        focused,
        theme,
    );
}

/// `  2d * main`: the tip's age, a star on the current branch.
fn branch_row(branch: &Branch, now: i64, theme: &Theme) -> Line<'static> {
    let muted = Style::default().fg(rgb_to_color(theme.muted));
    let (marker, name) = if branch.current {
        (
            "* ",
            Style::default()
                .fg(rgb_to_color(theme.status_added))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("  ", Style::default())
    };
    Line::from(vec![
        Span::styled(format!("{:>3} ", age(now, branch.time)), muted),
        Span::styled(marker, name),
        Span::styled(branch.name.clone(), name),
    ])
}

/// `abc1234  2d subject`.
fn commit_row(commit: &git::Commit, now: i64, theme: &Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("{} ", commit.short_id),
            Style::default().fg(rgb_to_color(theme.status_modified)),
        ),
        Span::styled(
            format!("{:>3} ", age(now, commit.time)),
            Style::default().fg(rgb_to_color(theme.muted)),
        ),
        Span::raw(commit.summary.clone()),
    ])
}

/// `Ada Lovelace · 2d ago`, under the commit list.
fn commit_footer(commit: &git::Commit, now: i64, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {} · {} ago ", commit.author, age(now, commit.time)),
        Style::default().fg(rgb_to_color(theme.muted)),
    ))
}

/// How long ago `time` was at `now`, in the largest whole unit: `45s`,
/// `3m`, `2h`, `4d`, `2w`, `5M`, `1y`. Times after `now` read as `0s`.
fn age(now: i64, time: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let seconds = (now - time).max(0);
    let days = seconds / DAY;
    match seconds {
        s if s < MINUTE => format!("{s}s"),
        s if s < HOUR => format!("{}m", s / MINUTE),
        s if s < DAY => format!("{}h", s / HOUR),
        _ if days < 7 => format!("{days}d"),
        _ if days < 30 => format!("{}w", days / 7),
        _ if days < 365 => format!("{}M", days / 30),
        _ => format!("{}y", days / 365),
    }
}

#[cfg(test)]
mod tests;
