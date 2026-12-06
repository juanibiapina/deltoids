//! The branches section's rows, drawn the way `but status` draws them:
//! each stack's branches with their commits, closed by the common base,
//! then the other branches under a heading.
//!
//! The uncommitted changes sit above these rows in the Status panel.
//! You can select branch, commit, base and file rows. The base opens like
//! a branch whose log starts at the base commit. The other rows are there
//! to read: graph connectors, `Loading…` and `… N more files`.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use deltoids::render_tui::rgb_to_color;
use deltoids::{Theme, git};

use super::branch_row;
use crate::cli::browse::text::shorten_right;
use crate::cli::browse::vcs::{
    Base, Branch, Checks, CommitFile, OverviewContent, PullRequest, Stack, StatusCommit,
};
use crate::sidebar::{FileStatus, status_color};

/// What a selection holds on to across refreshes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Branch(String),
    Commit(String),
    /// The common base, whatever its commit or target.
    Base,
    File {
        commit: String,
        path: String,
    },
}

/// How many file rows a commit lists before one row for the rest.
const FILE_ROWS: usize = 20;

pub(super) use crate::cli::browse::vcs::FileLists;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A line of graph alone: `┊`, `┊│`, `├╯`, or blank.
    Connector(&'static str),
    /// A branch; `notch` is `╭` or `├` inside a stack, `None` outside.
    Branch { index: usize, notch: Option<char> },
    Commit {
        branch: usize,
        commit: usize,
        id_width: usize,
    },
    /// A path that the commit above changes, when the files show.
    File {
        branch: usize,
        commit: usize,
        file: usize,
    },
    /// `Loading…`: the files of the commit above have not come yet.
    FilesLoading,
    /// `… 5 more files`: the files of the commit above past the cap.
    MoreFiles(usize),
    /// `┊ …`: the stack lists only the newest commits of the branch.
    More,
    /// `┊ origin/main +2`: commits the target has past the base.
    Upstream,
    /// `┴ 3917b63 (common base, origin/main) 2026-10-14 init`.
    Base,
    /// The heading over the branches outside the stacks.
    Heading,
}

pub(super) struct Tree {
    /// Stacked branches top to bottom, then the others.
    branches: Vec<Branch>,
    /// How many branches the stack of each stacked branch holds, by the
    /// index of the branch.
    stack_sizes: Vec<usize>,
    base: Option<Base>,
    /// The base as a branch, for its log and commit list.
    base_branch: Option<Branch>,
    heading: &'static str,
    /// The file list of each commit with file rows.
    files: FileLists,
    rows: Vec<Row>,
}

impl Tree {
    /// The rows of `content`. With `files`, each commit lists the files
    /// of its list below it.
    pub(super) fn new(content: OverviewContent, files: Option<&FileLists>) -> Self {
        let mut tree = Self {
            branches: Vec::new(),
            stack_sizes: Vec::new(),
            base_branch: content.base.as_ref().map(Base::branch),
            base: content.base,
            heading: content.others_heading,
            files: FileLists::new(),
            rows: Vec::new(),
        };
        for stack in content.stacks {
            tree.push_stack(stack, files);
        }
        if tree.base.as_ref().is_some_and(|base| base.behind > 0) {
            tree.rows.push(Row::Upstream);
        }
        if tree.base.is_some() {
            tree.rows.push(Row::Base);
        }
        if !content.others.is_empty() {
            if !tree.rows.is_empty() {
                tree.rows.push(Row::Connector(""));
            }
            tree.rows.push(Row::Heading);
        }
        for branch in content.others {
            tree.push_branch(branch, None, files);
        }
        tree
    }

    /// A stack's branches, each with its commits, closed by `├╯` and a
    /// spacer.
    fn push_stack(&mut self, stack: Stack, files: Option<&FileLists>) {
        let size = stack.branches.len();
        for (position, branch) in stack.branches.into_iter().enumerate() {
            if position > 0 {
                self.rows.push(Row::Connector("┊│"));
            }
            let notch = if position == 0 { '╭' } else { '├' };
            self.push_branch(branch, Some(notch), files);
        }
        self.stack_sizes.resize(self.branches.len(), size);
        self.rows.push(Row::Connector("├╯"));
        self.rows.push(Row::Connector("┊"));
    }

    fn push_branch(&mut self, branch: Branch, notch: Option<char>, files: Option<&FileLists>) {
        let index = self.branches.len();
        self.rows.push(Row::Branch { index, notch });
        let id_width = branch.commits.iter().map(|c| c.id.len()).max().unwrap_or(0);
        for (commit, status) in branch.commits.iter().enumerate() {
            self.rows.push(Row::Commit {
                branch: index,
                commit,
                id_width,
            });
            if let Some(files) = files {
                self.push_files(files, &status.commit.id, index, commit);
            }
        }
        if branch.truncated {
            self.rows.push(Row::More);
        }
        self.branches.push(branch);
    }

    /// The rows of the files of commit `sha`, at `commit` in `branch`,
    /// up to [`FILE_ROWS`], or `Loading…` while `files` lacks its list.
    fn push_files(&mut self, files: &FileLists, sha: &str, branch: usize, commit: usize) {
        let Some(list) = files.get(sha) else {
            self.rows.push(Row::FilesLoading);
            return;
        };
        let shown = list.len().min(FILE_ROWS);
        self.rows.extend((0..shown).map(|file| Row::File {
            branch,
            commit,
            file,
        }));
        if list.len() > shown {
            self.rows.push(Row::MoreFiles(list.len() - shown));
        }
        self.files.insert(sha.to_string(), list.clone());
    }

    /// Whether any row before `row` can be selected.
    pub(super) fn has_selectable_before(&self, row: usize) -> bool {
        (0..row.min(self.len())).any(|r| self.is_selectable(r))
    }

    /// Whether any row after `row` can be selected.
    pub(super) fn has_selectable_after(&self, row: usize) -> bool {
        (row + 1..self.len()).any(|r| self.is_selectable(r))
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn is_selectable(&self, row: usize) -> bool {
        matches!(
            self.rows.get(row),
            Some(Row::Branch { .. } | Row::Commit { .. } | Row::Base | Row::File { .. })
        )
    }

    /// `row` if it can be selected, else the nearest row that can,
    /// looking `forward` first. `row` itself when none can.
    pub(super) fn snap(&self, row: usize, forward: bool) -> usize {
        let len = self.len();
        let row = row.min(len.saturating_sub(1));
        let ahead = (row..len).find(|&r| self.is_selectable(r));
        let behind = (0..=row).rev().find(|&r| self.is_selectable(r));
        let (first, second) = if forward {
            (ahead, behind)
        } else {
            (behind, ahead)
        };
        first.or(second).unwrap_or(row)
    }

    /// The branch on `row`, or the base as a branch on its row.
    pub(super) fn branch(&self, row: usize) -> Option<&Branch> {
        match self.rows.get(row)? {
            Row::Branch { index, .. } => self.branches.get(*index),
            Row::Base => self.base_branch.as_ref(),
            _ => None,
        }
    }

    /// The commit on `row`.
    pub(super) fn commit(&self, row: usize) -> Option<&git::Commit> {
        match self.rows.get(row)? {
            Row::Commit { branch, commit, .. } => {
                Some(&self.branches.get(*branch)?.commits.get(*commit)?.commit)
            }
            _ => None,
        }
    }

    /// The branch on `row`, or the branch of the commit on `row`, with
    /// the number of branches in its stack: 1 outside the stacks.
    pub(super) fn lane(&self, row: usize) -> Option<(&Branch, usize)> {
        match self.rows.get(row)? {
            Row::Branch { index, .. } | Row::Commit { branch: index, .. } => {
                let size = self.stack_sizes.get(*index).copied().unwrap_or(1);
                Some((self.branches.get(*index)?, size))
            }
            _ => None,
        }
    }

    /// The names of the applied lanes, top to bottom.
    pub(super) fn applied_lanes(&self) -> impl Iterator<Item = &str> {
        self.branches
            .iter()
            .filter(|branch| branch.id.is_some())
            .map(|branch| branch.name.as_str())
    }

    pub(super) fn key(&self, row: usize) -> Option<Key> {
        match self.rows.get(row)? {
            Row::Base => Some(Key::Base),
            Row::Branch { index, .. } => Some(Key::Branch(self.branches.get(*index)?.name.clone())),
            Row::File { .. } => {
                let (commit, path) = self.file(row)?;
                Some(Key::File {
                    commit: commit.id.clone(),
                    path: path.to_string(),
                })
            }
            _ => self.commit(row).map(|c| Key::Commit(c.id.clone())),
        }
    }

    /// The commit that changes the file on `row`.
    pub(super) fn file_commit(&self, row: usize) -> Option<&git::Commit> {
        self.file(row).map(|(commit, _)| commit)
    }

    /// The file on `row`, with the commit that changes it.
    fn file(&self, row: usize) -> Option<(&git::Commit, &str)> {
        match self.rows.get(row)? {
            Row::File {
                branch,
                commit,
                file,
            } => {
                let commit = &self.branches.get(*branch)?.commits.get(*commit)?.commit;
                Some((commit, self.path(commit, *file)?))
            }
            _ => None,
        }
    }

    /// The path at `file` in the list of `commit`.
    fn path(&self, commit: &git::Commit, file: usize) -> Option<&str> {
        Some(self.files.get(&commit.id)?.get(file)?.path.as_str())
    }

    /// The row of `key`. A file with no row finds the row of its commit.
    pub(super) fn find(&self, key: &Key) -> Option<usize> {
        let row = (0..self.len()).find(|&row| self.key(row).as_ref() == Some(key));
        match key {
            Key::File { commit, .. } if row.is_none() => self.find(&Key::Commit(commit.clone())),
            _ => row,
        }
    }

    pub(super) fn lines(&self, now: i64, theme: &Theme) -> Vec<Line<'static>> {
        let style = Styles::new(theme);
        self.rows
            .iter()
            .map(|row| match *row {
                Row::Connector(text) => Line::raw(text),
                Row::Branch { index, notch } => {
                    let branch = &self.branches[index];
                    match notch {
                        Some(notch) => stacked_branch_line(branch, notch, &style),
                        None => branch_row(branch, now, theme),
                    }
                }
                Row::Commit {
                    branch,
                    commit,
                    id_width,
                } => commit_line(&self.branches[branch].commits[commit], id_width, &style),
                Row::File {
                    branch,
                    commit,
                    file,
                } => {
                    let commit = &self.branches[branch].commits[commit].commit;
                    let file = self.files.get(&commit.id).and_then(|list| list.get(file));
                    file.map_or_else(
                        || file_line(Vec::new()),
                        |file| committed_file(file, &style, theme),
                    )
                }
                Row::FilesLoading => file_line(vec![Span::styled("Loading…", style.muted)]),
                Row::MoreFiles(rest) => file_line(vec![Span::styled(
                    format!("… {rest} more files"),
                    style.muted,
                )]),
                Row::More => Line::from(vec![Span::raw("┊ "), Span::styled("…", style.muted)]),
                Row::Upstream => {
                    let (target, behind) = self.base.as_ref().map_or(("upstream", 0), |base| {
                        (base.target.as_deref().unwrap_or("upstream"), base.behind)
                    });
                    Line::from(vec![
                        Span::raw("┊ "),
                        Span::styled(format!("{target} +{behind}"), style.muted),
                    ])
                }
                Row::Base => self
                    .base
                    .as_ref()
                    .map_or_else(Line::default, |base| base_line(base, &style)),
                Row::Heading => Line::from(Span::styled(self.heading, style.muted)),
            })
            .collect()
    }
}

/// `but status`'s style roles, in the theme's colors.
struct Styles {
    cli_id: Style,
    branch: Style,
    commit_id: Style,
    muted: Style,
    passing: Style,
    failing: Style,
    pr_number: Style,
}

impl Styles {
    fn new(theme: &Theme) -> Self {
        let fg = |rgb| Style::default().fg(rgb_to_color(rgb));
        Self {
            cli_id: fg(theme.separator).add_modifier(Modifier::BOLD),
            branch: fg(theme.status_added),
            commit_id: fg(theme.status_typechange),
            muted: fg(theme.muted),
            passing: fg(theme.status_added),
            failing: fg(theme.status_deleted),
            pr_number: Style::default().add_modifier(Modifier::BOLD),
        }
    }
}

/// `┊╭┄ to [top-feature]`, with `(no commits)` after an empty branch.
/// A git branch has no CLI ID: `┊╭┄ [main]`.
fn stacked_branch_line(branch: &Branch, notch: char, style: &Styles) -> Line<'static> {
    let mut spans = vec![Span::raw(format!("┊{notch}┄ "))];
    if let Some(id) = &branch.id {
        spans.push(Span::styled(id.clone(), style.cli_id));
        spans.push(Span::raw(" "));
    }
    spans.extend([
        Span::raw("["),
        Span::styled(branch.name.clone(), style.branch),
        Span::raw("]"),
    ]);
    if branch.commits.is_empty() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled("(no commits)", style.muted));
    }
    if let Some(pr) = &branch.pr {
        spans.push(Span::raw(" "));
        spans.extend(pr_badge(pr, style));
    }
    Line::from(spans)
}

/// `#31 ✓`: the number with its digits in bold, then `✓`, `✗` or `…`
/// when a check reports.
fn pr_badge(pr: &PullRequest, style: &Styles) -> Vec<Span<'static>> {
    let mut spans = vec![
        Span::raw("#"),
        Span::styled(pr.number.to_string(), style.pr_number),
    ];
    if let Some(checks) = pr.checks {
        let (mark, color) = match checks {
            Checks::Passing => ("✓", style.passing),
            Checks::Failing => ("✗", style.failing),
            Checks::Pending => ("…", style.muted),
        };
        spans.push(Span::raw(" "));
        spans.push(Span::styled(mark, color));
    }
    spans
}

/// The title of the main view on a lane with a pull request: the badge,
/// then the PR title when `but` gave one, `#31 ✓: Fix it`, fit to `width`
/// columns. A long PR title is cut and ends in `…`.
pub(super) fn pr_title(pr: &PullRequest, width: usize, theme: &Theme) -> Line<'static> {
    let mut spans = pr_badge(pr, &Styles::new(theme));
    if let Some(title) = &pr.title {
        let room = width.saturating_sub(Line::from(spans.clone()).width());
        spans.push(Span::raw(shorten_right(&format!(": {title}"), room)));
    }
    Line::from(spans)
}

/// `┴ 3917b63 (common base, origin/main) 2026-10-14 init`.
fn base_line(base: &Base, style: &Styles) -> Line<'static> {
    let label = match &base.target {
        Some(target) => format!("(common base, {target})"),
        None => "(common base)".to_string(),
    };
    Line::from(vec![
        Span::raw("┴ "),
        Span::styled(base.id.chars().take(7).collect::<String>(), style.commit_id),
        Span::raw(" "),
        Span::styled(label, style.muted),
        Span::raw(format!(" {} ", base.date)),
        Span::raw(base.summary.clone()),
    ])
}

/// A row under a commit, indented as `but status -f` indents a file.
fn file_line(spans: Vec<Span<'static>>) -> Line<'static> {
    let mut line = vec![Span::raw("┊│     ")];
    line.extend(spans);
    Line::from(line)
}

/// `┊│     vzpw:ymkt M src/main.rs`, as `but status -f` draws a file.
/// The letter takes the color that the Changes tree gives its change.
fn committed_file(file: &CommitFile, style: &Styles, theme: &Theme) -> Line<'static> {
    let letter = Style::default().fg(status_color(change_status(file.letter), theme));
    file_line(vec![
        Span::styled(file.id.clone(), style.commit_id),
        Span::raw(" "),
        Span::styled(file.letter.to_string(), letter),
        Span::raw(format!(" {}", file.path)),
    ])
}

/// The change of the Changes tree for a change letter of `but status -f`.
fn change_status(letter: char) -> FileStatus {
    match letter {
        'A' => FileStatus::Added,
        'D' => FileStatus::Deleted,
        'R' => FileStatus::Renamed,
        _ => FileStatus::Modified,
    }
}

/// `┊●   swuu top`, the ID padded to the branch's widest.
fn commit_line(commit: &StatusCommit, id_width: usize, style: &Styles) -> Line<'static> {
    let pad = id_width.saturating_sub(commit.id.len());
    let subject = if commit.commit.summary.is_empty() {
        Span::styled("(no commit message)", style.muted)
    } else {
        Span::raw(commit.commit.summary.clone())
    };
    Line::from(vec![
        Span::raw("┊●   "),
        Span::styled(commit.id.clone(), style.commit_id),
        Span::raw(" ".repeat(pad + 1)),
        subject,
    ])
}

#[cfg(test)]
mod tests;
