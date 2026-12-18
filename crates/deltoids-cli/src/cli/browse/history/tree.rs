//! The branches section's rows, drawn the way `but status` draws them:
//! each stack's branches with their commits, closed by the common base,
//! then the other branches under a heading.
//!
//! The uncommitted changes sit above these rows in the Status panel.
//! Branch, commit, file and base rows can be selected; the base opens like a
//! branch whose log starts at the base commit. Graph connectors are
//! there to read.

use std::collections::HashSet;
use std::ops::Range;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use deltoids::render_tui::rgb_to_color;
use deltoids::{Theme, git};
use deltoids_review::tree::{self, TreeRow};

use super::branch_row;
use crate::cli::browse::text::shorten_right;
use crate::cli::browse::vcs::{
    Base, Branch, Checks, OverviewContent, PullRequest, Stack, StatusCommit,
};
use crate::sidebar::{FileStatus, IconMode, tree_line};

/// How many files a commit lists before one row counts the rest.
const FILE_ROWS: usize = 20;

/// What a selection holds on to across refreshes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Branch(String),
    Commit(String),
    File {
        commit: String,
        path: String,
    },
    /// The common base, whatever its commit or target.
    Base,
}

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
    /// A file or a directory of the commit above, by its row in
    /// `Tree::file_rows`.
    File {
        branch: usize,
        commit: usize,
        row: usize,
    },
    /// `… 5 more files`: the files of the commit past [`FILE_ROWS`].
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

/// A row of a commit's file tree.
struct FileRow {
    row: TreeRow,
    /// The path from the root of the repository. A directory ends in `/`.
    path: String,
    /// The change of a file, `None` for a directory.
    status: Option<FileStatus>,
}

pub(super) struct Tree {
    /// Stacked branches top to bottom, then the others.
    branches: Vec<Branch>,
    /// The branches of each stack, as indexes into `branches`.
    stacks: Vec<Range<usize>>,
    base: Option<Base>,
    /// The base as a branch, for its log and commit list.
    base_branch: Option<Branch>,
    heading: &'static str,
    /// The file tree of every commit, one after the other.
    file_rows: Vec<FileRow>,
    icons: IconMode,
    rows: Vec<Row>,
}

impl Tree {
    /// The rows of `content`, with the files of each commit whose change ID
    /// is in `open`.
    pub(super) fn new(content: OverviewContent, open: &HashSet<String>) -> Self {
        let mut tree = Self {
            branches: Vec::new(),
            stacks: Vec::new(),
            base_branch: content.base.as_ref().map(Base::branch),
            base: content.base,
            heading: content.others_heading,
            file_rows: Vec::new(),
            icons: IconMode::from_env(),
            rows: Vec::new(),
        };
        for stack in content.stacks {
            tree.push_stack(stack, open);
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
            tree.push_branch(branch, None, open);
        }
        tree
    }

    /// A stack's branches, each with its commits, closed by `├╯` and a
    /// spacer.
    fn push_stack(&mut self, stack: Stack, open: &HashSet<String>) {
        let first = self.branches.len();
        for (position, branch) in stack.branches.into_iter().enumerate() {
            if position > 0 {
                self.rows.push(Row::Connector("┊│"));
            }
            let notch = if position == 0 { '╭' } else { '├' };
            self.push_branch(branch, Some(notch), open);
        }
        self.stacks.push(first..self.branches.len());
        self.rows.push(Row::Connector("├╯"));
        self.rows.push(Row::Connector("┊"));
    }

    fn push_branch(&mut self, branch: Branch, notch: Option<char>, open: &HashSet<String>) {
        let index = self.branches.len();
        self.rows.push(Row::Branch { index, notch });
        let id_width = branch.commits.iter().map(|c| c.id.len()).max().unwrap_or(0);
        for (commit, listed) in branch.commits.iter().enumerate() {
            self.rows.push(Row::Commit {
                branch: index,
                commit,
                id_width,
            });
            if open.contains(&listed.change_id) {
                self.push_files(index, commit, listed);
            }
        }
        if branch.truncated {
            self.rows.push(Row::More);
        }
        self.branches.push(branch);
    }

    /// The files of `listed` as the tree that its review shows.
    fn push_files(&mut self, branch: usize, commit: usize, listed: &StatusCommit) {
        let paths = listed.files.iter().map(|file| file.path.as_str());
        let mut parents: Vec<String> = Vec::new();
        for tree_row in tree::rows(paths.enumerate().take(FILE_ROWS)) {
            let (path, status) = match &tree_row {
                TreeRow::Dir { label, depth } => {
                    parents.truncate(*depth);
                    parents.push(label.clone());
                    (parents.concat(), None)
                }
                TreeRow::File { index, .. } => {
                    let file = &listed.files[*index];
                    (file.path.clone(), Some(file.status))
                }
            };
            self.rows.push(Row::File {
                branch,
                commit,
                row: self.file_rows.len(),
            });
            self.file_rows.push(FileRow {
                row: tree_row,
                path,
                status,
            });
        }
        let more = listed.files.len().saturating_sub(FILE_ROWS);
        if more > 0 {
            self.rows.push(Row::MoreFiles(more));
        }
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
            Some(Row::Branch { .. } | Row::Commit { .. } | Row::File { .. } | Row::Base)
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

    /// The path of the file or directory on `row`, with its commit.
    pub(super) fn file(&self, row: usize) -> Option<(&git::Commit, &str)> {
        let Row::File {
            branch,
            commit,
            row,
        } = *self.rows.get(row)?
        else {
            return None;
        };
        let commit = &self.branches[branch].commits[commit].commit;
        Some((commit, &self.file_rows[row].path))
    }

    /// The change IDs of the commits whose files `row` shows or hides: its
    /// commit, a file's commit, or every commit of a branch.
    pub(super) fn changes(&self, row: usize) -> Vec<&str> {
        let commits = match self.rows.get(row) {
            Some(Row::Branch { index, .. }) => &self.branches[*index].commits[..],
            Some(Row::Commit { branch, commit, .. } | Row::File { branch, commit, .. }) => {
                &self.branches[*branch].commits[*commit..=*commit]
            }
            _ => &[],
        };
        commits.iter().map(|c| c.change_id.as_str()).collect()
    }

    /// The stack of the branch or commit on `row`, top first, and the
    /// position of that branch in it.
    pub(super) fn stack(&self, row: usize) -> Option<(&[Branch], usize)> {
        let (Row::Branch { index, .. } | Row::Commit { branch: index, .. }) = self.rows.get(row)?
        else {
            return None;
        };
        let stack = self.stacks.iter().find(|stack| stack.contains(index))?;
        Some((&self.branches[stack.clone()], index - stack.start))
    }

    /// The branches of every stack, top to bottom.
    pub(super) fn stacked(&self) -> impl Iterator<Item = &Branch> {
        self.stacks
            .iter()
            .flat_map(|stack| &self.branches[stack.clone()])
    }

    pub(super) fn key(&self, row: usize) -> Option<Key> {
        match self.rows.get(row)? {
            Row::Base => Some(Key::Base),
            Row::Branch { index, .. } => Some(Key::Branch(self.branches.get(*index)?.name.clone())),
            Row::File { .. } => self.file(row).map(|(commit, path)| Key::File {
                commit: commit.id.clone(),
                path: path.to_string(),
            }),
            _ => self.commit(row).map(|c| Key::Commit(c.id.clone())),
        }
    }

    /// The row of `key`, or of its commit for a file that has no row.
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
                Row::File { row, .. } => {
                    let file = &self.file_rows[row];
                    let mut line = tree_line(&file.row, file.status, self.icons, theme);
                    line.spans.insert(0, Span::raw(FILE_INDENT));
                    line
                }
                Row::MoreFiles(rest) => Line::from(vec![
                    Span::raw(FILE_INDENT),
                    Span::styled(format!("… {rest} more files"), style.muted),
                ]),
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

/// The graph before a row of a commit's file tree.
const FILE_INDENT: &str = "┊│   ";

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
