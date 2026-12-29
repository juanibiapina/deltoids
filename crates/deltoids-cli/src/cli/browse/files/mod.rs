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
use super::confirm::ConfirmKey;
use super::diff_cursor::Opens;
use super::double_click::DoubleClick;
use super::mode::{AppCommand, BackgroundWork, CommandTarget, DrawBudget, Mode, Viewport};
use super::pane;
use super::panel;
use super::status::{ListArea, Section};
use super::vcs::{Backend, PendingDiscard, Vcs};
use action_menu::{DiscardMenu, DiscardStep};

mod action_menu;
#[cfg(test)]
mod definitions_tests;
mod definitions_view;
mod diff_pane;
mod hover;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod markdown_tests;
mod markdown_view;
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
use model::{Column, FileBody, Model};
pub(super) use pr_header::lines as pull_request_header;
use reload::{Patches, ReloadOutcome, reload_working_tree};
use render::BlockKind;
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
    /// A Markdown file's change, rendered.
    Markdown,
}

/// Whether the diff pane is being browsed or a comment is being typed.
#[derive(Debug)]
enum InputState {
    Normal,
    Discarding(DiscardMenu),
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
    /// A selected Markdown file shows its change rendered instead of its
    /// diff (`m`). Stays on while the selection moves between files.
    file_markdown: bool,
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
            Shown::Markdown => self.sidebar.selected_file_index().map(|index| {
                diff_pane::markdown_heading(&self.model, index, title, right.width as usize, theme)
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
        if let InputState::Discarding(menu) = &self.input {
            menu.popup.draw(frame, right, theme);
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

    /// The path of the file row selected in the focused file tree. `None`
    /// on the root or a directory row, or while the diff has focus.
    pub(super) fn selected_file_row(&self) -> Option<&str> {
        if self.focus != Focus::Sidebar {
            return None;
        }
        let idx = self.sidebar.selected_file_index()?;
        Some(crate::sidebar::display_path(
            &self.model.files.get(idx)?.file,
        ))
    }

    /// What custom commands run on, with paths on disk under `root`: the
    /// file and line under the diff cursor while the diff has focus, the
    /// selected file otherwise.
    pub(super) fn target_in(&self, root: &std::path::Path) -> Option<CommandTarget> {
        let column = self.shown();
        let at_cursor = match self.focus {
            Focus::Diff => self.pane(column).cursor_target(),
            Focus::Sidebar => None,
        };
        let Some((path, anchor)) = at_cursor else {
            return Some(CommandTarget {
                path: root.join(self.selected_file()?),
                line: None,
                commit: None,
            });
        };
        let line = anchor.and_then(|anchor| navigate::disk_line(&self.model, column, root, anchor));
        Some(CommandTarget {
            path: root.join(path),
            line,
            commit: None,
        })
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
            file_markdown: true,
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

    /// Show the file at `path` alone, or the directory at a `path` that ends
    /// in `/`, or the whole snapshot without one.
    pub(super) fn show_file(&mut self, path: Option<&str>) {
        self.whole = !path.is_some_and(|path| self.select_path(path));
        self.snap_diff_to_selected_file();
    }

    fn select_path(&mut self, path: &str) -> bool {
        // The tree may have no height yet, and the next draw scrolls it.
        let height = u16::MAX as usize;
        if path.ends_with('/') {
            return self.sidebar.select_directory_path(path, height);
        }
        let index = self
            .model
            .files
            .iter()
            .position(|file| crate::sidebar::display_path(&file.file) == path);
        index.is_some_and(|index| self.sidebar.select_file_index(index, height))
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
            None if self.file_markdown && self.selected_is_markdown() => Shown::Markdown,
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
            Shown::Markdown => {
                self.file_markdown = false;
                self.file_definitions = true;
            }
            Shown::Diffs if self.sidebar.selected_file_index().is_some() => {
                self.file_definitions = true;
            }
            Shown::Diffs => self.summary_diffs = false,
        }
        self.snap_diff_to_selected_file();
    }

    /// Switch a selected Markdown file between its diff and its rendered
    /// change (`m`).
    fn toggle_markdown(&mut self) {
        if self.shown_view() == Shown::Markdown {
            self.file_markdown = false;
        } else if self.selected_is_markdown() {
            self.file_markdown = true;
            self.file_definitions = false;
        } else {
            self.status = Some("not a Markdown file".to_string());
            return;
        }
        self.snap_diff_to_selected_file();
    }

    /// Whether the sidebar selects one Markdown file.
    fn selected_is_markdown(&self) -> bool {
        self.sidebar.selected_file_index().is_some_and(|index| {
            match self.model.view(index, self.shown()).body {
                FileBody::Diff(diff) => diff.language() == Some(deltoids::Language::Markdown),
                _ => false,
            }
        })
    }

    /// Open a summary or definitions row: its file's diff, at its line.
    /// No hunk shows an unchanged definition, so the nearest one grows to
    /// show it, as `z` would.
    fn open(&mut self, opens: Opens, height: usize) {
        let Some(index) = self.model.index_of(&opens.path) else {
            return;
        };
        self.file_definitions = false;
        self.file_markdown = false;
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
            self.staged.refresh_hunks(index);
            self.unstaged.refresh_hunks(index);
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
                let shown = BlockKind::Definitions;
                pane.assemble_view(&spec, model, &selection, shown, width, theme, &labels);
            }
            Shown::Definitions => {
                let selection = summary("");
                let shown = BlockKind::Outline;
                pane.assemble_view(&spec, model, &selection, shown, width, theme, &labels);
            }
            Shown::Markdown => {
                let selection = summary("");
                let shown = BlockKind::Markdown;
                pane.assemble_view(&spec, model, &selection, shown, width, theme, &labels);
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
        state.input = InputState::Discarding(DiscardMenu::checking(&placeholders));
    }
    let unavailable = |state: &mut FilesMode, reason: &str| {
        if !stage {
            state.input = InputState::Discarding(DiscardMenu::unavailable(&placeholders, reason));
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
            if let InputState::Discarding(menu) = &mut state.input
                && matches!(menu.step, DiscardStep::Checking)
            {
                *menu = DiscardMenu::ready(pending);
            }
        }
        Ok(ActionOutcome::Applied(message)) => {
            state.status = (!message.is_empty()).then_some(message);
            state.refresh_requested = true;
        }
        Err(message) => {
            if let InputState::Discarding(menu) = &mut state.input
                && matches!(menu.step, DiscardStep::Checking)
            {
                let placeholders = Vcs::discard_placeholders(state.vcs.as_ref());
                *menu = DiscardMenu::unavailable(&placeholders, &message);
            }
            // The footer is one line, and an error of `but` can have more.
            let message = message.lines().collect::<Vec<_>>().join(" ");
            state.status = Some(format!("Git action failed: {message}"));
            state.refresh_requested = true;
        }
    }
    true
}

fn handle_discard_key(state: &mut FilesMode, key: KeyCode) -> AppCommand {
    let InputState::Discarding(menu) = &mut state.input else {
        return AppCommand::Continue;
    };
    let index = match menu.popup.handle_key(key) {
        ConfirmKey::Stay => return AppCommand::Continue,
        ConfirmKey::Close => None,
        ConfirmKey::Choose(index) => Some(index),
    };
    let writer = state.vcs.as_ref().and_then(Vcs::writer);
    if let InputState::Discarding(DiscardMenu {
        step: DiscardStep::Ready(pending),
        ..
    }) = std::mem::replace(&mut state.input, InputState::Normal)
        && let Some(kind) =
            index.and_then(|index| pending.choices().get(index).map(|choice| choice.kind))
        && let Some(writer) = writer
    {
        state.status = Some("Discarding changes…".into());
        spawn_action(state, move || {
            writer
                .complete_discard(pending, kind)
                .map(ActionOutcome::Applied)
        });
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
    if key == KeyCode::Char('m') {
        state.toggle_markdown();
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
        InputState::Discarding(_) => return handle_discard_key(state, key),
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
            resize(state, true);
            AppCommand::Continue
        }
        KeyCode::Char('x') => {
            resize(state, false);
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
        state.pane_mut(other).refresh_hunks(index);
    }
}

/// `z` grows (`grow`) and `x` shrinks the context: in the diff, the hunk
/// under the cursor, or under the rendered block there; in the sidebar,
/// every hunk of the selection.
fn resize(state: &mut FilesMode, grow: bool) {
    type One = fn(&Diff, usize) -> Option<Diff>;
    type All = fn(&Diff) -> Option<Diff>;
    let (one, all): (One, All) = if grow {
        (Diff::expand, Diff::expand_all)
    } else {
        (Diff::shrink, Diff::shrink_all)
    };
    match state.focus {
        Focus::Diff if state.shown_view() == Shown::Markdown => reshape_rendered(state, one),
        Focus::Diff => reshape_hunk(state, one),
        Focus::Sidebar => reshape_selection(state, all),
    }
}

/// Expand or shrink, with `reshape`, the hunk around the rendered block
/// under the cursor: the hunk that shows the block's first line, or the
/// nearest one before it.
fn reshape_rendered(state: &mut FilesMode, reshape: fn(&Diff, usize) -> Option<Diff>) {
    let column = state.shown();
    let Some(at) = state
        .pane(column)
        .cursor_opens()
        .and_then(|opens| opens.at.clone())
    else {
        return;
    };
    let Some(index) = state.model.index_of(&at.path) else {
        return;
    };
    let view = state.model.view(index, column);
    let FileBody::Diff(diff) = view.body else {
        return;
    };
    let new = at.side == view.numbering.new;
    let start = |hunk: &deltoids::Hunk| if new { hunk.new_start } else { hunk.old_start };
    let hunk = diff
        .hunks()
        .iter()
        .rposition(|hunk| start(hunk) <= at.line)
        .unwrap_or(0);
    if state
        .model
        .reshape(index, column, |diff| reshape(diff, hunk))
    {
        state.staged.refresh_hunks(index);
        state.unstaged.refresh_hunks(index);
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
            state.staged.refresh_hunks(index);
            state.unstaged.refresh_hunks(index);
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
        Some(dir) => {
            match target {
                Focus::Sidebar => wheel_sidebar(state, dir, list_kind, height),
                Focus::Diff => {
                    let column = state.shown();
                    let steps = state.wheel.advance(target, dir, ScrollKind::Content);
                    let lines = (steps * SCROLL_STEP_SMALL) as isize;
                    let delta = match dir {
                        ScrollDir::Down => lines,
                        ScrollDir::Up => -lines,
                    };
                    state.pane_mut(column).scroll_by(delta, height);
                }
            }
            AppCommand::Continue
        }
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

/// Move the file tree's selection for one wheel event of `kind`.
fn wheel_sidebar(state: &mut FilesMode, dir: ScrollDir, kind: ScrollKind, height: usize) {
    let steps = state.wheel.advance(Focus::Sidebar, dir, kind);
    for _ in 0..steps {
        match dir {
            ScrollDir::Down => state.sidebar.move_down(height),
            ScrollDir::Up => state.sidebar.move_up(height),
        }
        state.snap_diff_to_selected_file();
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
        matches!(key, KeyCode::Char('f' | 'v' | 'V' | 'o' | 'm'))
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

    fn report_command(&mut self, result: Result<(), String>) {
        if let Err(err) = result {
            self.status = Some(format!("Command failed: {err}"));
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

    fn command_target(&self) -> Option<CommandTarget> {
        self.target_in(self.vcs.as_ref()?.repo().workdir()?)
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
        self.sidebar.set_theme(theme);
        self.sidebar_rect = list.body;
        self.sidebar_body = list.body;
        self.sidebar.show_from(list.first);
        let rows = sidebar_pane::SidebarRows {
            body: list.body,
            scrollbar_x: None,
            highlight: list.cursor_here,
            focused: list.focused,
        };
        sidebar_pane::draw_sidebar_rows(frame, rows, &self.sidebar, theme);
    }

    fn footer(&self, theme: &Theme) -> Option<ratatui::text::Line<'static>> {
        sidebar_pane::sidebar_footer(&self.sidebar, theme)
    }

    fn selected_row(&self) -> usize {
        self.sidebar.selected()
    }

    fn wheel(&mut self, mouse: MouseEvent, height: usize) {
        if !matches!(self.input, InputState::Normal) || navigate::mouse(self, &mouse) {
            return;
        }
        let dir = match mouse.kind {
            MouseEventKind::ScrollDown => ScrollDir::Down,
            _ => ScrollDir::Up,
        };
        wheel_sidebar(self, dir, ScrollKind::List, height);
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
        self.sidebar.set_theme(theme);
        self.sidebar_rect = area;
        self.sidebar_body = pane::body(area);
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

    fn report_command(&mut self, result: Result<(), String>) {
        Mode::report_command(self, result);
    }

    fn command_target(&self) -> Option<CommandTarget> {
        Mode::command_target(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::browse::comments::LineSide;
    use crate::cli::browse::files::diff_pane::CacheEpoch;
    use crate::cli::browse::files::test_support::*;
    use model::ResolvedFile;

    fn large_file(path: &str) -> ResolvedFile {
        ResolvedFile {
            file: file_diff(path),
            before: String::new(),
            after: (0..10_000).map(|line| format!("line {line}\n")).collect(),
        }
    }

    #[test]
    fn navigation_away_from_pending_large_render_shows_the_latest_file() {
        let mut state = make_state(&[large_file("a.txt"), edited("b.txt")]);
        let initial = state.visible_diff_window(DrawBudget::Fast);
        assert!(
            initial
                .iter()
                .any(|line| line_text(line).contains("Rendering"))
        );
        handle_key(&mut state, KeyCode::Char('j'), 18);
        state.visible_diff_window(DrawBudget::Fast);
        let area = Rect::new(0, 0, 80, 20);
        let shown = state.unstaged.current_file(&state.model, area);
        assert_eq!(shown, state.model.index_of("b.txt"));
        wait_for_render(&mut state.unstaged);
        let ready = state.visible_diff_window(DrawBudget::Fast);
        assert!(
            ready
                .iter()
                .any(|line| line_text(line).contains("const x = 2"))
        );
        assert!(
            !ready
                .iter()
                .any(|line| line_text(line).contains("line 9999"))
        );
    }

    #[test]
    fn reload_discards_pending_content_even_when_file_indices_are_reused() {
        let mut state = make_state(&[large_file("a.txt")]);
        state.visible_diff_window(DrawBudget::Fast);
        state.unstaged.cache.clear();
        state.unstaged.reset_window();
        state.model = model_from(&[edited("a.txt")]);
        let ready = state.visible_diff_window(DrawBudget::Full);
        assert!(
            ready
                .iter()
                .any(|line| line_text(line).contains("const x = 2"))
        );
        assert!(
            !ready
                .iter()
                .any(|line| line_text(line).contains("line 9999"))
        );
    }

    #[test]
    fn hidden_pending_render_resumes_without_another_navigation_key() {
        let mut state = make_state(&[large_file("a.txt")]);
        state.visible_diff_window(DrawBudget::Fast);
        assert!(state.background(true).pending);
        let paused = state.background(false);
        assert!(!paused.pending && !paused.changed);
        state.visible_diff_window(DrawBudget::Fast);
        wait_for_render(&mut state.unstaged);
        let ready = state.visible_diff_window(DrawBudget::Fast);
        assert!(
            ready
                .iter()
                .any(|line| line_text(line).contains("line 9999"))
        );
        assert!(!state.background(true).pending);
    }

    #[test]
    fn render_settings_preserve_the_selected_line_while_replacement_rows_are_pending() {
        let mut state = diff_state(&[edited("app.rs")]);
        handle_key(&mut state, KeyCode::Char('j'), 18);
        handle_key(&mut state, KeyCode::Char('j'), 18);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        let mut next_theme = theme();
        next_theme.syntax_theme_name = "TokyoNight".into();
        state.assemble(Column::Unstaged, 8, &next_theme, DrawBudget::Fast);
        assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
        wait_for_render(&mut state.unstaged);
        state.assemble(Column::Unstaged, 8, &next_theme, DrawBudget::Fast);
        assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
    }

    #[test]
    fn a_reload_of_several_files_keeps_the_cursor_when_another_file_finishes_first() {
        let mut state = make_state(&[edited("src/a.rs"), large_file("src/b.rs")]);
        state.show_whole(true);
        state.visible_diff_window(DrawBudget::Full);
        let last = state
            .unstaged
            .rows()
            .iter()
            .rposition(|row| row.is_selectable())
            .unwrap();
        state.unstaged.select_row(last);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        state.unstaged.carry_over(&Default::default());
        state.visible_diff_window(DrawBudget::Fast);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !state.unstaged.cache.contains(cache_epoch(80), 0) {
            state.background(true);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        state.visible_diff_window(DrawBudget::Fast);
        assert_eq!(state.unstaged.cursor.file(), Some("src/b.rs"));
        state.visible_diff_window(DrawBudget::Full);
        assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
    }

    #[test]
    #[ignore = "release performance probe; run with --release --ignored --nocapture"]
    fn navigation_frame_costs() {
        let files: Vec<_> = (0..100)
            .map(|index| ResolvedFile {
                file: file_diff(&format!("src/f{index:03}.rs")),
                before: String::new(),
                after: (0..300)
                    .map(|line| format!("fn item_{line}() {{ let value = \"syntax\"; }}\n"))
                    .collect(),
            })
            .collect();
        let mut state = make_state(&files);
        state.show_whole(true);
        let start = Instant::now();
        state.visible_diff_window(DrawBudget::Fast);
        let pending = start.elapsed();
        let render_start = Instant::now();
        state.visible_diff_window(DrawBudget::Full);
        let ready = render_start.elapsed();
        let assemble = |state: &mut FilesMode| {
            state.assemble(Column::Unstaged, 80, &Theme::default(), DrawBudget::Fast);
        };
        state.unstaged.snap_to_top();
        let assemble_start = Instant::now();
        assemble(&mut state);
        let assembly = assemble_start.elapsed();
        let retained_start = Instant::now();
        assemble(&mut state);
        println!(
            "every file: pending={pending:?}, complete={ready:?}, assembly={assembly:?}, retained={:?}, rows={}",
            retained_start.elapsed(),
            state.unstaged.window_rows()
        );
        assert!(
            assembly < Duration::from_millis(33),
            "assembly of every file exceeded frame target: {assembly:?}"
        );

        state.show_whole(false);
        state.sidebar.set_selected(0, 18);
        state.unstaged.snap_to_top();
        let overview_start = Instant::now();
        assemble(&mut state);
        let overview = overview_start.elapsed();
        println!("directory overview: assembly={overview:?}");
        assert!(
            overview < Duration::from_millis(33),
            "directory overview exceeded frame target: {overview:?}"
        );
    }

    fn cache_epoch(width: usize) -> CacheEpoch {
        // Match the theme the render path keys on (test_support `theme()`).
        CacheEpoch::new(width, &theme())
    }

    /// A file whose diff has context, a removed line, and an added line at
    /// known numbers: `line one`, `line two`, `const x = 1;` → `2;`.
    fn edited(path: &str) -> ResolvedFile {
        ResolvedFile {
            file: file_diff(path),
            before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
            after: "line one\nline two\nconst x = 2;\nline four\n".to_string(),
        }
    }

    /// A Files mode focused on the diff pane with its window assembled,
    /// as the first draw would leave it.
    #[test]
    fn a_whole_commit_shows_its_header_above_every_file() {
        let mut state = make_state_with_rects(&[edited("a.rs"), edited("b.rs")]);
        state.commits = vec![test_commit("c4b48c0", "fit the help row")];
        let rows = assembled_text;
        let at = |rows: &[String], text: &str| rows.iter().position(|row| row.contains(text));

        state.show_whole(true);
        let whole = rows(&mut state);
        assert_eq!(at(&whole, "commit c4b48c0"), Some(0), "{whole:#?}");
        assert!(
            at(&whole, "fit the help row") < at(&whole, "a.rs"),
            "{whole:#?}"
        );
        assert!(at(&whole, "a.rs") < at(&whole, "b.rs"), "{whole:#?}");

        state.show_whole(false);
        let one = rows(&mut state);
        assert_eq!(at(&one, "commit c4b48c0"), None, "{one:#?}");
        let shown = state.unstaged.current_file(&state.model, state.diff_rect);
        assert_eq!(shown, state.model.index_of("a.rs"), "{one:#?}");
        assert_eq!(at(&one, "── "), None, "one file needs no divider: {one:#?}");
    }

    fn test_commit(short_id: &str, message: &str) -> git::Commit {
        git::Commit {
            id: format!("{short_id}d58e6c879f3e5287150a98f32e4a81f76"),
            short_id: short_id.into(),
            summary: message.lines().next().unwrap_or_default().into(),
            message: message.into(),
            author: "Ada".into(),
            email: "ada@example.com".into(),
            time: 0,
        }
    }

    /// The unstaged window's rows as text, re-assembled as a draw does.
    fn assembled_text(state: &mut FilesMode) -> Vec<String> {
        rebuild_window(state);
        state
            .unstaged
            .rows()
            .iter()
            .map(|row| line_text(&row.line))
            .collect()
    }

    /// A commit snapshot of `a.rs` and `b.rs`, whose message is `message`.
    fn commit_snapshot(message: &str) -> FilesMode {
        let mut state = make_state_with_rects(&[edited("a.rs"), edited("b.rs")]);
        let commit = test_commit("c4b48c0", message);
        let root = Root::Commit {
            subject: commit.summary.clone(),
        };
        state.show_snapshot(root, vec![commit]);
        state
    }

    #[test]
    fn the_root_row_shows_the_commit_header_and_a_summary_of_its_files() {
        let mut state = commit_snapshot("fit the help row\n\nIt wrapped.\n");

        let header = assembled_text(&mut state);
        assert_eq!(header[0], "commit c4b48c0d58e6c879f3e5287150a98f32e4a81f76");
        assert!(
            header.iter().any(|row| row.contains("It wrapped.")),
            "{header:#?}"
        );
        assert!(
            header.iter().any(|row| row.contains("M a.rs")),
            "{header:#?}"
        );
        assert!(
            !header.iter().any(|row| row.contains("const x = 2;")),
            "no diff lines: {header:#?}"
        );

        handle_key(&mut state, KeyCode::Char('j'), 18);
        let file = assembled_text(&mut state);
        assert!(
            !file.iter().any(|row| row.starts_with("commit ")),
            "{file:#?}"
        );
        assert!(file.iter().any(|row| row.contains("const x")), "{file:#?}");

        handle_key(&mut state, KeyCode::Char('k'), 18);
        assert_eq!(assembled_text(&mut state), header);
    }

    #[test]
    fn a_branch_root_row_shows_every_commit_header_newest_first() {
        let mut state = make_state_with_rects(&[edited("a.rs")]);
        let root = Root::Branch {
            name: "upper".into(),
            commits: 2,
        };
        state.show_snapshot(
            root,
            vec![
                test_commit("2222222", "finish upper"),
                test_commit("1111111", "draft upper"),
            ],
        );

        let rows = assembled_text(&mut state);
        let at = |text: &str| rows.iter().position(|row| row.contains(text));
        assert!(at("finish upper") < at("draft upper"), "{rows:#?}");
        assert!(at("draft upper").is_some(), "{rows:#?}");
        assert_eq!(at("const x"), None, "{rows:#?}");
    }

    #[test]
    fn a_pull_request_root_row_shows_its_description_above_its_commits() {
        let mut state = make_state_with_rects(&[edited("a.rs")]);
        let root = Root::PullRequest {
            number: 7,
            title: "Make a better".into(),
        };
        state.show_snapshot(root, vec![test_commit("2222222", "finish a")]);
        state.show_pull_request(crate::pull_request::PullRequestInfo {
            number: 7,
            title: "Make a better".into(),
            author: "ada".into(),
            url: "https://github.com/acme/widgets/pull/7".into(),
            base: "main".into(),
            head: "ada:better-a".into(),
            body: "Why **a** changes.".into(),
        });

        let rows = assembled_text(&mut state);
        let at = |text: &str| rows.iter().position(|row| row.contains(text));
        assert!(at("pull request #7") < at("Why a changes."), "{rows:#?}");
        assert!(at("Why a changes.") < at("finish a"), "{rows:#?}");
        assert!(at("finish a").is_some(), "{rows:#?}");
    }

    #[test]
    fn enter_on_the_root_row_focuses_a_summary_whose_files_enter_opens() {
        let mut state = commit_snapshot("subject\n");
        assembled_text(&mut state);

        handle_key(&mut state, KeyCode::Enter, 18);
        assert_eq!(state.focus, Focus::Diff);
        handle_key(&mut state, KeyCode::Char('j'), 18);
        let opens = state.unstaged.cursor_opens().cloned();
        assert_eq!(opens.map(|opens| opens.path).as_deref(), Some("a.rs"));

        handle_key(&mut state, KeyCode::Enter, 18);
        assert_eq!(state.sidebar.selected_file_index(), Some(0));
        let file = assembled_text(&mut state);
        assert!(file.iter().any(|row| row.contains("const x")), "{file:#?}");
    }

    #[test]
    fn filtering_files_keeps_the_root_row_selected() {
        let mut state = commit_snapshot("fit the help row");

        handle_key(&mut state, KeyCode::Char('f'), 18);

        assert!(state.sidebar.root_selected());
        assert!(assembled_text(&mut state)[0].starts_with("commit "));
    }

    fn diff_state(files: &[ResolvedFile]) -> FilesMode {
        let mut state = make_state_with_rects(files);
        state.focus = Focus::Diff;
        rebuild_window(&mut state);
        state
    }

    /// Re-assemble the diff window, as a draw does.
    fn rebuild_window(state: &mut FilesMode) {
        let width = state.unstaged.cached_width;
        state.assemble(Column::Unstaged, width, &Theme::default(), DrawBudget::Full);
        wait_for_render(&mut state.unstaged);
        state.assemble(Column::Unstaged, width, &Theme::default(), DrawBudget::Full);
    }

    /// Save `text` at `anchor` through the same path the editor uses,
    /// then re-assemble as the following draw would.
    fn note(state: &mut FilesMode, anchor: &CommentAnchor, text: &str) {
        save_comment(state, anchor.clone(), text.to_string());
        rebuild_window(state);
    }

    fn cursor_line(state: &FilesMode) -> Option<(String, LineSide, usize)> {
        state
            .unstaged
            .cursor_anchor()
            .map(|anchor| (anchor.path.clone(), anchor.side, anchor.line))
    }

    fn window_text(state: &FilesMode) -> Vec<String> {
        state
            .unstaged
            .rows()
            .iter()
            .map(|row| line_text(&row.line))
            .collect()
    }

    /// Type `text` into an open comment editor.
    fn type_text(state: &mut FilesMode, text: &str) {
        for ch in text.chars() {
            handle_key(state, KeyCode::Char(ch), 18);
        }
    }

    #[test]
    fn diff_rows_anchor_each_line_to_its_file_and_number() {
        let state = diff_state(&[edited("src/app.rs")]);
        let anchors: Vec<(String, LineSide, usize)> = state
            .unstaged
            .rows()
            .iter()
            .filter_map(|row| row.anchor.as_ref())
            .map(|a| (a.path.clone(), a.side, a.line))
            .collect();

        // Context lines 1-2 (new-file numbering), the removed line at old
        // line 3, and the added line that replaces it at new line 3.
        assert_eq!(
            anchors,
            vec![
                ("src/app.rs".to_string(), LineSide::New, 1),
                ("src/app.rs".to_string(), LineSide::New, 2),
                ("src/app.rs".to_string(), LineSide::Old, 3),
                ("src/app.rs".to_string(), LineSide::New, 3),
            ]
        );
    }

    #[test]
    fn the_cursor_walks_diff_lines_across_the_files_in_the_window() {
        let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
        state.show_whole(true);
        rebuild_window(&mut state);

        let mut visited = Vec::new();
        for _ in 0..12 {
            if let Some(line) = cursor_line(&state) {
                visited.push(line);
            }
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }

        assert!(
            visited.iter().any(|(path, _, _)| path == "src/a.txt"),
            "the cursor starts in the first file: {visited:?}"
        );
        assert!(
            visited.iter().any(|(path, _, _)| path == "src/b.txt"),
            "and walks on into the second: {visited:?}"
        );
    }

    #[test]
    fn c_opens_the_editor_and_enter_saves_the_comment() {
        let mut state = diff_state(&[edited("app.rs")]);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

        handle_key(&mut state, KeyCode::Char('c'), 18);
        assert!(matches!(state.input, InputState::Commenting { .. }));
        type_text(&mut state, "needs review");
        handle_key(&mut state, KeyCode::Enter, 18);

        assert!(matches!(state.input, InputState::Normal));
        assert_eq!(state.comments.note(&anchor), Some("needs review"));
        // The line it annotates is snapshotted with it.
        assert_eq!(
            state.comments.get(&anchor).map(|c| c.code.as_str()),
            Some("line one")
        );
    }

    #[test]
    fn c_does_nothing_off_a_diff_line() {
        let mut state = diff_state(&[edited("app.rs")]);
        state.focus = Focus::Sidebar;
        handle_key(&mut state, KeyCode::Char('c'), 18);
        assert!(matches!(state.input, InputState::Normal));

        // Focused on the diff but parked on the file header.
        state.focus = Focus::Diff;
        state.unstaged.cursor.row = 0;
        handle_key(&mut state, KeyCode::Char('c'), 18);
        assert!(matches!(state.input, InputState::Normal));
    }

    #[test]
    fn esc_cancels_without_changing_the_saved_comment() {
        let mut state = diff_state(&[edited("app.rs")]);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        note(&mut state, &anchor, "keep me");

        handle_key(&mut state, KeyCode::Char('c'), 18);
        type_text(&mut state, "x");
        handle_key(&mut state, KeyCode::Esc, 18);

        assert!(matches!(state.input, InputState::Normal));
        assert_eq!(state.comments.note(&anchor), Some("keep me"));
    }

    #[test]
    fn saving_empty_text_and_d_both_delete_the_comment() {
        let mut state = diff_state(&[edited("app.rs")]);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

        note(&mut state, &anchor, "first pass");
        handle_key(&mut state, KeyCode::Char('c'), 18);
        for _ in 0.."first pass".len() {
            handle_key(&mut state, KeyCode::Backspace, 18);
        }
        handle_key(&mut state, KeyCode::Enter, 18);
        assert_eq!(state.comments.note(&anchor), None);

        note(&mut state, &anchor, "second pass");
        handle_key(&mut state, KeyCode::Char('d'), 18);
        assert_eq!(state.comments.note(&anchor), None);
    }

    #[test]
    fn saved_comments_render_under_their_diff_line() {
        let mut state = diff_state(&[edited("app.rs")]);
        // Comment on the added line (new line 3).
        for _ in 0..3 {
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        assert_eq!((anchor.side, anchor.line), (LineSide::New, 3));
        note(&mut state, &anchor, "explain this");

        let rows = state.unstaged.rows();
        let line_row = rows
            .iter()
            .position(|row| row.anchor.as_ref() == Some(&anchor))
            .expect("the commented line is still rendered");
        assert!(
            line_text(&rows[line_row + 1].line).contains("explain this"),
            "the comment renders directly under its line: {:#?}",
            window_text(&state)
        );
        assert!(
            !rows[line_row + 1].is_selectable(),
            "comment rows are not cursor stops"
        );
    }

    #[test]
    fn a_comment_never_drops_the_retained_render() {
        // A comment is drawn over the retained render, not into it.
        // Rebuilding for a comment would re-run syntax highlighting and
        // flash the "Rendering…" placeholder on the next frame.
        let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
        // Showing every file warms both files' blocks.
        state.show_whole(true);
        rebuild_window(&mut state);
        assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
        assert!(state.unstaged.cache.contains(cache_epoch(80), 1));

        let anchor = CommentAnchor {
            path: "src/b.txt".to_string(),
            side: LineSide::New,
            line: 1,
        };
        note(&mut state, &anchor, "look here");

        assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
        assert!(
            state.unstaged.cache.contains(cache_epoch(80), 1),
            "the commented file's render survives"
        );
        assert!(
            window_text(&state)
                .iter()
                .any(|row| row.contains("look here")),
            "and the comment is on screen"
        );
    }

    #[test]
    fn y_copies_every_comment_in_sidebar_order() {
        let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
        state.sidebar.set_selected(0, 18);
        rebuild_window(&mut state);

        // Nothing to copy yet.
        let command = handle_key(&mut state, KeyCode::Char('y'), 18);
        assert_eq!(command, AppCommand::Continue);
        assert_eq!(state.status.as_deref(), Some("No comments to copy"));

        let in_b = CommentAnchor {
            path: "src/b.txt".to_string(),
            side: LineSide::New,
            line: 3,
        };
        let in_a = CommentAnchor {
            path: "src/a.txt".to_string(),
            side: LineSide::Old,
            line: 3,
        };
        note(&mut state, &in_b, "second");
        note(&mut state, &in_a, "first");

        let command = handle_key(&mut state, KeyCode::Char('y'), 18);
        let text = match command {
            AppCommand::CopyToClipboard(text) => text,
            other => panic!("expected a clipboard copy, got {other:?}"),
        };
        assert_eq!(state.status.as_deref(), Some("Copied 2 comments"));
        // Repo-relative paths, correct sides, sidebar order.
        assert!(
            text.contains("src/a.txt:3\n- const x = 1;\nfirst\n"),
            "text was:\n{text}"
        );
        assert!(
            text.contains("src/b.txt:3\n+ const x = 2;\nsecond\n"),
            "text was:\n{text}"
        );
        assert!(text.find("\nfirst\n").unwrap() < text.find("\nsecond\n").unwrap());
    }

    #[test]
    fn shift_d_clears_every_comment_and_leaves_the_cache_untouched() {
        let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
        state.show_whole(true);
        rebuild_window(&mut state);

        // Nothing to clear yet.
        let command = handle_key(&mut state, KeyCode::Char('D'), 18);
        assert_eq!(command, AppCommand::Continue);
        assert_eq!(state.status.as_deref(), Some("No comments to clear"));

        let anchor = CommentAnchor {
            path: "src/b.txt".to_string(),
            side: LineSide::New,
            line: 1,
        };
        note(&mut state, &anchor, "look here");
        assert!(
            window_text(&state)
                .iter()
                .any(|row| row.contains("look here"))
        );

        let command = handle_key(&mut state, KeyCode::Char('D'), 18);
        assert_eq!(command, AppCommand::Continue);
        assert_eq!(state.status.as_deref(), Some("Cleared 1 comment"));
        assert!(state.comments.is_empty());
        // Comments are an overlay: clearing must not evict the diff cache.
        assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
        assert!(state.unstaged.cache.contains(cache_epoch(80), 1));
        // The note is gone from screen after the overlay re-renders.
        rebuild_window(&mut state);
        assert!(
            !window_text(&state)
                .iter()
                .any(|row| row.contains("look here")),
            "the cleared note must be off screen"
        );

        // A following copy has nothing to emit.
        let command = handle_key(&mut state, KeyCode::Char('y'), 18);
        assert_eq!(command, AppCommand::Continue);
        assert_eq!(state.status.as_deref(), Some("No comments to copy"));
    }

    #[test]
    fn a_failed_copy_is_reported_instead_of_success() {
        let mut state = diff_state(&[edited("app.rs")]);
        state.status = Some("Copied 1 comment".to_string());

        Mode::report_copy(&mut state, Err("no clipboard".to_string()));
        assert_eq!(state.status.as_deref(), Some("Copy failed: no clipboard"));

        Mode::report_copy(&mut state, Ok(()));
        assert_eq!(
            state.status.as_deref(),
            Some("Copy failed: no clipboard"),
            "a successful copy leaves the mode's own message in place"
        );
    }

    #[test]
    fn the_open_editor_captures_keys_that_are_normally_bindings() {
        let mut state = diff_state(&[edited("app.rs")]);
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

        assert!(!Mode::captures_text_input(&state));
        Mode::handle_key(&mut state, KeyCode::Char('c'), 18);
        assert!(
            Mode::captures_text_input(&state),
            "the shell must hand every key to the open editor"
        );

        for ch in "q?[]<>d".chars() {
            Mode::handle_key(&mut state, KeyCode::Char(ch), 18);
        }
        Mode::handle_key(&mut state, KeyCode::Enter, 18);

        assert!(!Mode::captures_text_input(&state));
        assert_eq!(state.comments.note(&anchor), Some("q?[]<>d"));
    }

    #[test]
    fn clicking_a_diff_line_moves_the_cursor_there() {
        let mut state = diff_state(&[edited("app.rs")]);
        let last_line_row = state
            .unstaged
            .rows()
            .iter()
            .rposition(|row| row.is_selectable())
            .unwrap();

        // The pane body starts below its title row and rule.
        let mouse = make_mouse(
            MouseEventKind::Down(MouseButton::Left),
            50,
            (last_line_row + 2) as u16,
        );
        handle_mouse(&mut state, mouse, 18);
        assert_eq!(state.unstaged.cursor.row, last_line_row);

        // A click on the file header only focuses the pane.
        let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 50, 1);
        handle_mouse(&mut state, mouse, 18);
        assert_eq!(state.unstaged.cursor.row, last_line_row);
    }

    #[test]
    fn a_wrapped_diff_line_still_takes_one_cursor_stop() {
        let mut state = diff_state(&[edited("app.rs")]);
        // A pane far narrower than the content wraps every diff line.
        state.unstaged.cached_width = 8;
        state.unstaged.cache.clear();
        rebuild_window(&mut state);

        let rows = state.unstaged.rows();
        let selectable = rows.iter().filter(|row| row.is_selectable()).count();
        assert_eq!(selectable, 4, "one stop per diff line, not per row");
        assert!(
            rows.len() > selectable + 3,
            "the narrow pane should have produced wrapped rows"
        );
    }

    #[test]
    fn comments_follow_their_line_when_the_working_tree_shifts() {
        let mut state = diff_state(&[edited("app.rs")]);
        // Comment on the added line, `const x = 2;` at new line 3.
        for _ in 0..3 {
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        note(&mut state, &anchor, "look here");

        // Two lines are inserted above it, so the same text is now line 5.
        let shifted = ResolvedFile {
            file: file_diff("app.rs"),
            before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
            after: "line zero\nline half\nline one\nline two\nconst x = 2;\nline four\n"
                .to_string(),
        };
        let model = model_from(&[shifted]);
        let sections = model.sections(&state.display_order);
        reanchor(&mut state.comments, &sections);
        state.model = model;
        state.unstaged.cache.clear();
        rebuild_window(&mut state);

        let moved = CommentAnchor {
            line: 5,
            ..anchor.clone()
        };
        assert_eq!(state.comments.note(&anchor), None);
        assert_eq!(state.comments.note(&moved), Some("look here"));
        // It still renders under its line, and is not outdated.
        let text = window_text(&state).join("\n");
        assert!(text.contains("look here"), "rendered as:\n{text}");
        assert!(!text.contains("outdated"), "rendered as:\n{text}");
    }

    #[test]
    fn a_comment_whose_line_changed_under_it_renders_outdated() {
        let mut state = diff_state(&[edited("app.rs")]);
        for _ in 0..3 {
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }
        let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
        note(&mut state, &anchor, "look here");

        // The commented line is rewritten in place: same number, new text,
        // and nothing else matches the snapshot, so it cannot be followed.
        state.model = model_from(&[ResolvedFile {
            file: file_diff("app.rs"),
            before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
            after: "line one\nline two\nconst x = 99;\nline four\n".to_string(),
        }]);
        let sections = state.model.sections(&state.display_order);
        reanchor(&mut state.comments, &sections);
        state.unstaged.cache.clear();
        rebuild_window(&mut state);

        let text = window_text(&state).join("\n");
        assert!(text.contains("look here"), "the note is kept:\n{text}");
        assert!(text.contains("outdated"), "and marked outdated:\n{text}");
    }

    #[test]
    fn a_reload_keeps_the_cursor_on_its_diff_line() {
        let mut state = diff_state(&[edited("app.rs")]);
        for _ in 0..2 {
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }
        let before = state.unstaged.cursor_anchor().cloned().unwrap();

        // A reload rebuilds every row from scratch.
        state.unstaged.carry_over(&Default::default());
        rebuild_window(&mut state);

        assert_eq!(state.unstaged.cursor_anchor(), Some(&before));
    }

    #[test]
    fn the_open_editor_shows_the_target_line_and_typed_text() {
        let mut state = diff_state(&[edited("src/app.rs")]);
        for _ in 0..2 {
            handle_key(&mut state, KeyCode::Char('j'), 18);
        }
        handle_key(&mut state, KeyCode::Char('c'), 18);
        type_text(&mut state, "look here");

        let screen = drawn_screen(&mut state);
        assert!(screen.contains("src/app.rs:3"), "screen was:\n{screen}");
        assert!(screen.contains("look here"));
        assert!(screen.contains("Enter save"));
    }

    #[test]
    fn the_diff_pane_footer_shows_the_copy_status() {
        let mut state = diff_state(&[edited("app.rs")]);
        handle_key(&mut state, KeyCode::Char('y'), 18);
        assert!(drawn_screen(&mut state).contains("No comments to copy"));
    }

    #[test]
    fn the_diff_pane_footer_shows_why_a_command_failed() {
        let mut state = diff_state(&[edited("app.rs")]);
        Mode::report_command(&mut state, Err("boom".to_string()));
        assert!(drawn_screen(&mut state).contains("Command failed: boom"));
    }

    /// Build a model from resolved files, as `make_state` does.
    /// Draw one frame of Files mode and return the flattened screen text.
    fn drawn_screen(mode: &mut FilesMode) -> String {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::layout::{Constraint, Direction, Layout};

        let theme = Theme::default();
        let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
        mode.assemble(Column::Unstaged, 67, &theme, DrawBudget::Fast);
        wait_for_render(&mut mode.unstaged);
        term.draw(|frame| {
            let area = frame.area();
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(30), Constraint::Min(10)])
                .split(area);
            mode.draw(frame, cols[0], cols[1], &theme, DrawBudget::Full);
        })
        .unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn error_mode_draws_message_not_no_changes() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::layout::{Constraint, Direction, Layout};

        let theme = Theme::default();
        let mut mode = FilesMode::error(
            &theme,
            80,
            "missing index blob deadbeef\nhint: try again".to_string(),
        );
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| {
            let area = f.area();
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(28), Constraint::Min(10)])
                .split(area);
            mode.draw(f, cols[0], cols[1], &theme, DrawBudget::Full);
        })
        .unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            text.contains("missing index blob"),
            "error message missing: {text:?}"
        );
        assert!(
            text.contains("hint: try again"),
            "hint line missing: {text:?}"
        );
        assert!(
            !text.contains("No local changes."),
            "error state must not show the clean message: {text:?}"
        );
    }

    #[test]
    fn pane_at_returns_correct_focus() {
        let resolved = vec![ResolvedFile {
            file: file_diff("a.txt"),
            before: "a\n".to_string(),
            after: "b\n".to_string(),
        }];
        let state = make_state_with_rects(&resolved);
        assert_eq!(pane_at(&state, 5, 5), Some(Focus::Sidebar));
        assert_eq!(pane_at(&state, 50, 5), Some(Focus::Diff));
        assert_eq!(pane_at(&state, 200, 200), None);
    }

    #[test]
    fn click_focuses_pane() {
        let resolved = vec![ResolvedFile {
            file: file_diff("a.txt"),
            before: "a\n".to_string(),
            after: "b\n".to_string(),
        }];
        let mut state = make_state_with_rects(&resolved);
        assert_eq!(state.focus, Focus::Sidebar);

        let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 50, 5);
        handle_mouse(&mut state, mouse, 18);
        assert_eq!(state.focus, Focus::Diff);

        let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 5, 5);
        handle_mouse(&mut state, mouse, 18);
        assert_eq!(state.focus, Focus::Sidebar);
    }

    #[test]
    fn click_outside_panes_is_noop() {
        let resolved = vec![ResolvedFile {
            file: file_diff("a.txt"),
            before: "a\n".to_string(),
            after: "b\n".to_string(),
        }];
        let mut state = make_state_with_rects(&resolved);
        state.focus = Focus::Sidebar;
        let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 200, 200);
        handle_mouse(&mut state, mouse, 18);
        assert_eq!(state.focus, Focus::Sidebar);
    }

    #[test]
    fn command_target_none_without_repo() {
        let resolved = vec![ResolvedFile {
            file: file_diff("a.txt"),
            before: "a\n".to_string(),
            after: "b\n".to_string(),
        }];
        let state = make_state(&resolved);
        // Without a repo there is no on-disk path.
        assert_eq!(Mode::command_target(&state), None);
    }

    #[test]
    fn a_new_watcher_restarts_the_language_servers_that_watch_files() {
        let dir = tempfile::tempdir().unwrap();
        let _repo = init_repo(dir.path());
        let mut state = FilesMode::discover_at(dir.path(), &Theme::default(), 80, Backend::Git);
        let (lsp, record) = crate::lsp::fake::lsp(
            dir.path(),
            serde_json::json!({}),
            crate::lsp::fake::watching(serde_json::json!([{ "globPattern": "**/*.rs" }])),
        );
        state.attach_servers(Some((lsp.clone(), dir.path().to_path_buf())));
        lsp.warm(deltoids::Language::Rust);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !record.replied("register") {
            assert!(std::time::Instant::now() < deadline, "never registered");
            std::thread::sleep(std::time::Duration::from_millis(5));
            lsp.poll();
        }

        // No healthy watcher: what changed until a new one runs is unknown.
        state._watcher = None;
        Mode::watch(&mut state).unwrap();
        lsp.poll();
        assert_eq!(record.launches(), 2);
    }

    #[test]
    fn command_target_joins_workdir_for_selected_file() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");
        std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
        stage_all(&repo);

        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let input = wrapper.repo().working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(wrapper.repo()),
            std::collections::HashMap::new(),
        );
        let expected = wrapper.repo().workdir().unwrap().join("a.txt");
        let state = FilesMode::new(
            model,
            Patches::net(&input),
            Some(wrapper),
            &Theme::default(),
            80,
        );

        assert_eq!(
            Mode::command_target(&state),
            Some(CommandTarget {
                path: expected,
                line: None,
                commit: None,
            })
        );
    }

    /// The reload viewport used by the startup self-heal tests.
    fn reload_vp() -> Viewport {
        Viewport {
            height: 20,
            diff_width: 80,
        }
    }

    #[test]
    fn staging_only_reload_updates_the_view_once() {
        let dir = tempfile::tempdir().unwrap();
        let raw = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
        stage_all(&raw);
        commit_index(&raw, "initial");
        std::fs::write(dir.path().join("a.txt"), "after\n").unwrap();
        raw.blob(b"after\n");
        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let (input, model) = FilesMode::try_model(&wrapper).unwrap();
        let theme = theme();
        let mut mode = FilesMode::new(model, input.clone(), Some(wrapper), &theme, 80);
        let selected = mode.command_target();
        assert!(!mode.reload(reload_vp(), &theme).unwrap());
        stage_all(&raw);
        assert!(mode.reload(reload_vp(), &theme).unwrap());
        assert_eq!(mode.last_input, input);
        assert_eq!(mode.command_target(), selected);
        let status = mode.model.stages.get("a.txt").unwrap();
        assert_eq!(status.staged, Some(crate::sidebar::ChangeKind::Modified));
        assert_eq!(status.unstaged, None);
        assert!(!mode.reload(reload_vp(), &theme).unwrap());
    }

    #[test]
    fn failed_snapshot_retains_live_view_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let raw = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
        stage_all(&raw);
        commit_index(&raw, "initial");
        std::fs::write(dir.path().join("a.txt"), "after\n").unwrap();
        raw.blob(b"after\n");
        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let (input, model) = FilesMode::try_model(&wrapper).unwrap();
        let stages = model.stages.clone();
        let theme = theme();
        let mut mode = FilesMode::new(model, input.clone(), Some(wrapper), &theme, 80);
        let reference = raw.git(&["symbolic-ref", "HEAD"]);
        let path = raw.git_dir().join(reference);
        let original = std::fs::read(&path).unwrap();
        std::fs::write(&path, "not-an-object-id\n").unwrap();
        assert!(!mode.reload(reload_vp(), &theme).unwrap());
        assert_eq!(mode.last_input, input);
        assert_eq!(mode.model.stages, stages);
        assert!(mode.retry_reload());
        std::fs::write(path, original).unwrap();
        assert!(!mode.reload(reload_vp(), &theme).unwrap());
        assert!(!mode.retry_reload());
    }

    #[test]
    fn snapshot_failure_at_startup_recovers_from_loading() {
        let dir = tempfile::tempdir().unwrap();
        let raw = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
        stage_all(&raw);
        commit_index(&raw, "initial");
        let path = raw.git_dir().join(raw.git(&["symbolic-ref", "HEAD"]));
        let original = std::fs::read(&path).unwrap();
        std::fs::write(&path, "not-an-object-id\n").unwrap();
        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        assert!(FilesMode::try_model(&wrapper).is_err());
        let theme = theme();
        let mut mode = FilesMode::loading(wrapper, &theme, 80);
        assert!(!mode.reload(reload_vp(), &theme).unwrap());
        assert!(mode.startup_pending);
        std::fs::write(path, original).unwrap();
        assert!(mode.reload(reload_vp(), &theme).unwrap());
        assert!(!mode.startup_pending);
        assert!(!mode.retry_reload());
    }

    #[test]
    fn loading_and_build_errors_are_never_clean() {
        let theme = Theme::default();
        assert!(FilesMode::empty(&theme, 80).is_clean());
        assert!(!FilesMode::error(&theme, 80, "boom".into()).is_clean());
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let vcs = Vcs::discover_at(dir.path()).unwrap();
        assert!(!FilesMode::loading(vcs, &theme, 80).is_clean());
    }

    #[test]
    fn loading_mode_is_reloadable_and_self_heals_to_live_diff() {
        // A repo-backed startup that opened in Loading is non-static and
        // reloadable; the first successful reload promotes it to a live
        // diff and clears the loading banner. This is the deterministic
        // proof of the startup self-heal.
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");
        std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
        stage_all(&repo);

        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let theme = Theme::default();
        let mut mode = FilesMode::loading(wrapper, &theme, 80);

        assert!(mode.vcs.is_some(), "loading mode must be reloadable");
        assert!(mode.startup_pending, "loading mode is pending");
        assert!(mode.model.files.is_empty(), "loading mode has no files yet");

        let changed = mode.reload(reload_vp(), &theme).unwrap();
        assert!(changed, "first successful reload must rebuild");
        assert!(
            !mode.startup_pending,
            "a live diff clears the loading state"
        );
        assert_eq!(mode.model.files.len(), 1, "the diff is now live");
        assert_eq!(
            crate::sidebar::display_path(&mode.model.files[0].file),
            "a.txt"
        );
    }

    #[test]
    fn loading_mode_resolves_clean_tree_to_no_changes() {
        // A startup that opened Loading but whose tree is actually clean
        // resolves out of Loading on the first tick (an Unchanged outcome
        // at the empty sentinel confirms a clean tree).
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let theme = Theme::default();
        let mut mode = FilesMode::loading(wrapper, &theme, 80);

        let changed = mode.reload(reload_vp(), &theme).unwrap();
        assert!(changed, "leaving Loading changes the visible state");
        assert!(
            !mode.startup_pending,
            "a confirmed clean tree leaves Loading"
        );
        assert!(mode.vcs.is_some(), "a clean tree is still watchable");
    }

    #[test]
    fn loading_mode_keeps_loading_on_failure_within_window() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let theme = Theme::default();
        let mut mode = FilesMode::loading(wrapper, &theme, 80);

        // A fresh failure (loading_since is now) must not degrade.
        let changed = mode.resolve_reload(
            ReloadOutcome::Failed("transient race".to_string()),
            &theme,
            80,
        );
        assert!(!changed);
        assert!(mode.startup_pending, "a fresh failure keeps Loading");
        assert!(mode.vcs.is_some(), "a fresh failure stays reloadable");
    }

    #[test]
    fn loading_mode_degrades_to_error_after_window() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let wrapper = Vcs::discover_at(dir.path()).unwrap();
        let theme = Theme::default();
        let mut mode = FilesMode::loading(wrapper, &theme, 80);

        // Pretend the loading window has already elapsed (the machine has
        // been up far longer than the timeout, so this never underflows).
        mode.loading_since = Some(Instant::now() - STARTUP_LOADING_TIMEOUT * 2);

        let changed = mode.resolve_reload(
            ReloadOutcome::Failed("failed to read working-tree snapshot".to_string()),
            &theme,
            80,
        );
        assert!(changed, "the error state requires a repaint");
        assert!(
            mode.vcs.is_none(),
            "a failure that persists past the window degrades to a static error"
        );
        assert!(
            !mode.startup_pending,
            "the degraded state is no longer loading"
        );
    }
}
