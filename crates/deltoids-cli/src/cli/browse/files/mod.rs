//! Files mode: the working-tree view of the unified TUI.
//!
//! Discovers the repository and shows its local working-tree changes
//! against `HEAD`. The working tree is watched and re-diffed on
//! change. Not-a-repo and a clean tree both degrade to an empty
//! "No local changes." state, so the TUI still opens.
//!
//! A working-tree diff is a snapshot of a moving target, so both the
//! startup build and every reload can lose a race with on-disk churn.
//! Neither is fatal:
//!
//! - **Reload** keeps the current view on a failed tick (see
//!   [`reload::ReloadOutcome`]); explicit retries recover it, so it
//!   self-heals.
//! - **Startup** inside a repo shows a neutral "Loading…" state and
//!   builds a normal, reloadable mode: the first successful tick promotes
//!   it to a live diff. Only a failure that persists past a short window
//!   degrades to the static error state, so a real error never hides
//!   behind an endless spinner.
//!
//! Layout: a file-tree sidebar (left column) and the deltoids diff
//! renderer (right). Selecting a file scrolls the diff to it. The diff
//! shows one staging column at a time: staged (HEAD → index) or unstaged
//! (index → worktree). When the selection has both, `s` switches between
//! them; [`stage_panes`] decides which column shows which files.
//!
//! ## Module layout
//!
//! Split by change axis. This file is the mode adapter: it owns the
//! mode's state, its key/mouse handling, its render, and its live
//! reload, and implements [`super::mode::Mode`]. Each pane owns its
//! vertical slice:
//!
//! - [`model`]: the data axis: parse/resolve/diff.
//! - [`diff_pane`]: the diff pane's state, scroll math, keys, render.
//! - [`stage_panes`]: which staging column the diff shows, with which files.
//! - [`sidebar_pane`]: the sidebar's build, keys, render, footer.
//! - [`reload`]: the working-tree watcher and in-place rebuild.

use crate::cli::browse::watch::{ChangeReceiver, ChangeWatcher, path_warrants_reload};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use deltoids::{Diff, LineKind, Theme, git};

use crate::cli::browse::scroll::{SCROLL_STEP_LARGE, ScrollDir, ScrollKind, WheelScroll};
use crate::sidebar::{Root, Sidebar, display_path};

use super::comment_view::render_comment_editor;
use super::comments::{CommentAnchor, CommentStore, reanchor, review_text};
use super::diff_cursor::Opens;
use super::double_click::DoubleClick;
use super::mode::{AppCommand, BackgroundWork, DrawBudget, Mode, Viewport};
use super::pane;
use super::panel;
use super::status::{ListArea, Section};
use super::vcs::{Backend, PendingDiscard, Vcs};

mod action_menu;
#[cfg(test)]
mod definitions_tests;
mod definitions_view;
mod diff_pane;
mod hover;
#[cfg(test)]
mod interaction_tests;
mod model;
mod navigate;
#[cfg(test)]
mod navigation_tests;
mod overview;
#[cfg(test)]
mod performance_tests;
mod pr_header;
mod reload;
mod render;
mod review;
#[cfg(test)]
mod review_tests;
mod reviewed;
mod sidebar_pane;
mod snapshot;
mod stage_panes;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod theme_tests;

use crate::pull_request::PullRequestInfo;
use diff_pane::{DiffPane, Header, HunkLabels, SCROLL_STEP_SMALL};
#[cfg(test)]
use model::build_model;
use model::{Column, Model};
pub(super) use pr_header::lines as pull_request_header;
use reload::{Patches, ReloadOutcome, reload_working_tree};
pub(super) use reviewed::ReviewMarks;
use sidebar_pane::build_sidebar;
pub(super) use snapshot::{Snapshot, SnapshotPanel, pull_request_label};
use stage_panes::{PaneSpec, PaneTitle, StagePanes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Focus {
    Sidebar,
    Diff,
}

/// What a finished stage or discard job hands back.
enum ActionOutcome {
    /// The write ran; the status-line message.
    Applied(String),
    /// A discard read its selection and waits for the user's choice.
    Choose(PendingDiscard),
}

/// What the diff pane shows for the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    /// The selection's diffs.
    Diffs,
    /// A directory's summary (a commit's, for an empty path).
    Summary(String),
    /// A file's changed definitions.
    Definitions,
}

/// Whether the diff pane is being browsed or a comment is being typed.
#[derive(Debug)]
enum InputState {
    Normal,
    Discarding {
        menu: action_menu::DiscardMenu,
        selected: usize,
    },
    /// The comment editor is open on `anchor`, holding the text so far
    /// plus the line it annotates. The snapshot is taken when the editor
    /// opens, so saving still works when the working tree changes
    /// underneath while the reviewer types.
    Commenting {
        anchor: CommentAnchor,
        line: (String, LineKind),
        buffer: String,
    },
}

/// How long a repo-backed startup may stay in the "Loading…" state before
/// a still-failing snapshot read degrades to the static error screen. A
/// transient read failure clears well within this window; only a
/// persistent one keeps failing past it.
const STARTUP_LOADING_TIMEOUT: Duration = Duration::from_secs(1);

/// Files-mode state plus the data it renders. Owns the model, the repo
/// (for blob resolution and reload), and the reload bookkeeping; the
/// shell owns sidebar width, help, and the divider.
pub(super) struct FilesMode {
    /// Diff pane of the staged column (HEAD → index).
    staged: DiffPane,
    /// Diff pane of the unstaged column (index → worktree); also the only
    /// pane when there is no staging information.
    unstaged: DiffPane,
    /// File indices in sidebar (display) order.
    display_order: Vec<usize>,
    /// Which files each column's pane lists. Rebuilt with the model and
    /// whenever staging columns change.
    panes: StagePanes,
    /// The column to show when the selection has both; `s` switches it.
    column: Column,
    /// Sidebar pane state: rows, selection, scroll.
    sidebar: Sidebar,
    /// Currently-focused pane within this mode.
    focus: Focus,
    /// Last-drawn pane rects, used for mouse hit-testing.
    sidebar_rect: Rect,
    /// The sidebar's rows at the last draw.
    sidebar_body: Rect,
    diff_rect: Rect,
    /// Translates fanned-out mouse-wheel events into proportional motion.
    wheel: WheelScroll<Focus>,
    /// Session-only review comments on the working-tree diff. Survives
    /// reloads: anchors are line-based, not index-based.
    comments: CommentStore,
    input: InputState,
    /// Transient diff-pane footer message (copy feedback).
    status: Option<String>,
    /// The owned data: resolved files plus their diffs.
    model: Model,
    /// The repository (for blob resolution, reload, and writes), if any.
    vcs: Option<Vcs>,
    /// True while a repo-backed startup is still resolving its first diff
    /// (the initial build lost a race): the pane shows "Loading…" and the
    /// first successful reload promotes it to a live view. `loading_since`
    /// bounds how long this may persist before degrading to a static
    /// error.
    startup_pending: bool,
    /// When the startup "Loading…" state began, used to bound it: a
    /// failure past [`STARTUP_LOADING_TIMEOUT`] degrades to a static error
    /// rather than spinning forever. `None` once resolved or never
    /// pending.
    loading_since: Option<Instant>,
    /// The patches the current model was built from; event-driven reloads
    /// compare fresh output against these and check sidebar staging status.
    last_input: Patches,
    /// Keeps the bounded filesystem watcher alive for the session.
    _watcher: Option<ChangeWatcher>,
    reload_failed: bool,
    action_job: Option<std::sync::mpsc::Receiver<Result<ActionOutcome, String>>>,
    refresh_requested: bool,
    review: review::Review,
    guidance: review::Guidance,
    /// Hide files and collapse hunks that Jev judged low value.
    hide_low: bool,
    /// Files marked reviewed (`v`), hidden unless shown (`V`).
    reviewed: reviewed::ReviewedFiles,
    /// Sidebar title: "Files" for the working tree, the commit otherwise.
    label: String,
    /// A commit snapshot: no staging or discard actions.
    read_only: bool,
    /// The commits a snapshot shows, newest first, for its header.
    commits: Vec<git::Commit>,
    /// The pull request a snapshot shows, atop its header.
    pull_request: Option<PullRequestInfo>,
    /// Show the whole snapshot: the commits' header and every file,
    /// whatever the sidebar selects.
    whole: bool,
    /// A selected file shows what its change did to its definitions
    /// instead of its diff (`o`).
    file_definitions: bool,
    /// A selected directory or commit shows its files' diffs instead of
    /// their summary (`o`).
    summary_diffs: bool,
    /// Go to definition, callers, jumps, and visited files.
    nav: navigate::Navigation,
    /// Tells a double click on the diff pane from two single ones.
    diff_clicks: DoubleClick,
}

impl FilesMode {
    /// Build the mode from the discovered repo's working tree, always
    /// yielding a renderable mode. Not-a-repo and a clean tree render the
    /// empty "No local changes." state; a repo-backed build that loses a
    /// race renders a neutral, reloadable "Loading…" state that self-heals
    /// on the first successful tick. `initial_diff_width` seeds the diff
    /// cache for the first frame.
    pub(super) fn discover(theme: &Theme, initial_diff_width: usize, backend: Backend) -> Self {
        Self::discover_at(
            std::path::Path::new("."),
            theme,
            initial_diff_width,
            backend,
        )
    }

    /// [`Self::discover`] from the repository enclosing `path`.
    pub(super) fn discover_at(
        path: &std::path::Path,
        theme: &Theme,
        initial_diff_width: usize,
        backend: Backend,
    ) -> Self {
        // Not a repo: degrade to the static empty state so the TUI still
        // opens.
        let Some(vcs) = Vcs::discover_at(path).map(|vcs| vcs.with_backend(backend)) else {
            return Self::empty(theme, initial_diff_width);
        };
        let servers = vcs
            .repo()
            .workdir()
            .map(|root| (crate::lsp::Lsp::discover(root), root.to_path_buf()));
        // Watch before the snapshot so edits during the build stay pending.
        let files = servers.as_ref().map(|(lsp, _)| lsp.file_events());
        let watcher = ChangeWatcher::start(vcs.repo(), files).ok().flatten();
        let mut mode = match Self::try_model(&vcs) {
            Ok((input, model)) => Self::new(model, input, Some(vcs), theme, initial_diff_width),
            // The snapshot read failed. Rather than a static error screen,
            // open a reloadable "Loading…" mode; explicit retries and the
            // first successful tick promote it to a live diff.
            Err(_) => Self::loading(vcs, theme, initial_diff_width),
        };
        mode._watcher = watcher;
        mode.attach_servers(servers);
        mode.review = review::Review::from_env();
        mode.start_review();
        mode
    }

    /// Draw only the diff pane into `right`. A history list shows this
    /// as the preview of the selected commit beside its own left column.
    pub(super) fn draw_diff(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        right: Rect,
        theme: &Theme,
        budget: DrawBudget,
        focused: bool,
    ) {
        self.diff_rect = right;
        let width = super::diff_scrollbar::body_area(right).width as usize;
        self.assemble_shown(width, theme, budget);
        let spec = self.panes.view(self.selection(), self.column);
        let shown_files: Vec<usize> = spec
            .range
            .clone()
            .map(|range| spec.order[range].to_vec())
            .unwrap_or_default();
        let title = spec.title;
        let pane = match spec.column {
            Column::Staged => &mut self.staged,
            Column::Unstaged => &mut self.unstaged,
        };
        pane.settle(right);
        let current = pane.current_file(&self.model, right);
        let status = navigate::footer(&self.nav).or(self.status.clone());
        let heading = match self.shown_view() {
            Shown::Summary(directory) if directory.is_empty() => None,
            Shown::Summary(directory) => Some(diff_pane::directory_heading(
                &directory,
                title,
                right.width as usize,
                theme,
            )),
            Shown::Definitions => self.sidebar.selected_file_index().map(|index| {
                diff_pane::definitions_heading(
                    &self.model,
                    index,
                    title,
                    right.width as usize,
                    theme,
                )
            }),
            Shown::Diffs => current.map(|index| {
                let budget = (right.width as usize)
                    .saturating_sub(navigate::border_badge_width(self, index, theme));
                diff_pane::file_heading(&self.model, index, title, budget, theme)
            }),
        };
        let badge = match (self.shown_view(), current) {
            (Shown::Diffs, Some(index)) => navigate::border_badge(self, index, theme),
            _ => Vec::new(),
        };
        let pane = match spec.column {
            Column::Staged => &mut self.staged,
            Column::Unstaged => &mut self.unstaged,
        };
        pane.set_heading(heading, badge);
        pane.render(frame, right, focused, theme, status.as_deref());
        navigate::observe(self, &shown_files);
        navigate::draw(self, frame, right, focused, theme);

        if let InputState::Commenting { anchor, buffer, .. } = &self.input {
            let label = format!("{}:{}", anchor.path, anchor.line);
            render_comment_editor(frame, right, &label, buffer, theme);
        }
        if let InputState::Discarding { menu, selected } = &self.input {
            action_menu::draw(frame, menu, *selected, theme);
        }
    }

    /// The language servers and the workdir they serve, for the other
    /// views of this repository to share.
    pub(super) fn servers(&self) -> Option<(crate::lsp::Lsp, PathBuf)> {
        self.nav.servers()
    }

    /// Let the language servers handle what they were sent, so they keep
    /// up with edits while nothing else asks them anything.
    pub(super) fn poll_servers(&self) {
        self.nav.poll();
    }

    /// Navigate with `servers`, shared with another view of the same
    /// repository.
    pub(super) fn attach_servers(&mut self, servers: Option<(crate::lsp::Lsp, PathBuf)>) {
        if let Some((lsp, root)) = servers {
            self.nav = navigate::Navigation::new(Some(lsp), Some(root));
        }
    }

    /// The session's reviewed marks, to share with another view.
    pub(super) fn review_marks(&self) -> ReviewMarks {
        self.reviewed.marks()
    }

    /// Mark files reviewed with `marks`, shared with another view.
    pub(super) fn attach_review_marks(&mut self, marks: ReviewMarks) {
        self.reviewed = reviewed::ReviewedFiles::new(marks);
        if self.reviewed.any(&self.model) {
            self.rebuild_sidebar(self.sidebar_body.height as usize);
        }
    }

    /// The workdir-relative path of the file under the selection: the
    /// selected file, or the first one under a selected directory. `None`
    /// on the root row or without files.
    pub(super) fn selected_file(&self) -> Option<&str> {
        let idx = self.sidebar.nearest_file_index()?;
        Some(crate::sidebar::display_path(
            &self.model.files.get(idx)?.file,
        ))
    }

    /// Where the working tree's repository lives, for opening it again
    /// (history reads it on its own handle). `None` without a repo.
    pub(super) fn repo_dir(&self) -> Option<PathBuf> {
        self.vcs.as_ref().map(Vcs::repo_dir)
    }

    /// The mode the working tree's repository runs in. `None` without a
    /// repo.
    pub(super) fn backend(&self) -> Option<Backend> {
        self.vcs.as_ref().map(Vcs::backend)
    }

    /// A note after the changes section's `[uncommitted]` header when it
    /// lists no files: why not.
    pub(super) fn section_note(&self) -> Option<&'static str> {
        if self.startup_pending {
            Some("(loading…)")
        } else if self.unstaged.shows_error() {
            Some("(failed to read)")
        } else if self.model.files.is_empty() {
            Some("(no changes)")
        } else if self.all_reviewed() {
            Some("(all reviewed)")
        } else {
            None
        }
    }

    /// `✓ N` while N reviewed files are hidden, then the filter badge
    /// while low-value files are hidden.
    pub(super) fn section_badges(&self, theme: &Theme) -> Vec<ratatui::text::Span<'static>> {
        use ratatui::style::Style;
        use ratatui::text::Span;

        let mut badges = Vec::new();
        let reviewed = self.reviewed.hidden_count(&self.model);
        if reviewed > 0 {
            badges.push(Span::styled(
                format!("\u{2713} {reviewed}"),
                Style::default().fg(deltoids::render_tui::rgb_to_color(theme.muted)),
            ));
        }
        if self.hide_low {
            if !badges.is_empty() {
                badges.push(Span::raw(" "));
            }
            badges.push(panel::filter_flag(theme));
        }
        badges
    }

    /// Whether every changed file is hidden as reviewed.
    fn all_reviewed(&self) -> bool {
        let changed = self.model.changed_files();
        changed > 0 && self.reviewed.hidden_count(&self.model) == changed
    }

    /// Whether there is nothing to show: no changes, no repository, and
    /// neither a startup still loading nor a build error.
    pub(super) fn is_clean(&self) -> bool {
        self.model.files.is_empty() && !self.startup_pending && !self.unstaged.shows_error()
    }

    /// Compute the working-tree diff and its model, or an error when the
    /// snapshot read fails.
    fn try_model(vcs: &Vcs) -> Result<(Patches, Model), String> {
        let working = vcs.working_tree()?;
        let model = model::build_working_model(&working, vcs.repo());
        Ok((Patches::of(&working.snapshot), model))
    }

    /// A cheap empty Files mode: no repo, no diff, static. Used as the
    /// startup placeholder for the inactive mode and as the not-a-repo
    /// fallback.
    pub(super) fn empty(theme: &Theme, width: usize) -> Self {
        Self::new(Model::empty(), Patches::default(), None, theme, width)
    }

    /// A reloadable Files mode that shows a neutral "Loading…" state while
    /// a repo-backed startup resolves its first diff. It holds the repo
    /// and an empty model with a sentinel `last_input`, so the ordinary
    /// reload path rebuilds it into a live view on the first stable tick;
    /// [`FilesMode::reload`] promotes it out of Loading, or degrades it to
    /// the static error state once failures persist past
    /// [`STARTUP_LOADING_TIMEOUT`].
    fn loading(vcs: Vcs, theme: &Theme, width: usize) -> Self {
        let mut mode = Self::new(Model::empty(), Patches::default(), Some(vcs), theme, width);
        mode.startup_pending = true;
        mode.loading_since = Some(Instant::now());
        mode.unstaged.set_empty_loading();
        mode
    }

    /// A Files mode that shows a build-error message instead of the empty
    /// state. Holds no repo and is static: reserved for a genuinely
    /// non-recoverable failure (and the startup Loading guard, which
    /// degrades to it once a build error persists past the loading
    /// window), so this mode is never watched or reloaded.
    pub(super) fn error(theme: &Theme, width: usize, message: String) -> Self {
        let mut mode = Self::new(Model::empty(), Patches::default(), None, theme, width);
        mode.unstaged.set_empty_error(message);
        mode
    }

    fn new(model: Model, input: Patches, vcs: Option<Vcs>, theme: &Theme, width: usize) -> Self {
        let sidebar = build_sidebar(&model, theme);
        let display_order = sidebar.display_order();
        let panes = StagePanes::new(&model, &display_order);
        let mut mode = Self {
            staged: DiffPane::new(Column::Staged, width),
            unstaged: DiffPane::new(Column::Unstaged, width),
            display_order,
            panes,
            column: Column::Unstaged,
            sidebar,
            focus: Focus::Sidebar,
            sidebar_rect: Rect::default(),
            sidebar_body: Rect::default(),
            diff_rect: Rect::default(),
            wheel: WheelScroll::new(),
            comments: CommentStore::default(),
            input: InputState::Normal,
            status: None,
            model,
            vcs,
            startup_pending: false,
            loading_since: None,
            last_input: input,
            _watcher: None,
            reload_failed: false,
            action_job: None,
            refresh_requested: false,
            review: review::Review::default(),
            guidance: review::Guidance::default(),
            hide_low: false,
            reviewed: reviewed::ReviewedFiles::default(),
            label: "Files".to_string(),
            read_only: false,
            commits: Vec::new(),
            pull_request: None,
            whole: false,
            file_definitions: false,
            summary_diffs: false,
            nav: navigate::Navigation::new(None, None),
            diff_clicks: DoubleClick::default(),
        };
        mode.start_review();
        mode
    }

    fn pane(&self, column: Column) -> &DiffPane {
        match column {
            Column::Staged => &self.staged,
            Column::Unstaged => &self.unstaged,
        }
    }

    fn pane_mut(&mut self, column: Column) -> &mut DiffPane {
        match column {
            Column::Staged => &mut self.staged,
            Column::Unstaged => &mut self.unstaged,
        }
    }

    /// The pane the current selection shows.
    fn spec(&self) -> PaneSpec<'_> {
        self.panes.view(self.selection(), self.column)
    }

    /// The column the diff pane shows right now.
    fn shown(&self) -> Column {
        self.spec().column
    }

    /// Switch to the other column when the selection has both.
    fn toggle_column(&mut self) {
        if let PaneTitle::Both(shown) = self.spec().title {
            self.column = match shown {
                Column::Staged => Column::Unstaged,
                Column::Unstaged => Column::Staged,
            };
        }
    }

    /// Show the whole snapshot, as `git show` does: the commits' header
    /// above every file's diff. Off, the diff follows the sidebar.
    pub(super) fn show_whole(&mut self, whole: bool) {
        self.whole = whole;
    }

    /// Show `commits` as a snapshot: a root row for `root` tops the file
    /// tree, selected, and while it is selected the diff shows the
    /// commits' header and no files.
    pub(super) fn show_snapshot(&mut self, root: Root, commits: Vec<git::Commit>) {
        self.sidebar.set_root(root);
        self.commits = commits;
    }

    /// Show `info` above the snapshot's commits: the pull request it
    /// reviews.
    pub(super) fn show_pull_request(&mut self, info: PullRequestInfo) {
        self.pull_request = Some(info);
    }

    /// Top both panes with the pull request and the commits' header while
    /// the whole snapshot or the root row shows, and with nothing
    /// otherwise.
    fn sync_header(&mut self) {
        let header = if self.whole || self.sidebar.root_selected() {
            Header {
                pull_request: self.pull_request.clone(),
                commits: self.commits.clone(),
            }
        } else {
            Header::default()
        };
        self.staged.set_header(&header);
        self.unstaged.set_header(&header);
    }

    /// What the diff pane shows for the selection: a directory's or a
    /// commit's summary, a file's definitions, or diffs.
    fn shown_view(&self) -> Shown {
        if self.whole {
            return Shown::Diffs;
        }
        let summary = if self.sidebar.root_selected() {
            Some(String::new())
        } else {
            self.sidebar.selected_directory_path()
        };
        match summary {
            Some(_) if self.summary_diffs => Shown::Diffs,
            Some(directory) => Shown::Summary(directory),
            None if self.file_definitions => Shown::Definitions,
            None => Shown::Diffs,
        }
    }

    /// Switch what the pane shows for the selection: a file's diff and its
    /// definitions, or a summary and its files' diffs.
    fn toggle_view(&mut self) {
        match self.shown_view() {
            Shown::Summary(_) => self.summary_diffs = true,
            Shown::Definitions => self.file_definitions = false,
            Shown::Diffs if self.sidebar.selected_file_index().is_some() => {
                self.file_definitions = true;
            }
            Shown::Diffs => self.summary_diffs = false,
        }
        self.snap_diff_to_selected_file();
    }

    /// Open a summary or definitions row: its file's diff, at its line.
    /// No hunk shows an unchanged definition, so the nearest one grows to
    /// show it, as `z` would.
    fn open(&mut self, opens: Opens, height: usize) {
        let Some(index) = self.model.index_of(&opens.path) else {
            return;
        };
        self.file_definitions = false;
        if let Some(at) = &opens.at {
            self.reveal(index, at);
        }
        self.open_file(index, opens.at, height);
    }

    /// Grow file `index`'s diff in the shown column until a hunk shows
    /// `at`, a line of its new side. Nothing changes when one already does.
    fn reveal(&mut self, index: usize, at: &CommentAnchor) {
        let column = self.shown();
        if at.side != self.model.view(index, column).numbering.new {
            return;
        }
        if self
            .model
            .reshape(index, column, |diff| diff.reveal(at.line))
        {
            self.staged.cache.refresh(index);
            self.unstaged.cache.refresh(index);
            self.status = Some("opened like z, x folds it".to_string());
        }
    }

    /// Assemble the shown pane for this frame: a summary, a file's
    /// definitions, or the selection's diffs.
    fn assemble_shown(&mut self, width: usize, theme: &Theme, budget: DrawBudget) {
        self.sync_header();
        let shown = self.shown_view();
        let spec = self.panes.view(self.selection(), self.column);
        let pane = match spec.column {
            Column::Staged => &mut self.staged,
            Column::Unstaged => &mut self.unstaged,
        };
        let column = spec.column;
        let (model, review) = (&self.model, &self.review);
        let lookup = |file: usize, hunk: usize| review.hunk_label(model, column, file, hunk);
        let labels = HunkLabels {
            revision: self.review.revision(),
            lookup: &lookup,
            hide_low: self.hide_low,
        };
        let files: Vec<usize> = spec
            .range
            .clone()
            .map(|range| spec.order[range].to_vec())
            .unwrap_or_default();
        let summary = |directory| overview::Selection {
            directory,
            column,
            files: &files,
            notes: &self.guidance.rows,
            comments: &self.comments,
        };
        match &shown {
            Shown::Summary(directory) => {
                let selection = summary(directory);
                pane.assemble_definitions(&spec, model, &selection, true, width, theme, &labels);
            }
            Shown::Definitions => {
                let selection = summary("");
                pane.assemble_definitions(&spec, model, &selection, false, width, theme, &labels);
            }
            Shown::Diffs => {
                pane.assemble_window(&spec, model, width, theme, budget, &self.comments, &labels)
            }
        }
    }

    /// Select file `index` in the sidebar, which shows its diff, with the
    /// cursor on `at` when given.
    fn open_file(&mut self, index: usize, at: Option<CommentAnchor>, height: usize) {
        if !self.sidebar.select_file_index(index, height) {
            return;
        }
        self.snap_diff_to_selected_file();
        if let Some(anchor) = at {
            let column = self.shown();
            self.pane_mut(column).jump_to(anchor, height);
        }
    }

    /// The display-order files the diff shows: every file for the whole
    /// snapshot or its root row.
    fn selection(&self) -> Option<std::ops::Range<usize>> {
        if self.whole || self.sidebar.root_selected() {
            return (!self.display_order.is_empty()).then_some(0..self.display_order.len());
        }
        self.sidebar.selection_display_range()
    }

    fn start_review(&mut self) {
        self.review.request(&self.model);
        self.refresh_guidance();
        self.sidebar.update_notes(&self.guidance.rows);
    }

    fn refresh_guidance(&mut self) {
        self.guidance = self.review.guidance(&self.model);
    }

    fn hidden(&self) -> Vec<bool> {
        let low: &[bool] = if self.hide_low {
            &self.guidance.low
        } else {
            &[]
        };
        let reviewed = self.reviewed.hidden(&self.model);
        (0..low.len().max(reviewed.len()))
            .map(|index| {
                low.get(index).copied().unwrap_or(false)
                    || reviewed.get(index).copied().unwrap_or(false)
            })
            .collect()
    }

    fn rebuild_sidebar(&mut self, height: usize) {
        let root = self.sidebar.root_selected();
        let directory = self.sidebar.selected_directory_path();
        let file = self.sidebar.nearest_file_index();
        let folds = self.sidebar.folds();
        self.sidebar = sidebar_pane::rebuild_sidebar(
            &self.sidebar,
            &self.model,
            &self.hidden(),
            &self.reviewed.marked(&self.model),
        );
        self.sidebar.apply_folds(folds, height);
        let restored = directory
            .as_deref()
            .is_some_and(|path| self.sidebar.select_directory_path(path, height));
        if !root
            && !restored
            && let Some(index) = file
        {
            self.sidebar.select_file_index(index, height);
        }
        self.sidebar.update_notes(&self.guidance.rows);
        self.refresh_panes();
    }

    /// `v`: mark the selection reviewed, or unmark it when it all is.
    /// When that hides the selected file, select its neighbour.
    fn toggle_reviewed(&mut self, height: usize) {
        let targets = self.review_targets();
        if targets.is_empty() {
            return;
        }
        let order = self.display_order.clone();
        let positions: Vec<usize> = order
            .iter()
            .enumerate()
            .filter(|(_, index)| targets.contains(index))
            .map(|(position, _)| position)
            .collect();
        let selected_hidden = self.focus == Focus::Sidebar
            || self
                .sidebar
                .selected_file_index()
                .is_some_and(|index| targets.contains(&index));
        self.reviewed.toggle(&self.model, &targets);
        self.rebuild_sidebar(height);
        let hidden = self.hidden();
        let visible = |index: &&usize| !hidden.get(**index).copied().unwrap_or(false);
        if selected_hidden
            && let (Some(&first), Some(&last)) = (positions.first(), positions.last())
            && targets.iter().any(|&index| !visible(&&index))
        {
            let neighbour = order[last + 1..]
                .iter()
                .find(visible)
                .or_else(|| order[..first].iter().rev().find(visible));
            if let Some(&index) = neighbour {
                self.sidebar.select_file_index(index, height);
                self.refresh_panes();
            }
        }
        self.snap_diff_to_selected_file();
    }

    /// The files `v` acts on: the selected file or directory's files with
    /// the sidebar focused, the file under the diff cursor otherwise.
    fn review_targets(&self) -> Vec<usize> {
        match self.focus {
            Focus::Sidebar if self.sidebar.root_selected() => Vec::new(),
            Focus::Sidebar => self
                .sidebar
                .selection_display_range()
                .map(|range| self.display_order[range].to_vec())
                .unwrap_or_default(),
            Focus::Diff => {
                let column = self.shown();
                self.pane(column)
                    .current_file(&self.model, self.diff_rect)
                    .into_iter()
                    .collect()
            }
        }
    }

    /// `V`: show or hide the reviewed files.
    fn toggle_reviewed_shown(&mut self, height: usize) {
        self.reviewed.set_shown(!self.reviewed.shown());
        self.rebuild_sidebar(height);
        self.snap_diff_to_selected_file();
    }

    fn toggle_hidden(&mut self, height: usize) {
        self.hide_low = !self.hide_low;
        self.rebuild_sidebar(height);
        self.snap_diff_to_selected_file();
    }

    /// Reports whether anything changed on screen.
    fn collect_review(&mut self) -> bool {
        let Some(result) = self.review.collect() else {
            return false;
        };
        self.status = result
            .err()
            .map(|error| format!("Jev unavailable: {error}"));
        self.refresh_guidance();
        if self.hide_low {
            let height = self.sidebar_body.height as usize;
            self.rebuild_sidebar(height);
        } else {
            self.sidebar.update_notes(&self.guidance.rows);
        }
        true
    }

    /// Re-sort files into columns after the model or its staging changed.
    fn refresh_panes(&mut self) {
        self.display_order = self.sidebar.display_order();
        self.panes = StagePanes::new(&self.model, &self.display_order);
        let all_reviewed = self.all_reviewed();
        self.staged.set_all_reviewed(all_reviewed);
        self.unstaged.set_all_reviewed(all_reviewed);
    }

    /// Show `column` and assemble its diff window, as a draw does. Empty
    /// when the selection has no `column` changes.
    #[cfg(test)]
    fn visible_window(
        &mut self,
        column: Column,
        budget: DrawBudget,
    ) -> Vec<ratatui::text::Line<'static>> {
        self.column = column;
        if self.shown() != column {
            return Vec::new();
        }
        loop {
            let width = self.pane(column).cached_width;
            self.assemble(column, width, &Theme::default(), budget);
            let pane = self.pane_mut(column);
            if budget != DrawBudget::Full || !pane.pending() {
                return pane.rows().iter().map(|row| row.line.clone()).collect();
            }
            test_support::wait_for_render(pane);
        }
    }

    /// Assemble `column`'s pane, as a draw does, when the selection shows it.
    #[cfg(test)]
    fn assemble(&mut self, column: Column, width: usize, theme: &Theme, budget: DrawBudget) {
        if self.shown() != column {
            return;
        }
        self.assemble_shown(width, theme, budget);
    }

    /// Assemble the unstaged (or only) diff window.
    #[cfg(test)]
    fn visible_diff_window(&mut self, budget: DrawBudget) -> Vec<ratatui::text::Line<'static>> {
        self.visible_window(Column::Unstaged, budget)
    }

    /// Sync the diff panes' scroll to the top of the selected file's
    /// window (a sidebar move re-derives the window).
    fn snap_diff_to_selected_file(&mut self) {
        self.staged.snap_to_top();
        self.unstaged.snap_to_top();
    }

    /// Fold a [`ReloadOutcome`] into the startup Loading state machine and
    /// report whether the visible content changed (the redraw signal).
    ///
    /// A successful tick (rebuilt or a confirmed-stable tree) promotes a
    /// still-loading startup to its live view. A failed tick keeps the
    /// current view; while loading, it counts against the loading window
    /// and, once the window elapses, degrades to the static error screen so
    /// a persistent error never hides behind an endless "Loading…".
    fn resolve_reload(&mut self, outcome: ReloadOutcome, theme: &Theme, width: usize) -> bool {
        match outcome {
            ReloadOutcome::Rebuilt | ReloadOutcome::StagingUpdated => {
                self.promote_from_loading();
                true
            }
            ReloadOutcome::Unchanged => {
                // A successful diff that matched `last_input`. At startup
                // (`last_input == ""`) this confirms a clean tree, so leave
                // Loading for the "No local changes." state.
                let changed = self.startup_pending;
                self.promote_from_loading();
                changed
            }
            ReloadOutcome::Failed(msg) => {
                // A build error that persists past the loading window is
                // treated as genuine: degrade to the static error screen
                // (repo dropped, no reload). A fresh failure keeps Loading.
                if self.startup_pending && self.loading_window_elapsed() {
                    // The user's notes outlive the view they were made on.
                    let comments = std::mem::take(&mut self.comments);
                    *self = Self::error(theme, width, msg);
                    self.comments = comments;
                    return true;
                }
                false
            }
        }
    }

    /// Whether the startup "Loading…" window has elapsed. A `None`
    /// `loading_since` (not loading) reports elapsed, but the caller only
    /// consults this while `startup_pending`.
    fn loading_window_elapsed(&self) -> bool {
        self.loading_since
            .map(|since| since.elapsed() >= STARTUP_LOADING_TIMEOUT)
            .unwrap_or(true)
    }

    /// Leave the startup "Loading…" state once a tick resolves it. Clears
    /// the pending flag and the loading window and resets the empty-pane
    /// render to the neutral "No local changes." state (irrelevant once
    /// files are present). A no-op when not loading.
    fn promote_from_loading(&mut self) {
        if self.startup_pending {
            self.startup_pending = false;
            self.loading_since = None;
            self.unstaged.clear_empty_state();
        }
    }
}

fn start_stage_all(state: &mut FilesMode) {
    if state.action_job.is_some() {
        return;
    }
    let Some(writer) = state.vcs.as_ref().and_then(Vcs::writer) else {
        state.status = Some("Git actions require a working tree".into());
        return;
    };
    state.status = Some("Updating staging for all files…".into());
    spawn_action(state, move || {
        writer.toggle_stage_all().map(ActionOutcome::Applied)
    });
}

fn start_action(state: &mut FilesMode, stage: bool) {
    let placeholders = Vcs::discard_placeholders(state.vcs.as_ref());
    if !stage {
        state.input = InputState::Discarding {
            selected: placeholders.len(),
            menu: action_menu::DiscardMenu::Checking(placeholders.clone()),
        };
    }
    let unavailable = |state: &mut FilesMode, reason: &str| {
        if !stage {
            state.input = InputState::Discarding {
                selected: placeholders.len(),
                menu: action_menu::DiscardMenu::Unavailable(placeholders.clone(), reason.into()),
            };
        }
    };
    if state.action_job.is_some() {
        unavailable(
            state,
            "A Git action is already running; reopen the menu when it finishes",
        );
        return;
    }
    let Some(range) = state.sidebar.selection_display_range() else {
        unavailable(state, "No files selected");
        return;
    };
    let Some(writer) = state.vcs.as_ref().and_then(Vcs::writer) else {
        let reason = "Git actions require a working tree";
        unavailable(state, reason);
        if stage {
            state.status = Some(reason.into());
        }
        return;
    };
    let targets: std::collections::BTreeSet<_> = range
        .filter_map(|position| {
            state
                .display_order
                .get(position)
                .and_then(|idx| state.model.files.get(*idx))
        })
        .flat_map(|file| [&file.file.old_path, &file.file.new_path])
        .filter(|path| path.as_str() != "/dev/null")
        .map(PathBuf::from)
        .collect();
    state.status = Some(
        if stage {
            "Updating staging…"
        } else {
            "Checking discard…"
        }
        .into(),
    );
    spawn_action(state, move || {
        let targets = targets.into_iter().collect();
        if stage {
            writer.toggle_stage(targets).map(ActionOutcome::Applied)
        } else {
            writer.discard(targets).map(ActionOutcome::Choose)
        }
    });
}

fn spawn_action(
    state: &mut FilesMode,
    action: impl FnOnce() -> Result<ActionOutcome, String> + Send + 'static,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    state.action_job = Some(receiver);
    std::thread::spawn(move || {
        let _ = sender.send(action());
    });
}

fn collect_action(state: &mut FilesMode) -> bool {
    use std::sync::mpsc::TryRecvError;
    let Some(receiver) = &state.action_job else {
        return false;
    };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Err("Git action worker stopped".into()),
    };
    state.action_job = None;
    state.status = None;
    match result {
        Ok(ActionOutcome::Choose(pending)) => {
            if let InputState::Discarding {
                menu: menu @ action_menu::DiscardMenu::Checking(_),
                selected,
            } = &mut state.input
            {
                let choices = pending.choices();
                *selected = choices
                    .iter()
                    .position(|choice| choice.available)
                    .unwrap_or(choices.len());
                *menu = action_menu::DiscardMenu::Ready(pending);
            }
        }
        Ok(ActionOutcome::Applied(message)) => {
            state.status = (!message.is_empty()).then_some(message);
            state.refresh_requested = true;
        }
        Err(message) => {
            if let InputState::Discarding { menu, .. } = &mut state.input
                && let action_menu::DiscardMenu::Checking(placeholders) = menu
            {
                *menu = action_menu::DiscardMenu::Unavailable(
                    std::mem::take(placeholders),
                    message.clone(),
                );
            }
            state.status = Some(format!("Git action failed: {message}"));
            state.refresh_requested = true;
        }
    }
    true
}

fn handle_discard_key(state: &mut FilesMode, key: KeyCode) -> AppCommand {
    let InputState::Discarding { menu, selected } = &mut state.input else {
        return AppCommand::Continue;
    };
    let cancel = menu.choices().len();
    match key {
        KeyCode::Char('j') | KeyCode::Down => *selected = (*selected + 1).min(cancel),
        KeyCode::Char('k') | KeyCode::Up => *selected = selected.saturating_sub(1),
        KeyCode::Esc => state.input = InputState::Normal,
        KeyCode::Enter => {
            let choice = menu.choices().get(*selected);
            if choice.is_some_and(|choice| !choice.available) {
                return AppCommand::Continue;
            }
            let kind = choice.map(|choice| choice.kind);
            let writer = state.vcs.as_ref().and_then(Vcs::writer);
            if let InputState::Discarding {
                menu: action_menu::DiscardMenu::Ready(pending),
                ..
            } = std::mem::replace(&mut state.input, InputState::Normal)
                && let Some(kind) = kind
                && let Some(writer) = writer
            {
                state.status = Some("Discarding changes…".into());
                spawn_action(state, move || {
                    writer
                        .complete_discard(pending, kind)
                        .map(ActionOutcome::Applied)
                });
            }
        }
        _ => {}
    }
    AppCommand::Continue
}

/// `o` switches what the diff pane shows (see [`FilesMode::toggle_view`]);
/// `Enter` on a summary or definitions row opens it. Reports whether it
/// took the key.
fn handle_view_key(state: &mut FilesMode, key: KeyCode, height: usize) -> bool {
    if key == KeyCode::Char('o') {
        state.toggle_view();
        return true;
    }
    let opens = (key == KeyCode::Enter && state.focus == Focus::Diff)
        .then(|| state.pane(state.shown()).cursor_opens().cloned())
        .flatten();
    let Some(opens) = opens else {
        return false;
    };
    state.open(opens, height);
    true
}

/// `f` hides low-value files and hunks; `v`/`V` mark files reviewed
/// or show them. Reports whether `key` was one of them.
fn handle_filter_key(state: &mut FilesMode, key: KeyCode, height: usize) -> bool {
    match key {
        KeyCode::Char('f') => state.toggle_hidden(height),
        KeyCode::Char('v') => state.toggle_reviewed(height),
        KeyCode::Char('V') => state.toggle_reviewed_shown(height),
        _ => return false,
    }
    true
}

/// Handle a mode-internal key (the shell strips global bindings first).
/// Any key but `Esc` closes the hover popup before it acts.
fn handle_key(state: &mut FilesMode, key: KeyCode, height: usize) -> AppCommand {
    if key != KeyCode::Esc {
        navigate::close_hover(state);
    }
    handle_mode_key(state, key, height)
}

fn handle_mode_key(state: &mut FilesMode, key: KeyCode, height: usize) -> AppCommand {
    match state.input {
        InputState::Commenting { .. } => return handle_comment_key(state, key),
        InputState::Discarding { .. } => return handle_discard_key(state, key),
        InputState::Normal => {}
    }
    if state.action_job.is_none() {
        state.status = None;
    }
    if handle_view_key(state, key, height) || navigate::handle_key(state, key) {
        return AppCommand::Continue;
    }
    if handle_filter_key(state, key, height) {
        return AppCommand::Continue;
    }
    if state.focus == Focus::Sidebar && key == KeyCode::Char('a') && !state.read_only {
        start_stage_all(state);
        return AppCommand::Continue;
    }
    if state.focus == Focus::Sidebar && matches!(key, KeyCode::Char(' ' | 'd')) && !state.read_only
    {
        start_action(state, key == KeyCode::Char(' '));
        return AppCommand::Continue;
    }

    match key {
        KeyCode::Char('c') => {
            if state.action_job.is_none() {
                open_comment(state);
            }
            AppCommand::Continue
        }
        KeyCode::Char('d') => {
            delete_comment(state);
            AppCommand::Continue
        }
        KeyCode::Char('y') => copy_comments(state),
        KeyCode::Char('D') => clear_comments(state),
        KeyCode::Char('s') => {
            state.toggle_column();
            AppCommand::Continue
        }
        // In the diff, Tab switches staged and unstaged like `s`.
        KeyCode::Tab | KeyCode::BackTab if state.focus == Focus::Diff => {
            state.toggle_column();
            AppCommand::Continue
        }

        // Enter on a file or the root row opens its diff; on a directory
        // it folds.
        KeyCode::Enter
            if state.focus == Focus::Sidebar
                && (state.sidebar.selected_file_index().is_some()
                    || state.sidebar.root_selected()) =>
        {
            state.focus = Focus::Diff;
            AppCommand::Continue
        }
        KeyCode::Char('z') => {
            match state.focus {
                Focus::Diff => reshape_hunk(state, Diff::expand),
                Focus::Sidebar => reshape_selection(state, Diff::expand_all),
            }
            AppCommand::Continue
        }
        KeyCode::Char('x') => {
            match state.focus {
                Focus::Diff => reshape_hunk(state, Diff::shrink),
                Focus::Sidebar => reshape_selection(state, Diff::shrink_all),
            }
            AppCommand::Continue
        }
        // Shift+J/K always scroll the diff regardless of focus.
        KeyCode::Char('J') => {
            let column = state.shown();
            state
                .pane_mut(column)
                .scroll_by(SCROLL_STEP_LARGE as isize, height);
            AppCommand::Continue
        }
        KeyCode::Char('K') => {
            let column = state.shown();
            state
                .pane_mut(column)
                .scroll_by(-(SCROLL_STEP_LARGE as isize), height);
            AppCommand::Continue
        }
        // Remaining nav keys route to the focused pane. A sidebar move
        // also snaps the diff (cross-pane coordination owned here).
        other => {
            match state.focus {
                Focus::Sidebar => {
                    if sidebar_pane::handle_key(&mut state.sidebar, other, height) {
                        state.snap_diff_to_selected_file();
                    }
                }
                Focus::Diff => {
                    let column = state.shown();
                    state.pane_mut(column).handle_key(other, height);
                }
            }
            AppCommand::Continue
        }
    }
}

/// Expand or shrink the hunk under the diff cursor with `reshape`
/// ([`Diff::expand`] or [`Diff::shrink`]). Both panes re-render the file
/// (a single-column file's body is shared by both columns); the cursor
/// stays on its file line.
fn reshape_hunk(state: &mut FilesMode, reshape: fn(&Diff, usize) -> Option<Diff>) {
    let column = state.shown();
    let Some((place, anchor)) = state
        .pane(column)
        .cursor_line()
        .map(|(place, anchor)| (place.clone(), anchor.clone()))
    else {
        return;
    };
    let Some(index) = state
        .model
        .files
        .iter()
        .position(|file| display_path(&file.file) == place.file)
    else {
        return;
    };
    if state
        .model
        .reshape(index, column, |diff| reshape(diff, place.hunk))
    {
        state.pane_mut(column).reshape_file(index, anchor);
        let other = match column {
            Column::Staged => Column::Unstaged,
            Column::Unstaged => Column::Staged,
        };
        state.pane_mut(other).cache.refresh(index);
    }
}

/// Expand or shrink every hunk of every file the diff pane shows for the
/// sidebar selection with `reshape` ([`Diff::expand_all`] or
/// [`Diff::shrink_all`]), in the column the pane shows. The pane keeps
/// its scroll: its window is rebuilt from the new blocks around the same
/// file offset.
fn reshape_selection(state: &mut FilesMode, reshape: fn(&Diff) -> Option<Diff>) {
    let spec = state.spec();
    let column = spec.column;
    let Some(range) = spec.range.clone() else {
        return;
    };
    let files = spec.order[range].to_vec();
    for index in files {
        if state.model.reshape(index, column, reshape) {
            state.staged.cache.refresh(index);
            state.unstaged.cache.refresh(index);
        }
    }
}

/// Handle a key while the comment editor is open. The shell routes every
/// key here (see [`Mode::captures_text_input`]), so characters that are
/// normally global bindings are typed as text.
fn handle_comment_key(state: &mut FilesMode, key: KeyCode) -> AppCommand {
    match key {
        KeyCode::Esc => {
            state.input = InputState::Normal;
        }
        KeyCode::Enter => {
            if let InputState::Commenting {
                anchor,
                line: (code, kind),
                buffer,
            } = std::mem::replace(&mut state.input, InputState::Normal)
            {
                state.comments.set(anchor, buffer, code, kind);
            }
        }
        KeyCode::Backspace => {
            if let InputState::Commenting { buffer, .. } = &mut state.input {
                buffer.pop();
            }
        }
        KeyCode::Char(ch) => {
            if let InputState::Commenting { buffer, .. } = &mut state.input {
                buffer.push(ch);
            }
        }
        _ => {}
    }
    AppCommand::Continue
}

/// Open the comment editor for the diff line under the cursor, seeded
/// with any note already saved there. A no-op unless the diff pane is
/// focused with the cursor on a diff line.
fn open_comment(state: &mut FilesMode) {
    if state.focus != Focus::Diff {
        return;
    }
    let Some(anchor) = state.pane(state.shown()).cursor_anchor().cloned() else {
        return;
    };
    let Some(line) = anchored_line(&state.model, &anchor) else {
        return;
    };
    let buffer = state.comments.note(&anchor).unwrap_or_default().to_string();
    state.input = InputState::Commenting {
        anchor,
        line,
        buffer,
    };
}

/// Delete the comment on the diff line under the cursor, if any.
fn delete_comment(state: &mut FilesMode) {
    if state.focus != Focus::Diff {
        return;
    }
    let Some(anchor) = state.pane(state.shown()).cursor_anchor().cloned() else {
        return;
    };
    state.comments.remove(&anchor);
}

/// Store `note` against `anchor`, snapshotting the line it annotates.
/// An empty note deletes the comment. A no-op when the line is no longer
/// in the diff.
#[cfg(test)]
fn save_comment(state: &mut FilesMode, anchor: CommentAnchor, note: String) {
    let Some((code, kind)) = anchored_line(&state.model, &anchor) else {
        return;
    };
    state.comments.set(anchor, note, code, kind);
}

/// The text and kind of the diff line `anchor` points at, or `None` when
/// the file or the line is no longer in the diff.
fn anchored_line(model: &Model, anchor: &CommentAnchor) -> Option<(String, LineKind)> {
    model
        .line(anchor)
        .map(|(content, kind)| (content.to_string(), kind.clone()))
}

fn copy_comments(state: &mut FilesMode) -> AppCommand {
    match working_tree_review(state) {
        Some((text, count)) => {
            let noun = if count == 1 { "comment" } else { "comments" };
            state.status = Some(format!("Copied {count} {noun}"));
            AppCommand::CopyToClipboard(text)
        }
        None => {
            state.status = Some("No comments to copy".to_string());
            AppCommand::Continue
        }
    }
}

fn clear_comments(state: &mut FilesMode) -> AppCommand {
    let count = state.comments.clear();
    state.status = Some(if count == 0 {
        "No comments to clear".to_string()
    } else {
        let noun = if count == 1 { "comment" } else { "comments" };
        format!("Cleared {count} {noun}")
    });
    AppCommand::Continue
}

fn working_tree_review(state: &FilesMode) -> Option<(String, usize)> {
    let shown: std::collections::HashSet<usize> = state.display_order.iter().copied().collect();
    let mut order = state.display_order.clone();
    order.extend((0..state.model.changed_files()).filter(|index| !shown.contains(index)));
    let sections = state.model.sections(&order);
    review_text("", &state.comments, &sections)
}

fn pane_at(state: &FilesMode, col: u16, row: u16) -> Option<Focus> {
    let pos = Position::new(col, row);
    if state.sidebar_rect.contains(pos) {
        Some(Focus::Sidebar)
    } else if state.diff_rect.contains(pos) {
        Some(Focus::Diff)
    } else {
        None
    }
}

fn handle_mouse(state: &mut FilesMode, mouse: MouseEvent, height: usize) -> AppCommand {
    // The comment editor owns input while it is open.
    if !matches!(state.input, InputState::Normal) {
        return AppCommand::Continue;
    }
    if navigate::mouse(state, &mouse) {
        return AppCommand::Continue;
    }
    // Ghostty/macOS sends Shift+vertical wheel as horizontal wheel events.
    // Both shapes step through files; Ctrl+vertical wheel does too.
    let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
    let direction = match mouse.kind {
        MouseEventKind::ScrollDown => Some(ScrollDir::Down),
        MouseEventKind::ScrollUp => Some(ScrollDir::Up),
        MouseEventKind::ScrollRight if shift => Some(ScrollDir::Down),
        MouseEventKind::ScrollLeft if shift => Some(ScrollDir::Up),
        _ => None,
    };
    let modified = shift || mouse.modifiers.contains(KeyModifiers::CONTROL);
    let list_kind = if shift
        && matches!(
            mouse.kind,
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
        ) {
        ScrollKind::Discrete
    } else {
        ScrollKind::List
    };
    let target = if direction.is_some() && modified {
        Focus::Sidebar
    } else {
        match pane_at(state, mouse.column, mouse.row) {
            Some(pane) => pane,
            None => return AppCommand::Continue,
        }
    };

    match direction {
        Some(ScrollDir::Down) => match target {
            Focus::Sidebar => {
                let steps = state.wheel.advance(target, ScrollDir::Down, list_kind);
                for _ in 0..steps {
                    state.sidebar.move_down(height);
                    state.snap_diff_to_selected_file();
                }
                AppCommand::Continue
            }
            Focus::Diff => {
                let column = state.shown();
                let steps = state
                    .wheel
                    .advance(target, ScrollDir::Down, ScrollKind::Content);
                state
                    .pane_mut(column)
                    .scroll_by((steps * SCROLL_STEP_SMALL) as isize, height);
                AppCommand::Continue
            }
        },
        Some(ScrollDir::Up) => match target {
            Focus::Sidebar => {
                let steps = state.wheel.advance(target, ScrollDir::Up, list_kind);
                for _ in 0..steps {
                    state.sidebar.move_up(height);
                    state.snap_diff_to_selected_file();
                }
                AppCommand::Continue
            }
            Focus::Diff => {
                let column = state.shown();
                let steps = state
                    .wheel
                    .advance(target, ScrollDir::Up, ScrollKind::Content);
                state
                    .pane_mut(column)
                    .scroll_by(-((steps * SCROLL_STEP_SMALL) as isize), height);
                AppCommand::Continue
            }
        },
        None if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
            state.focus = target;
            match target {
                Focus::Sidebar => {
                    let body = state.sidebar_body;
                    let content_y = mouse.row.saturating_sub(body.y) as usize;
                    let content_x = mouse.column.saturating_sub(body.x) as usize;
                    let clicked = state.sidebar.scroll() + content_y;
                    if state.sidebar.click(clicked, content_x, height) {
                        state.snap_diff_to_selected_file();
                    }
                }
                Focus::Diff => left_click_diff(state, &mouse, height),
            }
            AppCommand::Continue
        }
        _ => AppCommand::Continue,
    }
}

/// A left click on the diff pane. On a summary or definitions row it
/// moves the cursor there, and a double click opens the row, as `Enter`
/// does. On a diff line it moves the cursor there; clicks on headers,
/// spacers, wrapped continuations, and comment rows only focus the pane.
fn left_click_diff(state: &mut FilesMode, mouse: &MouseEvent, height: usize) {
    let double = state.diff_clicks.press(mouse);
    let column = state.shown();
    let pane = state.pane(column);
    let content_y = mouse.row.saturating_sub(pane::body(state.diff_rect).y) as usize;
    let row = pane.cursor.scroll + content_y;
    match pane.opens_at(row).cloned() {
        Some(opens) => {
            navigate::cancel(state);
            state.pane_mut(column).select_row(row);
            if double {
                state.open(opens, height);
            }
        }
        None => navigate::left_click(state, mouse, double),
    }
}

/// `Ctrl+o` goes back from a jump; every other key is plain.
fn handle_key_event(state: &mut FilesMode, key: KeyEvent, height: usize) -> AppCommand {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('o') {
        if !matches!(state.input, InputState::Normal) {
            return AppCommand::Continue;
        }
        if state.action_job.is_none() {
            state.status = None;
        }
        navigate::close_hover(state);
        navigate::back(state);
        return AppCommand::Continue;
    }
    handle_key(state, key.code, height)
}

impl Mode for FilesMode {
    fn build(&mut self, theme: &Theme, diff_width: usize) {
        let backend = self.backend().unwrap_or(Backend::Git);
        *self = Self::discover(theme, diff_width, backend);
    }

    fn background(&mut self, active: bool) -> BackgroundWork {
        let action_changed = collect_action(self) | self.collect_review();
        if !active {
            navigate::close_hover(self);
            self.staged.pause();
            self.unstaged.pause();
            return BackgroundWork::default();
        }
        let staged_changed = self.staged.collect();
        let unstaged_changed = self.unstaged.collect();
        let (navigated, looking_up) = navigate::tick(self);
        BackgroundWork {
            changed: staged_changed || unstaged_changed || action_changed || navigated,
            pending: self.staged.pending()
                || self.unstaged.pending()
                || self.action_job.is_some()
                || self.review.pending()
                || looking_up,
        }
    }

    fn take_refresh_request(&mut self) -> bool {
        std::mem::take(&mut self.refresh_requested)
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        matches!(key, KeyCode::Char('f' | 'v' | 'V' | 'o'))
            || self.focus == Focus::Diff
                && matches!(key, KeyCode::Char('h' | 'l' | 'r' | 'i') | KeyCode::Enter)
            || !self.read_only
                && self.focus == Focus::Sidebar
                && matches!(key, KeyCode::Char(' ' | 'd' | 'a'))
    }

    fn draw(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        left: Rect,
        right: Rect,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        let (sidebar_focused, diff_focused) =
            (self.focus == Focus::Sidebar, self.focus == Focus::Diff);
        let title = panel::panel_title(&self.label);
        panel::Panel::draw_side(self, frame, left, title, sidebar_focused, theme);
        self.draw_diff(frame, right, theme, budget, diff_focused);
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        handle_key(self, key, height)
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        handle_key_event(self, key, height)
    }

    fn captures_text_input(&self) -> bool {
        !matches!(self.input, InputState::Normal)
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        if let Err(err) = result {
            self.status = Some(format!("Copy failed: {err}"));
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        handle_mouse(self, mouse, height)
    }

    fn watch(&mut self) -> Result<Option<ChangeReceiver>, String> {
        let Some(repo) = self.vcs.as_ref().map(Vcs::repo) else {
            return Ok(None);
        };
        if !self
            ._watcher
            .as_ref()
            .is_some_and(ChangeWatcher::is_healthy)
        {
            let files = self.nav.file_events();
            self._watcher = ChangeWatcher::start(repo, files.clone())?;
            if let Some(watcher) = &self._watcher {
                watcher.receiver().request_rescan();
            }
            if let Some(files) = files {
                files.lost();
            }
        }
        Ok(self._watcher.as_ref().map(ChangeWatcher::receiver))
    }

    fn should_reload(&self, paths: &[PathBuf]) -> bool {
        self.vcs
            .as_ref()
            .is_some_and(|vcs| path_warrants_reload(vcs.repo(), paths))
    }

    fn retry_reload(&self) -> bool {
        self.startup_pending || self.reload_failed
    }

    fn reload(&mut self, viewport: Viewport, theme: &Theme) -> Result<bool, String> {
        let Some(vcs) = self.vcs.as_ref() else {
            return Ok(false);
        };
        // `vcs` borrows `self.vcs`; the rest are disjoint fields.
        // Visited files outlive edits to the changed files, not a change
        // to which files those are (a commit, a new file, a discard).
        let nav = &self.nav;
        let before = self.model.changed_paths();
        let outcome = reload_working_tree(
            [&mut self.staged, &mut self.unstaged],
            &mut self.sidebar,
            &mut self.model,
            &mut self.last_input,
            vcs,
            &|model| {
                if model.changed_paths() == before {
                    nav.revisit(model);
                }
            },
            theme,
            viewport.height,
        );
        if outcome == ReloadOutcome::Rebuilt {
            navigate::cancel(self);
            if self.model.changed_paths() != before {
                self.nav.forget_trail();
            }
            self.nav.sync(&self.model);
        }
        self.reload_failed = matches!(outcome, ReloadOutcome::Failed(_));
        if matches!(
            outcome,
            ReloadOutcome::Rebuilt | ReloadOutcome::StagingUpdated
        ) {
            self.refresh_panes();
        }
        if outcome == ReloadOutcome::Rebuilt {
            self.review.request(&self.model);
            self.refresh_guidance();
            if self.hide_low || self.reviewed.any(&self.model) {
                self.rebuild_sidebar(viewport.height);
            } else {
                self.sidebar.update_notes(&self.guidance.rows);
            }
        }
        // A rebuilt diff may have shifted the lines comments point at:
        // follow them onto their new numbers before anything renders.
        if outcome == ReloadOutcome::Rebuilt {
            let sections = self.model.sections(&self.display_order);
            reanchor(&mut self.comments, &sections);
        }
        let width = if viewport.diff_width > 0 {
            viewport.diff_width
        } else {
            self.unstaged.cached_width
        };
        // The reload tick is non-fatal: never return `Err`. Fold the
        // outcome into the startup Loading state machine and report only
        // whether the visible content changed.
        Ok(self.resolve_reload(outcome, theme, width))
    }

    fn selected_path(&self) -> Option<PathBuf> {
        let workdir = self.vcs.as_ref()?.repo().workdir()?;
        Some(workdir.join(self.selected_file()?))
    }

    fn change_state(&self, scan_tree: bool) -> Option<u64> {
        let repo = self.vcs.as_ref()?.repo();
        Some(super::refresh::repo_state(repo, scan_tree))
    }
}

/// The changes section of the Status panel: the file tree.
impl Section for FilesMode {
    fn list_rows(&self) -> usize {
        self.sidebar.row_count()
    }

    fn draw_list(&mut self, frame: &mut ratatui::Frame<'_>, list: ListArea, theme: &Theme) {
        self.sidebar_rect = list.body;
        self.sidebar_body = list.body;
        self.sidebar.set_theme(theme);
        self.sidebar.reveal_selected(list.body.height as usize);
        let rows = sidebar_pane::SidebarRows {
            body: list.body,
            scrollbar_x: list.scrollbar_x,
            highlight: list.cursor_here,
            focused: list.focused,
        };
        sidebar_pane::draw_sidebar_rows(frame, rows, &self.sidebar, theme);
    }

    fn footer(&self, theme: &Theme) -> Option<ratatui::text::Line<'static>> {
        sidebar_pane::sidebar_footer(&self.sidebar, theme)
    }

    fn has_selectable(&self) -> bool {
        self.sidebar.row_count() > 0
    }

    fn at_edge(&self, down: bool) -> bool {
        let selected = self.sidebar.selected();
        if down {
            selected + 1 >= self.sidebar.row_count()
        } else {
            selected == 0
        }
    }

    fn enter(&mut self, from_top: bool, height: usize) {
        if from_top {
            self.sidebar.top(height);
        } else {
            self.sidebar.bottom(height);
        }
        self.snap_diff_to_selected_file();
    }
}

impl panel::Panel for FilesMode {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn draw_side(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: Rect,
        title: ratatui::text::Line<'static>,
        focused: bool,
        theme: &Theme,
    ) {
        self.sidebar_rect = area;
        self.sidebar_body = pane::body(area);
        self.sidebar.set_theme(theme);
        self.sidebar.reveal_selected(pane::body_height(area));
        let badges = self.section_badges(theme);
        let chrome = pane::Chrome::new(title, focused)
            .badges(badges)
            .footer(sidebar_pane::sidebar_footer(&self.sidebar, theme));
        sidebar_pane::draw_sidebar(frame, area, &self.sidebar, chrome, theme);
    }

    fn draw_main(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: Rect,
        focused: bool,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        self.draw_diff(frame, area, theme, budget, focused);
    }

    fn focus_main(&mut self, main: bool) {
        self.focus = if main { Focus::Diff } else { Focus::Sidebar };
    }

    fn main_focused(&self) -> bool {
        self.focus == Focus::Diff
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        handle_key(self, key, height)
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        handle_key_event(self, key, height)
    }

    fn escape(&mut self) -> bool {
        navigate::escape(self)
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        handle_mouse(self, mouse, height)
    }

    fn background(&mut self, active: bool) -> BackgroundWork {
        Mode::background(self, active)
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        Mode::reserves_key(self, key)
    }

    fn captures_text_input(&self) -> bool {
        Mode::captures_text_input(self)
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        Mode::report_copy(self, result);
    }

    fn selected_path(&self) -> Option<PathBuf> {
        Mode::selected_path(self)
    }
}

#[cfg(test)]
mod tests;
