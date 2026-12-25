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
//! [`reword::RewordPopup`] over the main view to edit its message. In a
//! GitButler workspace, `d` on a commit of the branches screen opens
//! [`drop::DropPopup`] to drop it and its changes, and `d` on a branch
//! opens it to delete the branch and its commits. In that commit's
//! review, the workspace opens the same popup through
//! [`History::open_file_drop`] to drop one file's changes from it, then
//! asks to review the rewritten commit. In a GitButler workspace, `m` on
//! an applied lane opens [`merge::MergePopup`]. Once the user confirms,
//! it runs `but merge` on a worker thread, or the `but move` that stacks
//! the lane above another lane or unstacks it. `m` on a commit of an applied
//! lane opens [`move_commit::MovePopup`], which lists the other applied
//! lanes and runs `but move <commit> -b <lane>`.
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
use super::mode::{AppCommand, BackgroundWork, CommandTarget, DrawBudget};
use super::pane;
use super::panel::{Panel, panel_title};
use super::status::{self, Section};
use super::vcs::{Backend, Branch, PullRequest, Vcs, Writer};
use crate::pull_request::PullRequestInfo;

mod cursor;
mod drop;
mod job;
mod log_view;
mod merge;
mod move_commit;
mod reword;
mod tree;

use cursor::Cursor;
use drop::{DropKey, DropPopup};
use job::Job;
use log_view::LogView;
use merge::{MergeKey, MergePopup};
use move_commit::{MoveKey, MovePopup};
use reword::{RewordKey, RewordPopup};
use tree::{Key, Tree};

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
    /// The open popup, which owns every key.
    popup: Option<Popup>,
    /// The command of the merge or the move popup that runs on a worker
    /// thread, until its result comes.
    job: Option<Job>,
}

/// A popup over the main view.
enum Popup {
    Reword(Box<RewordPopup>),
    Drop(Box<DropPopup>),
    Merge(Box<MergePopup>),
    Move(Box<MovePopup>),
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

    /// The branches panel.
    pub(super) fn branches(mut vcs: Vcs) -> Self {
        let tree = vcs.overview().map(Tree::new);
        let mut branch_cursor = Cursor::default();
        if let Ok(tree) = &tree {
            branch_cursor.selected = tree.snap(0, true);
        }
        Self {
            tree,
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
            popup: None,
            job: None,
        }
    }

    /// Re-read branches and commits, keeping each selection on the same
    /// branch or commit when it still exists. An open commit stays open:
    /// a commit never changes.
    pub(super) fn refresh(&mut self) {
        self.now = now();
        let row = self.branch_cursor.selected;
        let key = self.selected_key();
        self.tree = self.vcs.overview().map(Tree::new);
        if let Ok(tree) = &self.tree {
            self.branch_cursor.selected = key
                .and_then(|key| tree.find(&key))
                .unwrap_or_else(|| tree.snap(row, true));
        }
        self.logs.clear();
        if let Some(list) = self.commits.as_mut() {
            if let Some(branch) = self
                .tree
                .as_ref()
                .ok()
                .and_then(|tree| tree.branch(tree.find(&list.key)?))
            {
                list.branch = branch.clone();
            }
            list.refresh(&self.vcs);
        }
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

    /// The commit the main view shows: from the branches screen or from a
    /// branch's commit list.
    fn selected_commit(&self) -> Option<&git::Commit> {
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
            Screen::Branches if self.tree_commit().is_none() => MainView::Log,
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

    /// Draw the branch tree into `area`, its cursor's row highlighted
    /// when `area.highlight` and the row can be selected.
    fn draw_tree(&mut self, frame: &mut Frame<'_>, area: ListArea, theme: &Theme) {
        self.list_body = area.body;
        let (rows, selectable) = self.tree_rows(theme);
        let area = ListArea {
            highlight: area.highlight && selectable,
            ..area
        };
        draw_rows(frame, area, rows, &mut self.branch_cursor, theme);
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
            window: Window::Follow {
                scrollbar_x: area.right().saturating_sub(1),
            },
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

    /// `r`: open the reword popup on the selected commit. Nothing on a
    /// branch row.
    fn open_reword(&mut self) {
        self.popup = self
            .selected_commit()
            .map(|commit| Popup::Reword(Box::new(RewordPopup::open(commit))));
    }

    /// The commit `d` drops: a commit of an applied GitButler stack,
    /// which `but discard` can drop.
    fn droppable_commit(&self) -> Option<&git::Commit> {
        if self.vcs.backend() != Backend::GitButler || self.screen != Screen::Branches {
            return None;
        }
        self.tree_commit()
    }

    /// The branch `d` deletes: a branch row of the branches screen in
    /// GitButler, applied or not. The common base is no such branch.
    fn deletable_branch(&self) -> Option<&Branch> {
        if self.vcs.backend() != Backend::GitButler || self.screen != Screen::Branches {
            return None;
        }
        match self.selected_key()? {
            Key::Branch(_) => self.selected_branch(),
            Key::Commit(_) | Key::Base => None,
        }
    }

    /// `d`: open the drop popup on the deletable branch or the droppable
    /// commit.
    fn open_drop(&mut self) {
        let popup = match self.deletable_branch() {
            Some(branch) => Some(DropPopup::branch(branch)),
            None => self.droppable_commit().map(DropPopup::open),
        };
        self.popup = popup.map(|popup| Popup::Drop(Box::new(popup)));
    }

    /// Whether `d` can drop a file from `commit`: it is the droppable
    /// commit, selected while its review is open.
    pub(super) fn can_drop_from(&self, commit: &git::Commit) -> bool {
        self.droppable_commit().is_some_and(|c| c.id == commit.id)
    }

    /// `d` on a file in `commit`'s review: open the drop popup on
    /// `path`. `false` when `commit` is not droppable.
    pub(super) fn open_file_drop(&mut self, commit: &git::Commit, path: &str) -> bool {
        if !self.can_drop_from(commit) {
            return false;
        }
        self.popup = Some(Popup::Drop(Box::new(DropPopup::file(commit, path))));
        true
    }

    /// The applied GitButler lane of the selected row on the branches
    /// screen, with the number of lanes in its stack.
    fn selected_lane(&self) -> Option<(&Branch, usize)> {
        if self.screen != Screen::Branches {
            return None;
        }
        let tree = self.tree.as_ref().ok()?;
        tree.lane(self.branch_cursor.selected)
            .filter(|(branch, _)| branch.id.is_some())
    }

    /// `m`: open the merge popup on the selected applied lane, which also
    /// offers to stack it above each other applied lane. On a commit of
    /// an applied lane, open the move popup, which lists the other
    /// applied lanes.
    fn open_merge(&mut self) {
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
            self.popup = Some(Popup::Move(Box::new(MovePopup::open(commit, lanes))));
            return;
        }
        let tip = branch.commits.first().map(|tip| tip.commit.id.clone());
        let target = self.vcs.land_target();
        let popup = MergePopup::open(&branch.name, tip.as_deref(), stack_size > 1, lanes, &target);
        self.popup = Some(Popup::Merge(Box::new(popup)));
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
    /// [`Self::show_warning`] says. A failure shows in the popup. Returns
    /// whether a result came.
    fn collect_job(&mut self) -> bool {
        let Some(result) = self.job.as_ref().and_then(Job::poll) else {
            return false;
        };
        self.job = None;
        match result {
            Ok(warning) => {
                let ran = self.popup.take();
                self.refresh();
                if let Some(warning) = warning {
                    self.show_warning(warning, ran);
                }
            }
            Err(error) => match self.popup.as_mut() {
                Some(Popup::Merge(popup)) => popup.fail(error),
                Some(Popup::Move(popup)) => popup.fail(error),
                _ => {}
            },
        }
        true
    }

    /// Show `warning` of a lane move. When the selection is still the
    /// lane that moved, its merge popup opens again, on the branches as
    /// read now, and shows it. Else `ran`, the popup that ran the move,
    /// shows it.
    fn show_warning(&mut self, warning: String, ran: Option<Popup>) {
        let same_lane = match &ran {
            Some(Popup::Merge(popup)) => self
                .selected_lane()
                .is_some_and(|(lane, _)| lane.name == popup.branch()),
            _ => false,
        };
        if same_lane && self.tree_commit().is_none() {
            self.open_merge();
        }
        if self.popup.is_none() {
            self.popup = ran;
        }
        if let Some(Popup::Merge(popup)) = self.popup.as_mut() {
            popup.fail(warning);
        }
    }

    pub(super) fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    /// Draw the open popup centered over `area`.
    pub(super) fn draw_popup(&mut self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        match self.popup.as_mut() {
            Some(Popup::Reword(popup)) => popup.draw(frame, area, theme),
            Some(Popup::Drop(popup)) => popup.draw(frame, area, theme),
            Some(Popup::Merge(popup)) => popup.draw(frame, area, theme),
            Some(Popup::Move(popup)) => popup.draw(frame, area, theme),
            None => {}
        }
    }

    /// A key for the open popup. A reword or a drop re-reads the
    /// branches at once, so the list changes without waiting for the
    /// watcher. A file drop then asks to review the rewritten commit,
    /// which the refresh selects in place of the old one.
    fn popup_key(&mut self, key: KeyEvent) -> AppCommand {
        if self.job.is_some() {
            return AppCommand::Continue;
        }
        let file = matches!(&self.popup, Some(Popup::Drop(popup)) if popup.drops_file());
        let changed = match self.popup.as_mut() {
            None => return AppCommand::Continue,
            Some(Popup::Reword(popup)) => match popup.handle_key(key, &self.vcs) {
                RewordKey::Stay => return AppCommand::Continue,
                RewordKey::Close { saved } => saved,
                RewordKey::Edit(path) => return AppCommand::Edit(path),
            },
            Some(Popup::Drop(popup)) => match popup.handle_key(key, &self.vcs) {
                DropKey::Stay => return AppCommand::Continue,
                DropKey::Close { dropped } => dropped,
            },
            Some(Popup::Merge(popup)) => match popup.handle_key(key.code) {
                MergeKey::Stay => return AppCommand::Continue,
                MergeKey::Close => false,
                MergeKey::Run {
                    branch,
                    tip,
                    action,
                } => {
                    self.start_job(move |writer| action.run(&writer, &branch, tip.as_deref()));
                    return AppCommand::Continue;
                }
            },
            Some(Popup::Move(popup)) => match popup.handle_key(key.code) {
                MoveKey::Stay => return AppCommand::Continue,
                MoveKey::Close => false,
                MoveKey::Run { commit, lane } => {
                    self.start_job(move |writer| writer.move_commit(&commit, &lane).map(|()| None));
                    return AppCommand::Continue;
                }
            },
        };
        self.popup = None;
        if changed {
            self.refresh();
            if file {
                self.review_request = self.tree_commit().cloned().map(Snapshot::Commit);
            }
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
        let area = ListArea {
            body: list.body,
            window: Window::From(list.first),
            highlight: list.cursor_here,
            focused: list.focused,
        };
        self.draw_tree(frame, area, theme);
    }

    fn selected_row(&self) -> usize {
        self.branch_cursor
            .selected
            .min(self.list_rows().saturating_sub(1))
    }

    fn wheel(&mut self, mouse: MouseEvent, height: usize) {
        let key = match mouse.kind {
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => KeyCode::Up,
        };
        self.move_list(key, height);
    }

    fn footer(&self, theme: &Theme) -> Option<Line<'static>> {
        self.tree_commit()
            .map(|c| commit_footer(c, self.now, theme))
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
                let area = ListArea {
                    body,
                    window: Window::Follow {
                        scrollbar_x: area.right().saturating_sub(1),
                    },
                    highlight: true,
                    focused,
                };
                self.draw_tree(frame, area, theme);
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
        self.draw_popup(frame, area, theme);
    }

    fn focus_main(&mut self, main: bool) {
        self.main_focused = main;
    }

    fn main_focused(&self) -> bool {
        self.main_focused
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        if self.popup.is_some() {
            return self.popup_key(KeyEvent::from(key));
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
            KeyCode::Char('d') => self.open_drop(),
            KeyCode::Char('m') => self.open_merge(),
            // Shift+J/K scroll the preview, as they scroll the diff from
            // the Files panel.
            KeyCode::Char('J' | 'K') => return self.forward_key(key, height),
            _ => self.move_list(key, height),
        }
        AppCommand::Continue
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        if self.popup.is_some() {
            return self.popup_key(key);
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
        let finished = self.collect_job();
        let mut work = self
            .preview()
            .map_or_else(BackgroundWork::default, |preview| {
                preview.background(active)
            });
        work.changed |= finished;
        work.pending |= self.job.is_some();
        work
    }

    fn command_target(&self) -> Option<CommandTarget> {
        self.preview_ref()
            .filter(|_| self.main_focused)?
            .command_target()
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        if !self.main_focused {
            let selection_key = match key {
                KeyCode::Char('r') => self.selected_commit().is_some(),
                KeyCode::Char('d') => {
                    self.droppable_commit().is_some() || self.deletable_branch().is_some()
                }
                KeyCode::Char('m') => self.selected_lane().is_some(),
                _ => false,
            };
            if selection_key {
                return true;
            }
        }
        self.preview_ref()
            .filter(|_| self.main_focused)
            .is_some_and(|preview| preview.reserves_key(key))
    }

    fn captures_text_input(&self) -> bool {
        self.popup.is_some() || self.preview_ref().is_some_and(Panel::captures_text_input)
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        if let Some(preview) = self.preview() {
            preview.report_copy(result);
        }
    }

    fn report_command(&mut self, result: Result<(), String>) {
        if let Some(preview) = self.preview() {
            preview.report_command(result);
        }
    }

    fn report_edit(&mut self, result: Result<(), String>) {
        if let Some(Popup::Reword(popup)) = self.popup.as_mut() {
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

/// Where a list draws: its rows, which of them it shows, whether the
/// cursor's row is highlighted, and whether its pane has focus.
struct ListArea {
    body: Rect,
    window: Window,
    highlight: bool,
    focused: bool,
}

/// Which rows of a list show.
enum Window {
    /// Scroll to keep the cursor in view, with a scrollbar in column
    /// `scrollbar_x`.
    Follow { scrollbar_x: u16 },
    /// The rows from this one on, for a parent that scrolls the list and
    /// draws the scrollbar.
    From(usize),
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
        window,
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
    let visible = match window {
        Window::Follow { .. } => cursor.visible(rows.len(), height),
        Window::From(first) => cursor.window(first, rows.len(), height),
    };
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
    if let Window::Follow { scrollbar_x } = window {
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
mod tests {
    use super::age;

    #[test]
    fn ages_read_in_the_largest_whole_unit() {
        assert_eq!(age(1_000, 1_000), "0s");
        assert_eq!(age(1_059, 1_000), "59s");
        assert_eq!(age(1_000 + 60, 1_000), "1m");
        assert_eq!(age(1_000 + 2 * 3600, 1_000), "2h");
        assert_eq!(age(1_000 + 3 * 86_400, 1_000), "3d");
        assert_eq!(age(1_000 + 14 * 86_400, 1_000), "2w");
        assert_eq!(age(1_000 + 60 * 86_400, 1_000), "2M");
        assert_eq!(age(1_000 + 800 * 86_400, 1_000), "2y");
        // A commit from the future (clock skew) reads as now.
        assert_eq!(age(1_000, 2_000), "0s");
    }
}
