//! Data axis for `review`: parse a diff, resolve before/after blob
//! content against the repo, and compute per-file [`Diff`]s. The owned
//! [`Model`] is rebuilt wholesale on each working-tree reload.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use deltoids::content::SideContent;
use deltoids::parse::{FileDiff, GitDiff};
use deltoids::{Diff, LineKind, SymlinkView, content, git};

use crate::cli::browse::comments::{CommentAnchor, DiffSection, Numbering, numbered_lines};
use crate::cli::browse::vcs::{Columns, WorkingTree};
use crate::sidebar::{ChangeKind, FileMode, ModeChange, StageStatus, display_path};

/// The owned data the TUI renders: resolved files plus their per-file
/// bodies. Rebuilt wholesale on each working-tree reload.
pub(super) struct Model {
    pub(super) files: Vec<ResolvedFile>,
    /// HEAD → worktree bodies; drive sidebar counts and single-column files.
    pub(super) bodies: Vec<FileBody>,
    /// Aligned with `files`; `Some` only for files with both staged and
    /// unstaged changes.
    pub(super) splits: Vec<Option<SplitBodies>>,
    /// Per-file two-column staging status, keyed by workdir-relative
    /// path (matching `display_path`). Empty without a repo,
    /// in which case the sidebar falls back to single-letter status.
    pub(super) stages: HashMap<String, StageStatus>,
    /// Whether the working tree splits into staged and unstaged columns.
    pub(super) columns: Columns,
    /// How many files at the end of `files` are visited: unchanged files
    /// shown whole because a jump landed in them (see [`Model::visit`]).
    pub(super) visited: usize,
}

/// Which staging column a diff pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::cli::browse) enum Column {
    Staged,
    Unstaged,
}

/// One side of a file with both columns: its own diff metadata (renames,
/// modes) and body.
pub(super) struct SideBody {
    pub(super) file: FileDiff,
    pub(super) body: FileBody,
    /// Hash of what renders this side; see [`content_fingerprint`].
    fingerprint: u64,
}

/// The HEAD → index and index → worktree bodies of one file.
pub(super) struct SplitBodies {
    pub(super) staged: SideBody,
    pub(super) unstaged: SideBody,
}

/// What a pane renders for one file.
pub(super) struct BodyView<'a> {
    pub(super) file: &'a FileDiff,
    pub(super) body: &'a FileBody,
    pub(super) numbering: Numbering,
}

impl Model {
    /// A model with no files.
    pub(super) fn empty() -> Self {
        Self {
            files: Vec::new(),
            bodies: Vec::new(),
            splits: Vec::new(),
            stages: HashMap::new(),
            columns: Columns::Split,
            visited: 0,
        }
    }

    /// Add the unchanged file `path` with content `text`, shown whole
    /// after the changed files. Does nothing when `path` is already in
    /// the model. Returns its index.
    pub(super) fn visit(&mut self, path: &str, text: &str) -> usize {
        if let Some(index) = self.index_of(path) {
            return index;
        }
        self.files.push(ResolvedFile {
            file: FileDiff {
                preamble: Vec::new(),
                old_path: path.to_string(),
                new_path: path.to_string(),
                rename_from: None,
                old_hash: None,
                new_hash: None,
                old_mode: None,
                new_mode: None,
                hunks: Vec::new(),
            },
            before: text.to_string(),
            after: text.to_string(),
        });
        self.bodies
            .push(FileBody::Diff(Arc::new(Diff::whole(text, path))));
        self.splits.push(None);
        self.visited += 1;
        self.files.len() - 1
    }

    /// Drop the visited files at `paths`. Returns, for every file that
    /// stays, its old index and its new one.
    pub(super) fn unvisit(&mut self, paths: &[String]) -> HashMap<usize, usize> {
        let first = self.changed_files();
        let dropped: Vec<usize> = (first..self.files.len())
            .filter(|&index| {
                paths
                    .iter()
                    .any(|path| path == display_path(&self.files[index].file))
            })
            .collect();
        let mut moved = HashMap::new();
        let mut next = 0;
        for index in 0..self.files.len() {
            if !dropped.contains(&index) {
                moved.insert(index, next);
                next += 1;
            }
        }
        for &index in dropped.iter().rev() {
            self.files.remove(index);
            self.bodies.remove(index);
            self.splits.remove(index);
            self.visited -= 1;
        }
        moved
    }

    /// The paths of the changed files, leaving visited files out.
    pub(super) fn changed_paths(&self) -> HashSet<String> {
        self.files[..self.changed_files()]
            .iter()
            .map(|resolved| display_path(&resolved.file).to_string())
            .collect()
    }

    /// Whether file `index` is a visited file, not a change.
    pub(super) fn is_visited(&self, index: usize) -> bool {
        index >= self.changed_files() && index < self.files.len()
    }

    /// How many files are changes; the visited ones follow them.
    pub(super) fn changed_files(&self) -> usize {
        self.files.len() - self.visited
    }

    /// Hash of what file `index` renders; see [`content_fingerprint`].
    pub(super) fn fingerprint(&self, index: usize) -> u64 {
        content_fingerprint(&self.files[index])
    }

    /// The index of the file shown at `path`.
    pub(super) fn index_of(&self, path: &str) -> Option<usize> {
        self.files
            .iter()
            .position(|resolved| display_path(&resolved.file) == path)
    }

    /// Staging status of file `index`, when known.
    pub(super) fn stage(&self, index: usize) -> Option<StageStatus> {
        let file = self.files.get(index)?;
        self.stages.get(display_path(&file.file)).copied()
    }

    /// The body file `index` shows in `column`'s pane: its side of the
    /// split for a file with both columns, the HEAD → worktree body
    /// otherwise. A single-column file's net diff equals its one column's
    /// diff, so no other body is needed.
    pub(super) fn view(&self, index: usize, column: Column) -> BodyView<'_> {
        match self.splits.get(index).and_then(Option::as_ref) {
            Some(split) => {
                let (side, numbering) = match column {
                    Column::Staged => (&split.staged, Numbering::STAGED),
                    Column::Unstaged => (&split.unstaged, Numbering::UNSTAGED),
                };
                BodyView {
                    file: &side.file,
                    body: &side.body,
                    numbering,
                }
            }
            None => BodyView {
                file: &self.files[index].file,
                body: &self.bodies[index],
                numbering: Numbering::PLAIN,
            },
        }
    }

    /// The body file `index` shows in `column`, as [`Self::view`] picks it.
    fn body_mut(&mut self, index: usize, column: Column) -> &mut FileBody {
        match self.splits.get_mut(index).and_then(Option::as_mut) {
            Some(split) => match column {
                Column::Staged => &mut split.staged.body,
                Column::Unstaged => &mut split.unstaged.body,
            },
            None => &mut self.bodies[index],
        }
    }

    /// Replace file `index`'s `column` diff with `reshape`'s result, such
    /// as [`Diff::expand`] or [`Diff::shrink`] of one hunk. False when the
    /// view is not a text diff or `reshape` returns `None`.
    pub(super) fn reshape(
        &mut self,
        index: usize,
        column: Column,
        reshape: impl FnOnce(&Diff) -> Option<Diff>,
    ) -> bool {
        if index >= self.files.len() {
            return false;
        }
        let body = self.body_mut(index, column);
        let FileBody::Diff(diff) = body else {
            return false;
        };
        let Some(reshaped) = reshape(diff) else {
            return false;
        };
        *body = FileBody::Diff(Arc::new(reshaped));
        true
    }

    /// Take `old`'s body for every view that renders the same in both
    /// models, so expanded hunks survive a reload that left their file
    /// alone.
    pub(super) fn keep_unchanged_bodies(&mut self, old: &Model) {
        for column in [Column::Staged, Column::Unstaged] {
            for (from, to) in old.unchanged_views(self, column) {
                *self.body_mut(to, column) = old.view(from, column).body.clone();
            }
        }
    }

    /// Old index -> index in `next` for every file whose `column` view
    /// renders identically in both models, matched by display path. A
    /// reload keeps those files' rendered blocks and scroll position.
    pub(super) fn unchanged_views(&self, next: &Model, column: Column) -> HashMap<usize, usize> {
        let old: HashMap<&str, usize> = self
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| (display_path(&file.file), index))
            .collect();
        next.files
            .iter()
            .enumerate()
            .filter_map(|(new, file)| {
                let old = *old.get(display_path(&file.file))?;
                (self.view_fingerprint(old, column) == next.view_fingerprint(new, column))
                    .then_some((old, new))
            })
            .collect()
    }

    /// What file `index` renders in `column`: the body's inputs and
    /// which numbering the view uses.
    fn view_fingerprint(&self, index: usize, column: Column) -> (Option<Column>, u64) {
        match self.splits.get(index).and_then(Option::as_ref) {
            Some(split) => match column {
                Column::Staged => (Some(column), split.staged.fingerprint),
                Column::Unstaged => (Some(column), split.unstaged.fingerprint),
            },
            None => (None, content_fingerprint(&self.files[index])),
        }
    }

    /// Every body file `index` shows on screen, left to right.
    fn views(&self, index: usize) -> Vec<BodyView<'_>> {
        if self.splits.get(index).is_some_and(Option::is_some) {
            vec![
                self.view(index, Column::Staged),
                self.view(index, Column::Unstaged),
            ]
        } else {
            vec![self.view(index, Column::Unstaged)]
        }
    }

    /// The text and kind of the diff line `anchor` names, or `None` when
    /// the file or the line is no longer on screen.
    pub(super) fn line(&self, anchor: &CommentAnchor) -> Option<(&str, &LineKind)> {
        let index = self
            .files
            .iter()
            .position(|resolved| display_path(&resolved.file) == anchor.path)?;
        self.views(index).into_iter().find_map(|view| {
            let diff = view.body.text_diff()?;
            diff.hunks().iter().find_map(|hunk| {
                numbered_lines(hunk, view.numbering)
                    .find(|line| line.side == anchor.side && line.number == anchor.line)
                    .map(|line| (line.content, line.kind))
            })
        })
    }

    /// The text diffs on screen in sidebar order, left pane first for a
    /// file with both columns.
    pub(super) fn sections(&self, display_order: &[usize]) -> Vec<DiffSection<'_>> {
        display_order
            .iter()
            .filter(|index| **index < self.files.len())
            .flat_map(|&index| {
                let path = display_path(&self.files[index].file).to_string();
                self.views(index).into_iter().filter_map(move |view| {
                    let diff = view.body.text_diff()?;
                    Some(DiffSection {
                        path: path.clone(),
                        hunks: diff.hunks(),
                        numbering: view.numbering,
                    })
                })
            })
            .collect()
    }
}

/// Per-file rendered representation, decided once at build time so the
/// diff pane and the sidebar always agree: a computed text diff, or a
/// symlink change view (which bypasses `Diff::compute` and content
/// resolution entirely).
#[derive(Clone)]
pub(super) enum FileBody {
    Diff(Arc<Diff>),
    Symlink(SymlinkView),
    /// A file whose kind changed (regular/executable ↔ symlink ↔ submodule):
    /// the note and `old → new` line of `view`, then the new regular file's
    /// content as an all-added diff when the new side is a file.
    TypeChange {
        view: SymlinkView,
        content: Option<Arc<Diff>>,
    },
    /// A binary change: no textual diff. Decided from the parsed diff, so
    /// content resolution never touches the ODB or the working tree.
    Binary,
    /// Index and worktree changes whose net HEAD diff is empty.
    StatusOnly,
    /// A submodule (gitlink, git mode `160000`) change: its "content" is
    /// a commit OID, not a blob, so content resolution would fail and
    /// blank the panel. Decided from the parsed diff; the diff pane
    /// renders a placeholder from the old/new commit hashes.
    Submodule {
        old_commit: Option<String>,
        new_commit: Option<String>,
    },
    /// A file whose content could not be read, such as a blob the object
    /// database lacks. Holds the reason the diff pane shows in place of
    /// a diff.
    Unreadable(String),
}

impl FileBody {
    /// The text diff this body shows, if any: a `Diff`, or a type change's
    /// new content.
    pub(super) fn text_diff(&self) -> Option<&Arc<Diff>> {
        match self {
            FileBody::Diff(diff) => Some(diff),
            FileBody::TypeChange { content, .. } => content.as_ref(),
            _ => None,
        }
    }
}

/// Parse `input`, resolve every file's before/after content against
/// `repo`, and compute per-file [`Diff`]s.
#[cfg(test)]
pub(super) fn build_model(
    input: &str,
    repo: Option<&git::Repo>,
    stages: HashMap<String, StageStatus>,
) -> Model {
    finish_model(GitDiff::parse(input), repo, stages, &BTreeMap::new())
}

/// The model of a commit's or a branch's patch: every side resolves
/// from the object database, and there is no staging.
pub(super) fn build_snapshot_model(patch: &str, repo: &git::Repo) -> Model {
    finish_model(
        GitDiff::parse(patch),
        Some(repo),
        HashMap::new(),
        &BTreeMap::new(),
    )
}

pub(super) fn build_working_model(working: &WorkingTree, repo: &git::Repo) -> Model {
    let snapshot = &working.snapshot;
    let mut parsed = GitDiff::parse(&snapshot.patch);
    let mut deleted_paths: HashMap<_, _> = parsed
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.new_path == "/dev/null")
        .map(|(index, file)| (file.old_path.clone(), index))
        .collect();
    let mut added_paths: HashMap<_, _> = parsed
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.old_path == "/dev/null")
        .map(|(index, file)| (file.new_path.clone(), index))
        .collect();
    let mut removed = HashSet::new();
    // A chained rename can arrive as a net deletion/addition pair. Its status
    // record retains the HEAD/index/worktree relationship needed to join it.
    for status in &snapshot.stages {
        if status.staged != Some(git::StageChange::Renamed)
            && status.unstaged != Some(git::StageChange::Renamed)
        {
            continue;
        }
        let (Some(old), Some(new)) = (status.paths.first(), status.paths.last()) else {
            continue;
        };
        if old == new {
            continue;
        }
        if let (Some(deleted), Some(added)) = (deleted_paths.remove(old), added_paths.remove(new)) {
            let old_hash = parsed.files[deleted].old_hash.clone();
            let old_mode = parsed.files[deleted].old_mode.clone();
            let after = &mut parsed.files[added];
            after.old_path = old.clone();
            after.rename_from = Some(old.clone());
            after.old_hash = old_hash;
            after.old_mode = old_mode;
            after
                .preamble
                .retain(|line| !line.starts_with("new file mode "));
            removed.insert(deleted);
        }
    }
    let mut index = 0;
    parsed.files.retain(|_| {
        let keep = !removed.contains(&index);
        index += 1;
        keep
    });
    let unreadable = &snapshot.unreadable;
    let mut model = finish_model(parsed, Some(repo), stage_map(&snapshot.stages), unreadable);
    model.splits = split_bodies(snapshot, repo, &model.files);
    model.columns = working.columns;
    model
}

/// Staged and unstaged bodies for every file with both columns, aligned
/// with `files`. Each status names every path its file had in HEAD, the
/// index, and the worktree, so the latest path found in each patch joins
/// it, including a chained rename whose staged side ends at the middle
/// name. A file missing from either patch keeps its net body.
fn split_bodies(
    snapshot: &git::WorkingTreeSnapshot,
    repo: &git::Repo,
    files: &[ResolvedFile],
) -> Vec<Option<SplitBodies>> {
    let unreadable = &snapshot.unreadable;
    let mut staged = side_bodies(&snapshot.staged_patch, repo, unreadable);
    let mut unstaged = side_bodies(&snapshot.unstaged_patch, repo, unreadable);
    let mut by_path: HashMap<&str, SplitBodies> = HashMap::new();
    for status in &snapshot.stages {
        if status.staged.is_none() || status.unstaged.is_none() {
            continue;
        }
        let latest = |sides: &HashMap<String, SideBody>| {
            status
                .paths
                .iter()
                .rev()
                .find(|path| sides.contains_key(path.as_str()))
                .cloned()
        };
        let (Some(staged_path), Some(unstaged_path)) = (latest(&staged), latest(&unstaged)) else {
            continue;
        };
        let key = status.paths.last().unwrap_or(&status.path);
        by_path.insert(
            key,
            SplitBodies {
                staged: staged.remove(&staged_path).expect("found above"),
                unstaged: unstaged.remove(&unstaged_path).expect("found above"),
            },
        );
    }
    files
        .iter()
        .map(|file| by_path.remove(display_path(&file.file)))
        .collect()
}

/// Parse, resolve, and diff one split patch, keyed by display path.
fn side_bodies(
    patch: &str,
    repo: &git::Repo,
    unreadable: &BTreeMap<String, String>,
) -> HashMap<String, SideBody> {
    if patch.is_empty() {
        return HashMap::new();
    }
    let (files, bodies) = resolve_bodies(GitDiff::parse(patch), Some(repo), unreadable);
    files
        .into_iter()
        .zip(bodies)
        .map(|(resolved, body)| {
            (
                display_path(&resolved.file).to_string(),
                SideBody {
                    fingerprint: content_fingerprint(&resolved),
                    file: resolved.file,
                    body,
                },
            )
        })
        .collect()
}

fn finish_model(
    parsed: GitDiff,
    repo: Option<&git::Repo>,
    stages: HashMap<String, StageStatus>,
    unreadable: &BTreeMap<String, String>,
) -> Model {
    let (mut files, mut bodies) = resolve_bodies(parsed, repo, unreadable);
    let present: HashSet<_> = files.iter().map(|file| display_path(&file.file)).collect();
    let mut missing: Vec<_> = stages
        .keys()
        .filter(|path| !present.contains(path.as_str()))
        .cloned()
        .collect();
    missing.sort();
    for path in missing {
        files.push(ResolvedFile {
            file: FileDiff {
                preamble: Vec::new(),
                old_path: path.clone(),
                new_path: path,
                rename_from: None,
                old_hash: None,
                new_hash: None,
                old_mode: None,
                new_mode: None,
                hunks: Vec::new(),
            },
            before: String::new(),
            after: String::new(),
        });
        bodies.push(FileBody::StatusOnly);
    }
    Model {
        splits: files.iter().map(|_| None).collect(),
        files,
        bodies,
        stages,
        columns: Columns::Split,
        visited: 0,
    }
}

/// Index supplied staging records by path for the sidebar join.
pub(super) fn stage_map(
    statuses: impl AsRef<[git::FileStageStatus]>,
) -> HashMap<String, StageStatus> {
    statuses
        .as_ref()
        .iter()
        .map(|s| {
            (
                s.paths.last().unwrap_or(&s.path).clone(),
                StageStatus {
                    staged: s.staged.map(map_change),
                    unstaged: s.unstaged.map(map_change),
                },
            )
        })
        .collect()
}

/// Map a `deltoids::git::StageChange` to the sidebar's [`ChangeKind`].
fn map_change(change: git::StageChange) -> ChangeKind {
    match change {
        git::StageChange::Added => ChangeKind::Added,
        git::StageChange::Modified => ChangeKind::Modified,
        git::StageChange::Deleted => ChangeKind::Deleted,
        git::StageChange::Renamed => ChangeKind::Renamed,
        git::StageChange::TypeChanged => ChangeKind::TypeChanged,
        git::StageChange::Untracked => ChangeKind::Untracked,
    }
}

/// One file's resolved content, ready for rendering. Owns its
/// [`FileDiff`] so a [`Model`] is a self-contained owned value (no
/// borrow of the parsed diff), which lets the TUI replace it on reload.
#[cfg_attr(test, derive(Debug, Clone))]
pub(super) struct ResolvedFile {
    pub(super) file: FileDiff,
    pub(super) before: String,
    pub(super) after: String,
}

/// Resolve content for every file and decide its [`FileBody`].
/// Consumes the parsed diff (taking each [`FileDiff`] by value).
///
/// A file with a side that can't be resolved gets empty contents and an
/// [`FileBody::Unreadable`] body: its reason from `unreadable` (display
/// path → reason), else the missing blob's message.
fn resolve_bodies(
    parsed: GitDiff,
    repo: Option<&git::Repo>,
    unreadable: &BTreeMap<String, String>,
) -> (Vec<ResolvedFile>, Vec<FileBody>) {
    let mut files = Vec::with_capacity(parsed.files.len());
    let mut bodies = Vec::with_capacity(parsed.files.len());
    for mut file in parsed.files {
        let (before, after, body) = match contents(&mut file, repo) {
            Ok((before, after)) => (before, after, None),
            Err(hash) => {
                let path = display_path(&file);
                let reason = unreadable
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| missing_blob_message(&hash, path));
                let body = FileBody::Unreadable(reason);
                (String::new(), String::new(), Some(body))
            }
        };
        let resolved = ResolvedFile {
            file,
            before,
            after,
        };
        bodies.push(body.unwrap_or_else(|| precompute_body(&resolved)));
        files.push(resolved);
    }
    (files, bodies)
}

/// The before and after text of `file`, or the hash of a blob that can't
/// be resolved. When both sides are missing, the before side's hash is
/// named.
fn contents(file: &mut FileDiff, repo: Option<&git::Repo>) -> Result<(String, String), String> {
    // A type change shows only a symlink side's target and a new file
    // side's content, so the other sides are never read.
    if let Some(ModeChange::TypeChange { old, new }) =
        crate::sidebar::file_metadata(file).mode_change
    {
        let shown = without_sides(file, old != FileMode::Symlink, new == FileMode::Submodule);
        let resolved = content::retrieve(&shown, repo);
        return Ok((
            side_or_missing(resolved.before)?,
            side_or_missing(resolved.after)?,
        ));
    }

    // Symlink changes are decided straight from the parsed diff and
    // never touch the ODB or the working tree (reading a link would
    // follow it to the target), so skip content resolution — they
    // can never register as a missing blob.
    if SymlinkView::from_file_diff(file).is_some() {
        return Ok(Default::default());
    }

    // Binary changes are decided straight from the parsed diff too:
    // they have no text diff to show. Skip content resolution entirely,
    // unless a content filter (git-crypt) hides text behind the
    // binary-looking stored blob.
    if crate::sidebar::file_metadata(file).binary {
        let Some(text) = repo.and_then(|repo| filtered_text(file, repo)) else {
            return Ok(Default::default());
        };
        file.preamble
            .retain(|line| !crate::sidebar::is_binary_marker(line));
        return Ok(text);
    }

    // Submodule (gitlink) changes name a *commit* OID, not a blob, so
    // content resolution would fail (not a blob, and the path is a
    // directory in the working tree) and blank the whole panel. Decide
    // straight from the parsed diff, exactly like symlinks/binaries.
    if crate::sidebar::file_metadata(file).is_submodule {
        return Ok(Default::default());
    }

    let resolved = content::retrieve(file, repo);
    Ok((
        side_or_missing(resolved.before)?,
        side_or_missing(resolved.after)?,
    ))
}

/// A copy of `file` whose old and/or new side reads as absent. A null
/// hash marks the side absent; `None` would rebuild it from the hunks.
fn without_sides(file: &FileDiff, old: bool, new: bool) -> FileDiff {
    const NULL_HASH: &str = "0000000000000000000000000000000000000000";
    let mut shown = file.clone();
    if old {
        shown.old_hash = Some(NULL_HASH.to_string());
    }
    if new {
        shown.new_hash = Some(NULL_HASH.to_string());
    }
    shown
}

/// The text of one side, empty when absent, or the hash of its missing
/// blob.
fn side_or_missing(side: SideContent) -> Result<String, String> {
    match side {
        SideContent::Resolved(text) => Ok(text),
        SideContent::Absent => Ok(String::new()),
        SideContent::Missing { hash } => Err(hash),
    }
}

/// Plaintext for both sides of a binary-flagged file whose path has a
/// content filter. The patch judges the stored (e.g. encrypted) bytes;
/// `git diff` shows the filtered text. Returns
/// `None` when the file has no filter, a side cannot be resolved, or the
/// plaintext itself looks binary.
fn filtered_text(file: &FileDiff, repo: &git::Repo) -> Option<(String, String)> {
    if !repo.has_content_filter(display_path(file)) {
        return None;
    }
    let resolved = content::retrieve(file, Some(repo));
    let before = side_text(resolved.before)?;
    let after = side_text(resolved.after)?;
    Some((before, after))
}

/// Text of one resolved side, or `None` when it is missing or looks
/// binary by git's heuristic (a NUL in the first 8000 bytes).
fn side_text(side: SideContent) -> Option<String> {
    let text = match side {
        SideContent::Resolved(text) => text,
        SideContent::Absent => String::new(),
        SideContent::Missing { .. } => return None,
    };
    let head = &text.as_bytes()[..text.len().min(8000)];
    (!head.contains(&0)).then_some(text)
}

fn missing_blob_message(hash: &str, path: &str) -> String {
    format!(
        "missing index blob {hash} for {path} \u{2014} not found in local repository\n\
         hint: fetch the source ref (e.g. `git fetch <remote> <ref>`) and try again"
    )
}

/// Hash of everything a file's rendered block is computed from: its diff
/// metadata and its before/after content. The hunks follow from the
/// content, so they are left out.
fn content_fingerprint(resolved: &ResolvedFile) -> u64 {
    use std::hash::{Hash, Hasher};
    let file = &resolved.file;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (
        &file.preamble,
        &file.old_path,
        &file.new_path,
        &file.rename_from,
        &file.old_hash,
        &file.new_hash,
        &file.old_mode,
        &file.new_mode,
    )
        .hash(&mut hasher);
    resolved.before.hash(&mut hasher);
    resolved.after.hash(&mut hasher);
    hasher.finish()
}

/// Decide one [`FileBody`] per resolved file. Done once at build time so
/// the diff pane and the sidebar share one decision (and the same
/// line-count totals). Symlink entries become a [`SymlinkView`]; every
/// other file is a computed text [`Diff`].
#[cfg(test)]
pub(super) fn precompute_bodies(files: &[ResolvedFile]) -> Vec<FileBody> {
    files.iter().map(precompute_body).collect()
}

/// The [`FileBody`] of one file whose content resolved.
fn precompute_body(f: &ResolvedFile) -> FileBody {
    let meta = crate::sidebar::file_metadata(&f.file);
    if let Some(ModeChange::TypeChange { old, new }) = meta.mode_change {
        return type_change_body(f, old, new);
    }
    if meta.binary {
        return FileBody::Binary;
    }
    if meta.is_submodule {
        return FileBody::Submodule {
            old_commit: f.file.old_hash.clone(),
            new_commit: f.file.new_hash.clone(),
        };
    }
    match SymlinkView::from_file_diff(&f.file) {
        Some(view) => FileBody::Symlink(view),
        None => FileBody::Diff(Arc::new(Diff::compute(
            &f.before,
            &f.after,
            display_path(&f.file),
        ))),
    }
}

/// The body of a file whose kind changed from `old` to `new`: the note,
/// each side's link target or short submodule commit, and the new file's
/// content when the new side is a file.
fn type_change_body(f: &ResolvedFile, old: FileMode, new: FileMode) -> FileBody {
    let side = |mode: FileMode, text: &str, hash: &Option<String>| match mode {
        FileMode::Symlink => Some(text.strip_suffix('\n').unwrap_or(text).to_string()),
        FileMode::Submodule => hash.as_deref().map(short_commit),
        _ => None,
    };
    let view = SymlinkView {
        description: format!(
            "type change: {} \u{2192} {}",
            typechange_label(old),
            typechange_label(new)
        ),
        old_target: side(old, &f.before, &f.file.old_hash),
        new_target: side(new, &f.after, &f.file.new_hash),
    };
    let content =
        is_file(new).then(|| Arc::new(Diff::compute("", &f.after, display_path(&f.file))));
    FileBody::TypeChange { view, content }
}

/// Whether a side of mode `mode` holds file content.
fn is_file(mode: FileMode) -> bool {
    !matches!(mode, FileMode::Symlink | FileMode::Submodule)
}

/// Human-readable file-kind label for the type-change note.
fn typechange_label(mode: FileMode) -> &'static str {
    match mode {
        FileMode::Regular => "regular file",
        FileMode::Executable => "executable",
        FileMode::Symlink => "symlink",
        FileMode::Submodule => "submodule",
        FileMode::Other => "unknown",
    }
}

/// A submodule commit cut to the 7 characters the diff pane shows.
pub(super) fn short_commit(commit: &str) -> String {
    commit.chars().take(7).collect()
}

/// Added/deleted line counts for one file body. A text diff sums its
/// hunk lines; a symlink counts one changed line per present side (an
/// added new target, a deleted old target), matching what the symlink
/// view paints. A type change counts its `old → new` sides the same way,
/// plus its new content's lines.
pub(super) fn body_deltas(body: &FileBody) -> (usize, usize) {
    match body {
        FileBody::Diff(diff) => count_deltas(diff),
        FileBody::Symlink(view) => (
            view.new_target.is_some() as usize,
            view.old_target.is_some() as usize,
        ),
        FileBody::TypeChange { view, content } => {
            let (added, deleted) = content.as_deref().map_or((0, 0), count_deltas);
            (
                added + view.new_target.is_some() as usize,
                deleted + view.old_target.is_some() as usize,
            )
        }
        // Binary changes have no line counts (lazygit shows none either).
        FileBody::Binary | FileBody::StatusOnly => (0, 0),
        // Submodule bumps and unreadable files have no textual line counts either.
        FileBody::Submodule { .. } | FileBody::Unreadable(_) => (0, 0),
    }
}

/// Sum added/deleted line counts across all hunks of one diff.
pub(super) fn count_deltas(diff: &Diff) -> (usize, usize) {
    let mut added = 0;
    let mut deleted = 0;
    for hunk in diff.hunks() {
        for line in &hunk.lines {
            match line.kind {
                LineKind::Added => added += 1,
                LineKind::Removed => deleted += 1,
                LineKind::Context => {}
            }
        }
    }
    (added, deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::browse::files::test_support::*;

    #[test]
    fn build_model_empty_input_yields_no_files() {
        let model = build_model("", None, HashMap::new());
        assert!(model.files.is_empty(), "expected zero files");
        assert!(model.bodies.is_empty(), "expected zero bodies");
    }

    #[test]
    fn count_deltas_counts_added_and_removed() {
        let f = file_diff("a.txt");
        let resolved = vec![ResolvedFile {
            file: f,
            before: "old1\nold2\nshared\n".to_string(),
            after: "new1\nshared\nnew2\n".to_string(),
        }];
        let bodies = precompute_bodies(&resolved);
        let (added, deleted) = body_deltas(&bodies[0]);
        assert!(added > 0, "expected adds");
        assert!(deleted > 0, "expected dels");
    }

    #[test]
    fn precompute_bodies_decides_symlink_from_mode() {
        let mut f = file_diff("link.txt");
        f.new_mode = Some("120000".to_string());
        let resolved = vec![ResolvedFile {
            file: f,
            before: String::new(),
            after: String::new(),
        }];
        let bodies = precompute_bodies(&resolved);
        assert!(
            matches!(bodies[0], FileBody::Symlink(_)),
            "symlink mode should yield a symlink body"
        );
    }

    #[test]
    fn one_bad_file_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("good.txt"), "good\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");
        std::fs::write(dir.path().join("good.txt"), "good edit\n").unwrap();
        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        // A forged entry whose old blob hash is non-null and unresolvable.
        let input = wrapper.working_tree_diff().unwrap()
            + "diff --git a/bad.txt b/bad.txt\n\
               index deadbeefdeadbeefdeadbeefdeadbeefdeadbeef..0000000000000000000000000000000000000000 100644\n\
               --- a/bad.txt\n\
               +++ /dev/null\n\
               @@ -1 +0,0 @@\n\
               -gone\n";

        let model = build_model(&input, Some(&wrapper), HashMap::new());

        let body = |path: &str| {
            let index = model.index_of(path).expect("file listed");
            &model.bodies[index]
        };
        let FileBody::Diff(diff) = body("good.txt") else {
            panic!("good.txt: expected a text diff");
        };
        assert_eq!(count_deltas(diff), (1, 1));
        let FileBody::Unreadable(message) = body("bad.txt") else {
            panic!("bad.txt: expected an unreadable body");
        };
        assert!(message.contains("missing index blob"), "{message}");
        assert!(message.contains("bad.txt"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_shows_the_snapshot_reason() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("good.txt"), "good\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");
        let new = dir.path().join("new.txt");
        std::fs::write(&new, "secret\n").unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(&new).is_ok();
        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let snapshot = wrapper.working_tree_snapshot();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644)).unwrap();
        if readable {
            return;
        }

        let model = build_working_model(&split(snapshot.unwrap()), &wrapper);

        let index = model.index_of("new.txt").expect("new.txt listed");
        let FileBody::Unreadable(message) = &model.bodies[index] else {
            panic!("expected an unreadable body");
        };
        assert!(message.contains("Permission denied"), "{message}");
    }

    #[test]
    fn build_model_keeps_binary_file_without_blanking() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        std::fs::write(dir.path().join("bin"), b"\x00\x01\x02").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // One text edit + one binary edit, both staged so the post-image
        // blobs land in the ODB.
        std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
        std::fs::write(dir.path().join("bin"), b"\x00\x03\x04").unwrap();
        stage_all(&repo);

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 2, "both files must survive");
        let bin_idx = model
            .files
            .iter()
            .position(|f| display_path(&f.file) == "bin")
            .expect("binary file present in model");
        assert!(
            matches!(model.bodies[bin_idx], FileBody::Binary),
            "binary file should get a Binary body"
        );
        assert_eq!(
            body_deltas(&model.bodies[bin_idx]),
            (0, 0),
            "binary file shows no +/- counts"
        );
    }

    #[test]
    fn build_model_shows_non_utf8_text_with_replacement_chars() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        // Invalid UTF-8 (0xb3) but no NUL, so git treats both as text.
        // The contents differ so each side has its own blob.
        std::fs::write(dir.path().join("staged.txt"), b"bad \xb3 one\n").unwrap();
        std::fs::write(dir.path().join("unstaged.txt"), b"bad \xb3 two\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        std::fs::write(dir.path().join("staged.txt"), b"bad \xb3 one\nmore\n").unwrap();
        stage_all(&repo);
        std::fs::write(dir.path().join("unstaged.txt"), b"bad \xb3 two\nmore\n").unwrap();

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let snapshot = wrapper.working_tree_snapshot().unwrap();
        let model = build_model(&snapshot.patch, Some(&wrapper), stage_map(snapshot.stages));

        assert_eq!(model.files.len(), 2, "both files must survive");
        for (file, body) in model.files.iter().zip(&model.bodies) {
            let path = display_path(&file.file);
            assert!(
                matches!(body, FileBody::Diff(_)),
                "{path}: expected a text diff"
            );
            assert!(file.before.contains('\u{FFFD}'), "{path}: before");
            assert!(file.after.contains('\u{FFFD}'), "{path}: after");
        }
    }

    /// Commit `secret.txt` behind a reversible content filter whose
    /// stored form starts with a NUL byte, like git-crypt's
    /// `\0GITCRYPT\0` header, so the patch judges the stored blob binary.
    fn commit_nul_filtered(dir: &std::path::Path, plaintext: &str) {
        git_cli(dir, &["init", "-q"]);
        git_cli(dir, &["config", "filter.nul.clean", "printf '\\000'; cat"]);
        git_cli(dir, &["config", "filter.nul.smudge", "tr -d '\\000'"]);
        std::fs::write(dir.join(".gitattributes"), "secret.txt filter=nul\n").unwrap();
        std::fs::write(dir.join("secret.txt"), plaintext).unwrap();
        git_cli(dir, &["add", "-A"]);
        git_cli(dir, &["commit", "-qm", "init"]);
    }

    /// A git working tree: staged and unstaged columns.
    fn split(snapshot: git::WorkingTreeSnapshot) -> WorkingTree {
        WorkingTree {
            snapshot,
            columns: Columns::Split,
        }
    }

    /// Build the working model for `dir`, keeping working-tree content
    /// resolvable without depending on the process cwd.
    fn working_model(dir: &std::path::Path) -> Model {
        crate::test_git::TestRepo::open(dir).blob(&std::fs::read(dir.join("secret.txt")).unwrap());
        let repo = git::Repo::discover_at(dir).unwrap();
        build_working_model(&split(repo.working_tree_snapshot().unwrap()), &repo)
    }

    fn secret_body(model: &Model) -> (&ResolvedFile, &FileBody) {
        let idx = model
            .files
            .iter()
            .position(|f| display_path(&f.file) == "secret.txt")
            .expect("secret.txt present in model");
        (&model.files[idx], &model.bodies[idx])
    }

    #[test]
    fn unstaged_edit_to_filtered_file_with_binary_blob_shows_text_diff() {
        let dir = tempfile::tempdir().unwrap();
        commit_nul_filtered(dir.path(), "hello\nworld\n");
        std::fs::write(dir.path().join("secret.txt"), "hello\nplanet\n").unwrap();

        let model = working_model(dir.path());
        let (file, body) = secret_body(&model);

        assert!(matches!(body, FileBody::Diff(_)), "expected a text diff");
        assert_eq!(body_deltas(body), (1, 1));
        assert!(!crate::sidebar::file_metadata(&file.file).binary);
    }

    #[test]
    fn staged_edit_to_filtered_file_with_binary_blob_shows_text_diff() {
        let dir = tempfile::tempdir().unwrap();
        commit_nul_filtered(dir.path(), "hello\nworld\n");
        std::fs::write(dir.path().join("secret.txt"), "hello\nplanet\n").unwrap();
        git_cli(dir.path(), &["add", "secret.txt"]);

        let model = working_model(dir.path());
        let (file, body) = secret_body(&model);

        assert!(matches!(body, FileBody::Diff(_)), "expected a text diff");
        assert_eq!(body_deltas(body), (1, 1));
        assert!(!crate::sidebar::file_metadata(&file.file).binary);
    }

    #[test]
    fn unresolvable_filtered_file_stays_binary_without_erroring() {
        let dir = tempfile::tempdir().unwrap();
        commit_nul_filtered(dir.path(), "hello\nworld\n");
        std::fs::write(dir.path().join("secret.txt"), "hello\nplanet\n").unwrap();

        // The working-tree plaintext is not in the ODB, not readable from
        // the process cwd, and not kept by this second repo handle, which
        // read no snapshot, so the after side cannot be resolved.
        let snapshot = git::Repo::discover_at(dir.path())
            .unwrap()
            .working_tree_snapshot()
            .unwrap();
        let repo = git::Repo::discover_at(dir.path()).unwrap();
        let model = build_working_model(&split(snapshot), &repo);
        let (_, body) = secret_body(&model);

        assert!(matches!(body, FileBody::Binary), "expected a Binary body");
    }

    #[test]
    fn build_model_keeps_submodule_bump_without_erroring() {
        let dir = tempfile::tempdir().unwrap();
        setup_submodule_bump(dir.path());

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        // The core guarantee: a submodule commit bump must not error the
        // whole panel (it did before the gitlink short-circuit).
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        let sub_idx = model
            .files
            .iter()
            .position(|f| display_path(&f.file) == "sub")
            .expect("submodule file present in model");
        assert!(
            matches!(model.bodies[sub_idx], FileBody::Submodule { .. }),
            "submodule should get a Submodule body, got {:?}",
            std::mem::discriminant(&model.bodies[sub_idx])
        );
        assert_eq!(
            body_deltas(&model.bodies[sub_idx]),
            (0, 0),
            "submodule bump shows no +/- counts"
        );
        assert!(
            crate::sidebar::file_metadata(&model.files[sub_idx].file).is_submodule,
            "the submodule row must carry the submodule marker for its badge"
        );
    }

    fn changed_lines(view: &BodyView<'_>, kind: LineKind) -> Vec<String> {
        let FileBody::Diff(diff) = view.body else {
            panic!("expected a text diff");
        };
        diff.hunks()
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == kind)
            .map(|line| line.content.clone())
            .collect()
    }

    #[test]
    fn a_file_with_both_columns_gets_staged_and_unstaged_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        let base: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        std::fs::write(dir.path().join("a.txt"), &base).unwrap();
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");
        let staged = base.replace("line 2\n", "line 2 staged\n");
        std::fs::write(dir.path().join("a.txt"), &staged).unwrap();
        stage_all(&repo);
        let worktree = staged.replace("line 11\n", "line 11 unstaged\n");
        std::fs::write(dir.path().join("a.txt"), &worktree).unwrap();
        std::fs::write(dir.path().join("b.txt"), "b edited\n").unwrap();
        repo.blob(worktree.as_bytes());
        repo.blob(b"b edited\n");

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let model = build_working_model(&split(wrapper.working_tree_snapshot().unwrap()), &wrapper);
        let a = model
            .files
            .iter()
            .position(|f| display_path(&f.file) == "a.txt")
            .unwrap();
        let b = model
            .files
            .iter()
            .position(|f| display_path(&f.file) == "b.txt")
            .unwrap();

        let staged_view = model.view(a, Column::Staged);
        assert_eq!(staged_view.numbering, Numbering::STAGED);
        assert_eq!(
            changed_lines(&staged_view, LineKind::Added),
            ["line 2 staged"]
        );
        let unstaged_view = model.view(a, Column::Unstaged);
        assert_eq!(unstaged_view.numbering, Numbering::UNSTAGED);
        assert_eq!(
            changed_lines(&unstaged_view, LineKind::Added),
            ["line 11 unstaged"]
        );
        assert_eq!(
            changed_lines(&unstaged_view, LineKind::Removed),
            ["line 11"]
        );

        // A single-column file shows its net body in either column.
        let net = model.view(b, Column::Staged);
        assert_eq!(net.numbering, Numbering::PLAIN);
        assert!(std::ptr::eq(net.body, &model.bodies[b]));

        // The staged added line is index line 2, found through its anchor.
        let anchor = CommentAnchor {
            path: "a.txt".to_string(),
            side: crate::cli::browse::comments::LineSide::Index,
            line: 2,
        };
        assert_eq!(
            model.line(&anchor),
            Some(("line 2 staged", &LineKind::Added))
        );
        let sections = model.sections(&[a, b]);
        let numberings: Vec<_> = sections.iter().map(|s| s.numbering).collect();
        assert_eq!(
            numberings,
            [Numbering::STAGED, Numbering::UNSTAGED, Numbering::PLAIN]
        );
    }

    #[test]
    fn build_model_from_working_tree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // Stage the change so the post-image blob is in the ODB.
        std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
        stage_all(&repo);

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 1);
        assert_eq!(display_path(&model.files[0].file), "a.txt");
        assert_eq!(model.files[0].before, "hello\n");
        assert_eq!(model.files[0].after, "world\n");
        match &model.bodies[0] {
            FileBody::Diff(diff) => assert!(!diff.hunks().is_empty()),
            FileBody::Symlink(_)
            | FileBody::TypeChange { .. }
            | FileBody::Binary
            | FileBody::StatusOnly
            | FileBody::Submodule { .. }
            | FileBody::Unreadable(_) => {
                panic!("expected a text diff body")
            }
        }
    }

    #[test]
    fn build_model_pure_rename_is_single_row_with_zero_counts() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(
            dir.path().join("old.txt"),
            "line one\nline two\nline three\nline four\n",
        )
        .unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // Pure rename: move and stage the delete + add.
        std::fs::rename(dir.path().join("old.txt"), dir.path().join("new.txt")).unwrap();
        stage_all(&repo);

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 1, "rename must be a single row");
        assert_eq!(display_path(&model.files[0].file), "new.txt");
        assert_eq!(
            model.files[0].file.rename_from.as_deref(),
            Some("old.txt"),
            "rename origin must be recorded"
        );
        assert_eq!(
            body_deltas(&model.bodies[0]),
            (0, 0),
            "a pure rename shows no +/- counts"
        );

        let stage = model.stages.get("new.txt").expect("new.txt staged entry");
        assert_eq!(stage.staged, Some(ChangeKind::Renamed));
    }

    #[test]
    fn build_model_staged_type_change_is_single_row_with_counts() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("f.txt"), "hello\nworld\n").unwrap();
        std::fs::write(dir.path().join("target.txt"), "target content\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // Regular file → symlink, staged.
        std::fs::remove_file(dir.path().join("f.txt")).unwrap();
        std::os::unix::fs::symlink("target.txt", dir.path().join("f.txt")).unwrap();
        stage_all(&repo);

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 1, "type change must be a single row");
        assert_eq!(display_path(&model.files[0].file), "f.txt");
        assert_new_link_body(&model.bodies[0]);

        let stage = model.stages.get("f.txt").expect("f.txt staged entry");
        assert_eq!(stage.staged, Some(ChangeKind::TypeChanged));
    }

    #[test]
    fn build_model_unstaged_type_change_is_single_row() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("f.txt"), "hello\nworld\n").unwrap();
        std::fs::write(dir.path().join("target.txt"), "target content\n").unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // Regular file → symlink, left unstaged.
        std::fs::remove_file(dir.path().join("f.txt")).unwrap();
        std::os::unix::fs::symlink("target.txt", dir.path().join("f.txt")).unwrap();

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 1, "type change must be a single row");
        assert_eq!(display_path(&model.files[0].file), "f.txt");
        assert_new_link_body(&model.bodies[0]);

        let stage = model.stages.get("f.txt").expect("f.txt staged entry");
        assert_eq!(stage.unstaged, Some(ChangeKind::TypeChanged));
    }

    /// A regular file turned into a link to `target.txt`: the note and
    /// the new target, without the old file's lines.
    fn assert_new_link_body(body: &FileBody) {
        let FileBody::TypeChange { view, content } = body else {
            panic!("expected a type-change body");
        };
        assert_eq!(
            view.description,
            "type change: regular file \u{2192} symlink"
        );
        assert_eq!(view.old_target, None);
        assert_eq!(view.new_target.as_deref(), Some("target.txt"));
        assert!(content.is_none(), "a link has no content to show");
        assert_eq!(body_deltas(body), (1, 0));
    }

    #[test]
    fn build_model_symlink_turned_into_a_file_shows_the_old_target_and_new_content() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(dir.path().join("target.txt"), "target content\n").unwrap();
        std::os::unix::fs::symlink("target.txt", dir.path().join("f.txt")).unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        std::fs::remove_file(dir.path().join("f.txt")).unwrap();
        std::fs::write(dir.path().join("f.txt"), "one\ntwo\nthree\n").unwrap();
        repo.blob(b"one\ntwo\nthree\n");

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        let FileBody::TypeChange { view, content } = &model.bodies[0] else {
            panic!("expected a type-change body");
        };
        assert_eq!(
            view.description,
            "type change: symlink \u{2192} regular file"
        );
        assert_eq!(view.old_target.as_deref(), Some("target.txt"));
        assert_eq!(view.new_target, None);
        let lines: Vec<_> = content
            .as_ref()
            .expect("the new file's content")
            .hunks()
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .map(|line| (line.kind.clone(), line.content.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (LineKind::Added, "one"),
                (LineKind::Added, "two"),
                (LineKind::Added, "three")
            ]
        );
        assert_eq!(body_deltas(&model.bodies[0]), (3, 1));
    }

    #[test]
    fn build_model_content_changed_rename_is_single_row_with_counts() {
        let dir = tempfile::tempdir().unwrap();
        let repo = init_repo(dir.path());
        std::fs::write(
            dir.path().join("old.txt"),
            "line one\nline two\nline three\nline four\n",
        )
        .unwrap();
        stage_all(&repo);
        commit_index(&repo, "init");

        // Rename plus an edit: still one row, but with real +/- counts.
        std::fs::rename(dir.path().join("old.txt"), dir.path().join("new.txt")).unwrap();
        std::fs::write(
            dir.path().join("new.txt"),
            "line one\nline two CHANGED\nline three\nline four\nline five\n",
        )
        .unwrap();
        stage_all(&repo);

        let wrapper = git::Repo::discover_at(dir.path()).unwrap();
        let input = wrapper.working_tree_diff().unwrap();
        let model = build_model(
            &input,
            Some(&wrapper),
            stage_map(wrapper.working_tree_snapshot().unwrap().stages),
        );

        assert_eq!(model.files.len(), 1, "rename must be a single row");
        assert_eq!(display_path(&model.files[0].file), "new.txt");
        assert_eq!(
            model.files[0].file.rename_from.as_deref(),
            Some("old.txt"),
            "rename origin must be recorded"
        );
        let (added, deleted) = body_deltas(&model.bodies[0]);
        assert!(added > 0, "expected adds in content-changed rename");
        assert!(deleted > 0, "expected dels in content-changed rename");

        let stage = model.stages.get("new.txt").expect("new.txt staged entry");
        assert_eq!(stage.staged, Some(ChangeKind::Renamed));
    }
}
