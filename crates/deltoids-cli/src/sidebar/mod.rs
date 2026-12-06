//! Lazygit-inspired left sidebar for `rv`: a scrollable file tree with
//! status badges, nerd-font icons, and per-file line-delta counts.
//!
//! Public entry points:
//!
//! - [`Sidebar::build`] — construct from a slice of [`SidebarFile`]s.
//! - [`Sidebar::rows`] — pre-styled rows ready to render in a
//!   [`ratatui::widgets::Paragraph`].
//! - [`Sidebar::selected_file_index`] — index into the original file
//!   slice, or `None` when a directory row is selected.
//! - [`Sidebar::move_up`] / [`Sidebar::move_down`] / [`Sidebar::top`] /
//!   [`Sidebar::bottom`] / [`Sidebar::page_up`] / [`Sidebar::page_down`]
//!   — navigation over visible rows (files and directories).
//! - [`Sidebar::toggle_selected_dir`] — fold or unfold the selected
//!   directory; [`Sidebar::click`] selects a row and folds or unfolds
//!   a directory clicked on its arrow; [`Sidebar::folds`] / [`Sidebar::apply_folds`] carry
//!   folds into a rebuilt sidebar.
//! - [`Sidebar::scroll`] — current scroll offset (auto-tracked to keep
//!   selection visible).
//! - [`Sidebar::row_count`] — visible rows (rows under a folded
//!   directory are hidden).
//! - [`Sidebar::set_root`] / [`Sidebar::root_selected`] — a [`Root`] row
//!   above the tree for the commit or branch under review; selecting it
//!   selects no files.
//!
//! ## Module layout
//!
//! Split by concern:
//!
//! - [`status`] — file classification (status, modes, preamble metadata)
//!   and [`display_path`].
//! - [`tree`] — path-tree construction and the [`Row`] list.
//! - [`icons`] — nerd-font glyph tables and [`IconMode`].
//! - [`render`] — turning a row into a styled line.
//!
//! This module owns the [`Sidebar`] state itself: selection, scroll, the
//! cached rendered lines, and the navigation/selection-range interface.

use std::collections::BTreeSet;
use std::ops::Range;

use deltoids::Theme;
use ratatui::text::Line;

mod icons;
mod render;
mod status;
#[cfg(test)]
mod test_support;
mod tree;

pub use icons::{IconMode, file_icon, filter_icon, symlink_icon};
pub use render::{render_note, status_color};
pub use status::{
    ChangeKind, DirStage, FileMetadata, FileMode, FileStatus, ModeChange, SidebarFile, StageStatus,
    display_path, file_metadata, file_status, is_binary_marker,
};

use render::{arrow_columns, copy_origin, rename_leaf, render_row};
use tree::{Row, build_rows};

/// The row above the file tree that stands for the commit or branch
/// under review. Selecting it selects no files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    /// The panel title names the commit, so the row shows its subject.
    Commit {
        subject: String,
    },
    Branch {
        name: String,
        commits: usize,
    },
    /// The panel title names the pull request, so the row shows its
    /// number and title.
    PullRequest {
        number: u64,
        title: String,
    },
}

/// Aggregate statistics about the resolved file set, summarised for
/// display below the sidebar (total file count plus cumulative line
/// deltas across all files).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Totals {
    pub files: usize,
    pub added: usize,
    pub deleted: usize,
}

/// Pre-rendered rows + selection + scroll. Driven by the rv main loop:
/// build once per resolved file set, then call `move_*` and `rows()`
/// each frame.
///
/// Positions in the interface (`selected`, `scroll`, `row_count`,
/// `rows`, `set_selected`) count visible rows only: rows under a folded
/// directory are skipped. Subtree queries (`selection_display_range`,
/// `display_order`, `nearest_file_index`) still see every file.
#[derive(Debug)]
pub struct Sidebar {
    /// Every row of the tree, folded or not.
    rows: Vec<Row>,
    /// Workdir-relative path of each directory row; `None` for files.
    dir_paths: Vec<Option<String>>,
    /// Row indices currently shown, in order.
    visible: Vec<usize>,
    /// Paths of folded directories.
    folds: Folds,
    /// Visible position of the highlighted row.
    selected: usize,
    /// First visible position in the viewport.
    scroll: usize,
    /// One cached line per visible row, regenerated whenever `selected`,
    /// the folds, or the staging data change.
    rendered: Vec<Line<'static>>,
    rendered_notes: Vec<Option<Line<'static>>>,
    /// Captured at build time so tests can supply specific values.
    icons: IconMode,
    /// Per-row display data, indexed like `rows`.
    file_meta: Vec<FileRowMeta>,
    /// Theme stored so re-rendering on selection change is self-contained.
    theme: Theme,
    /// Aggregate statistics computed at build time.
    totals: Totals,
    /// The row above the tree, kept across rebuilds.
    root: Option<Root>,
}

/// The set of folded directories, carried from one sidebar to the next
/// when the file set is rebuilt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folds(BTreeSet<String>);

/// `level`: 0 straightforward (no dot), 1 careful, 2 critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowNote {
    pub tag: &'static str,
    pub level: u8,
    pub low: bool,
}

#[derive(Debug, Clone)]
pub(super) struct FileRowMeta {
    /// `None` for directory rows.
    pub(super) status: Option<FileStatus>,
    /// Two-column git staging status. `None` for directory rows and for
    /// files outside a repo, where the single-letter `status`
    /// badge is used instead.
    pub(super) stage: Option<StageStatus>,
    /// Aggregate staging state across a directory's subtree. `Some` only
    /// for directory rows that have stage data; `None` for file rows and
    /// for directories with no stage data (no repo), which
    /// keep the muted directory styling.
    pub(super) dir_stage: Option<DirStage>,
    /// `None` for directory rows.
    pub(super) deltas: Option<(usize, usize)>,
    /// `Some((old, new))` for renamed *and* copied files; the row
    /// label shows `old → new` instead of just `new`.
    pub(super) rename: Option<(String, String)>,
    /// Binary / mode-change / submodule flags pulled from the diff
    /// preamble. Empty for directory rows.
    pub(super) extra: FileMetadata,
    pub(super) note: Option<RowNote>,
    /// An unchanged file a jump opened, not a change.
    pub(super) visited: bool,
    /// A change the reviewer marked as reviewed.
    pub(super) reviewed: bool,
}

impl FileRowMeta {
    fn empty() -> Self {
        Self {
            status: None,
            stage: None,
            dir_stage: None,
            deltas: None,
            rename: None,
            extra: FileMetadata::default(),
            note: None,
            visited: false,
            reviewed: false,
        }
    }
}

impl Sidebar {
    /// Build the sidebar from a slice of files plus a theme. Captures the
    /// icon mode from the environment.
    pub fn build(files: &[SidebarFile<'_>], theme: &Theme) -> Self {
        Self::build_with_icons(files, theme, IconMode::from_env())
    }

    /// Same as `build` but with an explicit icon mode (for tests).
    pub fn build_with_icons(files: &[SidebarFile<'_>], theme: &Theme, icons: IconMode) -> Self {
        Self::from_rows(files, theme, icons, build_rows(files, &[]))
    }

    pub fn build_hiding(
        files: &[SidebarFile<'_>],
        theme: &Theme,
        icons: IconMode,
        hidden: &[bool],
    ) -> Self {
        Self::from_rows(files, theme, icons, build_rows(files, hidden))
    }

    /// The same sidebar over `files` with `hidden` left out. A root row
    /// stays, selected as on [`Self::set_root`].
    pub fn rebuilt(&self, files: &[SidebarFile<'_>], hidden: &[bool]) -> Self {
        let mut sidebar = Self::build_hiding(files, &self.theme, self.icons, hidden);
        if let Some(root) = &self.root {
            sidebar.set_root(root.clone());
        }
        sidebar
    }

    /// Draw the rows with `theme` from now on, also after a rebuild.
    pub fn set_theme(&mut self, theme: &Theme) {
        if self.theme != *theme {
            self.theme = theme.clone();
            self.render_all();
        }
    }

    /// Put `root` above the tree, a rule between them, and select it.
    pub fn set_root(&mut self, root: Root) {
        self.rows.splice(0..0, [Row::Root(root.clone()), Row::Rule]);
        self.file_meta
            .splice(0..0, [FileRowMeta::empty(), FileRowMeta::empty()]);
        self.dir_paths.splice(0..0, [None, None]);
        self.root = Some(root);
        self.scroll = 0;
        self.refold(0, 1);
    }

    /// Visible position of the rule under the root row, which the pane
    /// draws across its borders.
    pub fn rule_position(&self) -> Option<usize> {
        self.visible
            .iter()
            .position(|&row| matches!(self.rows[row], Row::Rule))
    }

    /// `target`, or the row past the rule on the way from the selection
    /// when `target` is the rule.
    fn past_rule(&self, target: usize) -> usize {
        if self.rule_position() != Some(target) {
            return target;
        }
        if target > self.selected && target + 1 < self.visible.len() {
            target + 1
        } else {
            target.saturating_sub(1)
        }
    }

    /// Whether the root row is selected.
    pub fn root_selected(&self) -> bool {
        self.selected_row()
            .is_some_and(|row| matches!(self.rows[row], Row::Root(_)))
    }

    fn from_rows(
        files: &[SidebarFile<'_>],
        theme: &Theme,
        icons: IconMode,
        rows: Vec<Row>,
    ) -> Self {
        let stages: Vec<_> = files.iter().map(|file| file.stage).collect();
        let file_meta = rows
            .iter()
            .enumerate()
            .map(|(idx, row)| match row {
                Row::Dir { .. } | Row::Root(_) | Row::Rule => FileRowMeta {
                    dir_stage: dir_aggregate(&rows, &stages, idx),
                    ..FileRowMeta::empty()
                },
                Row::File { file_index, .. } => {
                    let f = &files[*file_index];
                    let status = file_status(f.file);
                    let rename = match status {
                        FileStatus::Renamed => f
                            .file
                            .rename_from
                            .as_ref()
                            .map(|old| (rename_leaf(old), rename_leaf(&f.file.new_path))),
                        FileStatus::Copied => copy_origin(f.file)
                            .map(|old| (rename_leaf(&old), rename_leaf(&f.file.new_path))),
                        _ => None,
                    };
                    FileRowMeta {
                        status: Some(status),
                        stage: f.stage,
                        dir_stage: None,
                        deltas: Some((f.added, f.deleted)),
                        rename,
                        extra: file_metadata(f.file),
                        note: None,
                        visited: false,
                        reviewed: false,
                    }
                }
            })
            .collect::<Vec<_>>();

        let selected = rows
            .iter()
            .position(|row| matches!(row, Row::File { .. }))
            .unwrap_or(0);

        let totals = Totals {
            files: files.len(),
            added: files.iter().map(|f| f.added).sum(),
            deleted: files.iter().map(|f| f.deleted).sum(),
        };

        let mut sidebar = Self {
            dir_paths: dir_paths(&rows),
            visible: (0..rows.len()).collect(),
            rows,
            folds: Folds::default(),
            selected,
            scroll: 0,
            rendered: Vec::new(),
            rendered_notes: Vec::new(),
            icons,
            file_meta,
            theme: theme.clone(),
            totals,
            root: None,
        };
        sidebar.render_all();
        sidebar
    }

    /// Update staging columns without rebuilding rows or moving selection and scroll.
    pub fn update_staging(&mut self, stages: &[Option<StageStatus>]) {
        for (index, row) in self.rows.iter().enumerate() {
            match row {
                Row::File { file_index, .. } => self.file_meta[index].stage = stages[*file_index],
                Row::Dir { .. } | Row::Root(_) | Row::Rule => {
                    self.file_meta[index].dir_stage = dir_aggregate(&self.rows, stages, index)
                }
            }
        }
        self.render_all();
    }

    /// Re-renders in place; selection and scroll stay.
    pub fn update_notes(&mut self, notes: &[Option<RowNote>]) {
        for (index, row) in self.rows.iter().enumerate() {
            if let Row::File { file_index, .. } = row {
                self.file_meta[index].note = notes.get(*file_index).copied().flatten();
            }
        }
        self.render_all();
    }

    /// Mark the files a jump opened (`visited[file_index]`): their rows
    /// say so, and the totals leave them out. Re-renders in place.
    pub fn set_visited(&mut self, visited: &[bool]) {
        let mut count = 0;
        for (index, row) in self.rows.iter().enumerate() {
            if let Row::File { file_index, .. } = row {
                let is_visited = visited.get(*file_index).copied().unwrap_or(false);
                self.file_meta[index].visited = is_visited;
                count += usize::from(is_visited);
            }
        }
        self.totals.files = self.file_count() - count;
        self.render_all();
    }

    /// Mark the files reviewed (`reviewed[file_index]`): their rows show
    /// a check in place of the status letter.
    pub fn set_reviewed(&mut self, reviewed: &[bool]) {
        for (index, row) in self.rows.iter().enumerate() {
            if let Row::File { file_index, .. } = row {
                self.file_meta[index].reviewed =
                    reviewed.get(*file_index).copied().unwrap_or(false);
            }
        }
        self.render_all();
    }

    fn file_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, Row::File { .. }))
            .count()
    }

    /// File count + aggregate `+`/`-` totals, computed at build time.
    pub fn totals(&self) -> Totals {
        self.totals
    }

    /// Files with staged changes, all or some.
    pub fn staged_count(&self) -> usize {
        self.rows
            .iter()
            .zip(&self.file_meta)
            .filter(|(row, meta)| {
                matches!(row, Row::File { .. }) && meta.stage.is_some_and(StageStatus::is_staged)
            })
            .count()
    }

    /// Number of visible rows (dirs + files outside folded directories).
    pub fn row_count(&self) -> usize {
        self.visible.len()
    }

    /// File indices (into the original `&[SidebarFile]` slice) in the
    /// order they appear in the tree, including files inside folded
    /// directories.
    ///
    /// Used by the rv main loop to render diff content in tree order so
    /// the diff pane's vertical layout always matches the sidebar.
    pub fn display_order(&self) -> Vec<usize> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::File { file_index, .. } => Some(*file_index),
                _ => None,
            })
            .collect()
    }

    /// Pre-styled visible rows ready for a `Paragraph`. Borrowed; owned
    /// by the sidebar.
    pub fn rows(&self) -> &[Line<'static>] {
        &self.rendered
    }

    /// Drawn apart from the rows so the pane can align them right.
    pub fn row_notes(&self) -> &[Option<Line<'static>>] {
        &self.rendered_notes
    }

    /// Currently-selected visible position.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Index into `rows` of the selected row.
    fn selected_row(&self) -> Option<usize> {
        self.visible.get(self.selected).copied()
    }

    /// Index into the original `&[SidebarFile]` slice for the selected
    /// row, or `None` when a directory row is selected.
    ///
    /// Production code uses [`Sidebar::nearest_file_index`] instead, so
    /// the diff pane stays in sync as the user traverses dirs; this
    /// stricter accessor is kept for tests and for callers that want to
    /// distinguish "a file is selected" from "a directory is selected".
    #[allow(dead_code)]
    pub fn selected_file_index(&self) -> Option<usize> {
        match self.rows.get(self.selected_row()?) {
            Some(Row::File { file_index, .. }) => Some(*file_index),
            _ => None,
        }
    }

    /// First visible position in the viewport. Auto-tracked by the move
    /// methods so the selection always stays in view.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Workdir-relative identity of the selected directory, including collapsed chains.
    pub fn selected_directory_path(&self) -> Option<String> {
        self.dir_paths.get(self.selected_row()?)?.clone()
    }

    /// Restore a directory selection after rebuilding the tree. A
    /// directory inside a folded one selects the folded ancestor.
    pub fn select_directory_path(&mut self, path: &str, viewport: usize) -> bool {
        let Some(row) = self
            .dir_paths
            .iter()
            .position(|dir| dir.as_deref() == Some(path))
        else {
            return false;
        };
        self.set_selected(self.position_of_row(row), viewport);
        true
    }

    /// Fold the selected directory, or unfold it when already folded.
    /// Returns `false` (and does nothing) on a file row.
    pub fn toggle_selected_dir(&mut self, viewport: usize) -> bool {
        let Some(row) = self.selected_row() else {
            return false;
        };
        let Some(path) = self.dir_paths[row].clone() else {
            return false;
        };
        if !self.folds.0.remove(&path) {
            self.folds.0.insert(path);
        }
        self.refold(row, viewport);
        true
    }

    /// Select the visible row at `position`, and fold or unfold it when
    /// it is a directory and `column` (counted from the row's first cell)
    /// falls on its arrow. Returns `false` when no row is there.
    pub fn click(&mut self, position: usize, column: usize, viewport: usize) -> bool {
        let Some(&row) = self.visible.get(position) else {
            return false;
        };
        if matches!(self.rows[row], Row::Rule) {
            return false;
        }
        self.set_selected(position, viewport);
        if let Row::Dir { depth, .. } = &self.rows[row]
            && arrow_columns(*depth).contains(&column)
        {
            self.toggle_selected_dir(viewport);
        }
        true
    }

    /// The folded directories, to carry into a rebuilt sidebar.
    pub fn folds(&self) -> Folds {
        self.folds.clone()
    }

    /// Fold the directories in `folds` that exist in this tree. Keeps
    /// the selected row, or its folded ancestor when it becomes hidden.
    pub fn apply_folds(&mut self, folds: Folds, viewport: usize) {
        let mut paths = folds.0;
        paths.retain(|path| self.dir_paths.iter().flatten().any(|dir| dir == path));
        self.folds = Folds(paths);
        let row = self.selected_row().unwrap_or(0);
        self.refold(row, viewport);
    }

    /// Recompute visibility after the folds changed, keeping `row` (or
    /// its folded ancestor) selected.
    fn refold(&mut self, row: usize, viewport: usize) {
        let mut visible = Vec::with_capacity(self.rows.len());
        let mut folded_depth: Option<usize> = None;
        for (index, candidate) in self.rows.iter().enumerate() {
            let depth = row_depth(candidate);
            if folded_depth.is_some_and(|folded| depth > folded) {
                continue;
            }
            folded_depth = None;
            visible.push(index);
            if self.is_folded(index) {
                folded_depth = Some(depth);
            }
        }
        self.visible = visible;
        self.selected = self.position_of_row(row);
        self.scroll = self.scroll.min(self.selected);
        self.adjust_scroll(viewport);
        self.render_all();
    }

    fn is_folded(&self, row: usize) -> bool {
        self.dir_paths[row]
            .as_ref()
            .is_some_and(|path| self.folds.0.contains(path))
    }

    /// Visible position of `row`, or of the folded directory that hides it.
    fn position_of_row(&self, row: usize) -> usize {
        self.visible
            .partition_point(|&index| index <= row)
            .saturating_sub(1)
    }

    /// Input index of the file the diff pane should snap to for the
    /// current selection.
    ///
    /// On a file row this is just the selected file. On a directory
    /// row it's the first file inside that directory's subtree (the
    /// next file row at or after the selection — since each directory
    /// header is followed by its contents). `None` only when there are
    /// no files at all.
    pub fn nearest_file_index(&self) -> Option<usize> {
        let selected = self.selected_row()?;
        if self.root_selected() {
            return None;
        }
        self.rows.iter().skip(selected).find_map(|r| match r {
            Row::File { file_index, .. } => Some(*file_index),
            Row::Dir { .. } | Row::Root(_) | Row::Rule => None,
        })
    }

    /// Display-order positions of files matching the current selection.
    ///
    /// - File row: a single-element range covering just that file.
    /// - Directory row: the contiguous range of every file inside the
    ///   subtree, folded or not.
    /// - No files at all: `None`.
    ///
    /// Either way, the renderer can slice the diff lines between the
    /// range's first file offset and the line just before the next
    /// file's separator. This is the single source of truth for the
    /// diff pane's filter.
    pub fn selection_display_range(&self) -> Option<Range<usize>> {
        let row = self.selected_row()?;
        match self.rows[row] {
            Row::Root(_) | Row::Rule => None,
            Row::Dir { depth, .. } => self.subtree_range_for_dir(row, depth),
            Row::File { .. } => {
                let start = self.files_before(row);
                Some(start..start + 1)
            }
        }
    }

    /// Display-order range covering the subtree files of the directory
    /// at `dir_row`.
    ///
    /// Walks rows after the directory header until it hits one at or
    /// above the parent's depth. Returns `None` when the subtree is
    /// empty (defensive — directories are only emitted when they
    /// contain files).
    fn subtree_range_for_dir(&self, dir_row: usize, parent_depth: usize) -> Option<Range<usize>> {
        let start = self.files_before(dir_row);
        let count = self.rows[dir_row + 1..]
            .iter()
            .take_while(|row| row_depth(row) > parent_depth)
            .filter(|row| matches!(row, Row::File { .. }))
            .count();
        (count > 0).then_some(start..start + count)
    }

    /// Count of file rows strictly before `row_idx`. Equivalent to
    /// the file's position in display order when `row_idx` is itself
    /// a file row.
    fn files_before(&self, row_idx: usize) -> usize {
        self.rows[..row_idx]
            .iter()
            .filter(|r| matches!(r, Row::File { .. }))
            .count()
    }

    /// Move to the next visible row (file or directory).
    pub fn move_down(&mut self, viewport: usize) {
        if self.selected + 1 < self.visible.len() {
            self.set_selected(self.selected + 1, viewport);
        }
    }

    /// Move to the previous visible row (file or directory).
    pub fn move_up(&mut self, viewport: usize) {
        if self.selected > 0 {
            self.set_selected(self.selected - 1, viewport);
        }
    }

    /// Jump to the first row.
    pub fn top(&mut self, viewport: usize) {
        if !self.visible.is_empty() {
            self.set_selected(0, viewport);
        }
    }

    /// Jump to the last visible row.
    pub fn bottom(&mut self, viewport: usize) {
        if let Some(last) = self.visible.len().checked_sub(1) {
            self.set_selected(last, viewport);
        }
    }

    /// Move down by `viewport` rows, clamped at the last visible row.
    pub fn page_down(&mut self, viewport: usize) {
        let target = self
            .selected
            .saturating_add(viewport.max(1))
            .min(self.visible.len().saturating_sub(1));
        self.set_selected(target, viewport);
    }

    /// Move up by `viewport` rows, clamped at the first row.
    pub fn page_up(&mut self, viewport: usize) {
        let target = self.selected.saturating_sub(viewport.max(1));
        self.set_selected(target, viewport);
    }

    /// Select the row for the file with input index `file_index`, or the
    /// folded directory that hides it. Returns `true` when a matching
    /// file row was found. No-op (returns `false`) when no row owns that
    /// file index.
    pub fn select_file_index(&mut self, file_index: usize, viewport: usize) -> bool {
        let row = self
            .rows
            .iter()
            .position(|r| matches!(r, Row::File { file_index: fi, .. } if *fi == file_index));
        match row {
            Some(row) => {
                self.set_selected(self.position_of_row(row), viewport);
                true
            }
            None => false,
        }
    }

    /// Select the visible row at position `target`.
    pub fn set_selected(&mut self, target: usize, viewport: usize) {
        let target = self.past_rule(target);
        if target == self.selected {
            return;
        }
        let previous = self.selected;
        self.selected = target;
        self.adjust_scroll(viewport);
        for position in [previous, target] {
            if position < self.visible.len() {
                self.rendered[position] = self.render_position(position);
                self.rendered_notes[position] = self.render_note_at(position);
            }
        }
    }

    /// Scroll just enough to show the selection in a pane `viewport`
    /// rows tall, as after the pane shrinks.
    pub fn reveal_selected(&mut self, viewport: usize) {
        self.adjust_scroll(viewport);
    }

    /// Keep the selected row inside `[scroll, scroll + viewport)`.
    fn adjust_scroll(&mut self, viewport: usize) {
        let viewport = viewport.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + viewport {
            self.scroll = self.selected + 1 - viewport;
        }
    }

    fn render_position(&self, position: usize) -> Line<'static> {
        let index = self.visible[position];
        render_row(
            &self.rows[index],
            &self.file_meta[index],
            position == self.selected,
            self.is_folded(index),
            self.icons,
            &self.theme,
        )
    }

    fn render_note_at(&self, position: usize) -> Option<Line<'static>> {
        let note = self.file_meta[self.visible[position]].note?;
        Some(render_note(
            &note,
            position == self.selected,
            true,
            &self.theme,
        ))
    }

    fn render_all(&mut self) {
        self.rendered = (0..self.visible.len())
            .map(|position| self.render_position(position))
            .collect();
        self.rendered_notes = (0..self.visible.len())
            .map(|position| self.render_note_at(position))
            .collect();
    }
}

fn row_depth(row: &Row) -> usize {
    match row {
        Row::Dir { depth, .. } | Row::File { depth, .. } => *depth,
        Row::Root(_) | Row::Rule => 0,
    }
}

/// Workdir-relative path of every directory row (the concatenated
/// labels of its ancestors and itself); `None` for file rows.
fn dir_paths(rows: &[Row]) -> Vec<Option<String>> {
    let mut parents: Vec<&str> = Vec::new();
    rows.iter()
        .map(|row| match row {
            Row::Dir { label, depth } => {
                parents.truncate(*depth);
                parents.push(label);
                Some(parents.concat())
            }
            Row::File { .. } | Row::Root(_) | Row::Rule => None,
        })
        .collect()
}

/// Fold the staging state of every file beneath the directory row at
/// `dir_idx` into a single [`DirStage`], mirroring lazygit's per-node
/// `hasStagedChanges` / `hasUnstagedChanges`. Walks rows after the
/// header while their depth stays greater than the directory's, so it
/// covers the whole subtree (nested dirs included). Returns `None` when
/// no subtree file carries stage data (no repo), which
/// keeps the directory's muted styling.
fn dir_aggregate(rows: &[Row], stages: &[Option<StageStatus>], dir_idx: usize) -> Option<DirStage> {
    let Row::Dir {
        depth: dir_depth, ..
    } = &rows[dir_idx]
    else {
        return None;
    };
    let mut any = false;
    let mut has_staged = false;
    let mut has_unstaged = false;
    for row in &rows[dir_idx + 1..] {
        let (row_depth, file_index) = match row {
            Row::Dir { .. } | Row::Root(_) | Row::Rule => (row_depth(row), None),
            Row::File {
                depth, file_index, ..
            } => (*depth, Some(*file_index)),
        };
        if row_depth <= *dir_depth {
            break;
        }
        if let Some(file_index) = file_index
            && let Some(stage) = stages[file_index]
        {
            any = true;
            has_staged |= stage.is_staged();
            has_unstaged |= stage.is_unstaged();
        }
    }
    any.then_some(DirStage {
        has_staged,
        has_unstaged,
    })
}

#[cfg(test)]
mod tests;
