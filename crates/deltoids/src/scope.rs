//! Diff hunks with tree-sitter scope context.
//!
//! [`Diff::compute`] diffs two texts line by line and groups the changes
//! into [`Hunk`]s. When the language parses, each hunk's context grows to
//! the scope it changes (function, class, statement, literal) and carries
//! the scope's ancestor chain as its breadcrumb; otherwise hunks get the
//! standard 3 lines of context. Every changed line appears in exactly one
//! hunk, and hunks never overlap. [`Diff::expand`] grows one hunk's context
//! by one scope level on request, and [`Diff::shrink`] undoes that.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::Language;
use crate::definitions::DefinitionDiff;
use crate::engine::{DiffOp, Snapshot};
use crate::markdown::MarkdownDiff;
use crate::syntax::ParsedFile;
use expansion::Expansion;
use serde::{Deserialize, Serialize};

mod expansion;
mod hunks;

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    Added,
    Removed,
    Context,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
    pub lines: Vec<DiffLine>,
    pub ancestors: Vec<ScopeNode>,
}

/// One run of consecutive lines inside a `Hunk`.
///
/// `Context` is a single unchanged line. `Change` is a maximal run of
/// consecutive `Added`/`Removed` lines, ready to feed into intraline
/// emphasis pairing. Splitting on context boundaries matches what
/// renderers need: context lines render directly, change runs render as
/// a paired subhunk.
#[derive(Debug, Clone, Copy)]
pub enum HunkRun<'a> {
    Context(&'a DiffLine),
    Change(&'a [DiffLine]),
}

impl Hunk {
    /// Walk the hunk as a sequence of context singletons and maximal
    /// change runs.
    pub fn runs(&self) -> impl Iterator<Item = HunkRun<'_>> {
        HunkRunsIter {
            lines: &self.lines,
            index: 0,
        }
    }
}

struct HunkRunsIter<'a> {
    lines: &'a [DiffLine],
    index: usize,
}

impl<'a> Iterator for HunkRunsIter<'a> {
    type Item = HunkRun<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.index >= self.lines.len() {
            return None;
        }
        let line = &self.lines[self.index];
        if matches!(line.kind, LineKind::Context) {
            self.index += 1;
            return Some(HunkRun::Context(line));
        }
        let start = self.index;
        while self.index < self.lines.len()
            && !matches!(self.lines[self.index].kind, LineKind::Context)
        {
            self.index += 1;
        }
        Some(HunkRun::Change(&self.lines[start..self.index]))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeNode {
    pub kind: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
}

impl ScopeNode {
    /// 0-based, end-exclusive line span (`start_line`/`end_line` are
    /// 1-based and inclusive).
    pub(crate) fn lines(&self) -> Range<usize> {
        self.start_line.saturating_sub(1)..self.end_line
    }
}

/// A diff enriched with tree-sitter scope information.
///
/// Use `Diff::compute()` to create a diff from original and updated content.
/// The diff provides both raw diff text and structured hunks with
/// ancestor scope chains.
#[derive(Debug, Clone)]
pub struct Diff {
    snapshot: Snapshot,
    hunks: Vec<Hunk>,
    language: Option<Language>,
    highlight: Option<String>,
    original: Arc<str>,
    updated: Arc<str>,
    /// Old-line ranges the reader asked to see through [`Diff::expand`].
    widened: Vec<Range<usize>>,
    /// [`Diff::definitions`], computed on first use. Expanding or
    /// shrinking hunks keeps it: it does not depend on hunk context.
    definitions: OnceLock<Option<Arc<DefinitionDiff>>>,
    /// [`Diff::markdown`], computed on first use. It follows the hunks, so
    /// a rebuilt diff computes its own.
    markdown: OnceLock<Option<Arc<MarkdownDiff>>>,
}

impl Diff {
    /// Compute a diff between original and updated content.
    ///
    /// Parses both sides with tree-sitter (when the language is supported)
    /// to grow each hunk's context to the scope it changes and to name the
    /// hunk with its ancestor scope chain. The `text()` method returns
    /// standard 3-line context.
    pub fn compute(original: &str, updated: &str, path: &str) -> Self {
        let snapshot = Snapshot::compute(original, updated);
        let language = Language::detect(path, updated).or_else(|| Language::detect(path, original));
        let highlight = Language::detect_highlight_name(path, updated)
            .or_else(|| Language::detect_highlight_name(path, original));
        let hunks = with_expansion(original, updated, language, |expansion| {
            build_hunks(&snapshot, original, updated, expansion, &[])
        });
        Diff {
            snapshot,
            hunks,
            language,
            highlight,
            original: Arc::from(original),
            updated: Arc::from(updated),
            widened: Vec::new(),
            definitions: OnceLock::new(),
            markdown: OnceLock::new(),
        }
    }

    /// An unchanged file shown whole: one context hunk over every line,
    /// for reading a file the diff does not touch. Empty text has no
    /// hunks. Nothing expands, shrinks, or reveals.
    pub fn whole(text: &str, path: &str) -> Self {
        let lines: Vec<DiffLine> = text
            .lines()
            .map(|line| DiffLine {
                kind: LineKind::Context,
                content: line.to_string(),
            })
            .collect();
        let hunks = if lines.is_empty() {
            Vec::new()
        } else {
            vec![Hunk {
                old_start: 1,
                new_start: 1,
                lines,
                ancestors: Vec::new(),
            }]
        };
        Diff {
            snapshot: Snapshot::compute(text, text),
            hunks,
            language: Language::detect(path, text),
            highlight: Language::detect_highlight_name(path, text),
            original: Arc::from(text),
            updated: Arc::from(text),
            widened: Vec::new(),
            definitions: OnceLock::new(),
            markdown: OnceLock::new(),
        }
    }

    /// This diff with the hunk nearest new-file `line` (1-based) grown
    /// until it shows that line, through the levels [`Diff::expand`]
    /// steps through. The growth is recorded as one expansion, so one
    /// [`Diff::shrink`] folds it back. Returns `None` when a hunk already
    /// shows the line, the line is not in the new file, or the diff has
    /// no hunks.
    pub fn reveal(&self, line: usize) -> Option<Diff> {
        let target = line.checked_sub(1)?;
        if self
            .hunks
            .iter()
            .any(|hunk| new_span(hunk).contains(&target))
        {
            return None;
        }
        let old_line = self.snapshot.ops().iter().find_map(|op| match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } if (new_index..new_index + len).contains(&target) => {
                Some(old_index + target - new_index)
            }
            _ => None,
        })?;
        let hunk = self
            .hunks
            .iter()
            .min_by_key(|hunk| distance(old_span(hunk), old_line))?;
        let (original, updated) = (&*self.original, &*self.updated);
        with_expansion(original, updated, self.language, |expansion| {
            let total_old = original.lines().count();
            let changed = changed_span(hunk);
            let mut shown = old_span(hunk);
            while !shown.contains(&old_line) {
                shown = expansion.next_level(shown, changed.clone(), total_old)?;
            }
            let mut widened = self.widened.clone();
            widened.push(shown);
            Some(self.rebuilt(expansion, widened))
        })
    }

    /// This diff with hunk `index`'s context grown one scope level
    /// outward, merged with any hunks it now overlaps.
    ///
    /// The next level is the innermost enclosing scope (function, class,
    /// module, …) larger than the hunk's old lines; failing that, the
    /// innermost larger syntax node (a Markdown section, a data literal);
    /// failing that, the whole file. Files that do not parse grow by 20
    /// lines on each side. Returns `None` when the hunk already shows the
    /// whole old file or `index` is out of range.
    pub fn expand(&self, index: usize) -> Option<Diff> {
        let hunk = self.hunks.get(index)?;
        let (original, updated) = (&*self.original, &*self.updated);
        with_expansion(original, updated, self.language, |expansion| {
            let level = expansion.next_level(
                old_span(hunk),
                changed_span(hunk),
                original.lines().count(),
            )?;
            let mut widened = self.widened.clone();
            widened.push(level);
            Some(self.rebuilt(expansion, widened))
        })
    }

    /// This diff with every hunk's context grown one scope level outward,
    /// as [`Diff::expand`] grows one. Levels come from the hunks as they
    /// are now, so hunks that the growth merges still each grow once;
    /// hunks that grow to the same scope record it once. Returns `None` when every hunk already shows the whole old file.
    pub fn expand_all(&self) -> Option<Diff> {
        let (original, updated) = (&*self.original, &*self.updated);
        with_expansion(original, updated, self.language, |expansion| {
            let total_old = original.lines().count();
            let mut levels: Vec<Range<usize>> = self
                .hunks
                .iter()
                .filter_map(|hunk| {
                    expansion.next_level(old_span(hunk), changed_span(hunk), total_old)
                })
                .collect();
            levels.sort_by_key(|level| (level.start, level.end));
            levels.dedup();
            if levels.is_empty() {
                return None;
            }
            let mut widened = self.widened.clone();
            widened.extend(levels);
            Some(self.rebuilt(expansion, widened))
        })
    }

    /// This diff with the latest [`Diff::expand`] that reached hunk
    /// `index` undone. A hunk that expansion merged splits back apart.
    /// Returns `None` when no expansion reached the hunk or `index` is out
    /// of range.
    pub fn shrink(&self, index: usize) -> Option<Diff> {
        let changed = changed_span(self.hunks.get(index)?);
        let latest = self
            .widened
            .iter()
            .rposition(|range| range.start <= changed.end && changed.start <= range.end)?;
        let mut widened = self.widened.clone();
        widened.remove(latest);
        with_expansion(&self.original, &self.updated, self.language, |expansion| {
            Some(self.rebuilt(expansion, widened))
        })
    }

    /// This diff with every hunk shrunk as [`Diff::shrink`] shrinks one:
    /// the latest expansion that reached each hunk is undone. A hunk that
    /// several expansions merged loses only its latest one. Returns
    /// `None` when no expansion reached any hunk.
    pub fn shrink_all(&self) -> Option<Diff> {
        let mut latest: Vec<usize> = self
            .hunks
            .iter()
            .filter_map(|hunk| {
                let changed = changed_span(hunk);
                self.widened
                    .iter()
                    .rposition(|range| range.start <= changed.end && changed.start <= range.end)
            })
            .collect();
        if latest.is_empty() {
            return None;
        }
        latest.sort_unstable();
        latest.dedup();
        let mut widened = self.widened.clone();
        for index in latest.into_iter().rev() {
            widened.remove(index);
        }
        with_expansion(&self.original, &self.updated, self.language, |expansion| {
            Some(self.rebuilt(expansion, widened))
        })
    }

    /// This diff with its hunks rebuilt to show `widened`.
    fn rebuilt(&self, expansion: &Expansion<'_>, widened: Vec<Range<usize>>) -> Diff {
        Diff {
            hunks: build_hunks(
                &self.snapshot,
                &self.original,
                &self.updated,
                expansion,
                &widened,
            ),
            snapshot: self.snapshot.clone(),
            language: self.language,
            highlight: self.highlight.clone(),
            original: Arc::clone(&self.original),
            updated: Arc::clone(&self.updated),
            widened,
            definitions: self.definitions.clone(),
            markdown: OnceLock::new(),
        }
    }

    /// Returns the diff text with standard 3-line context.
    pub fn text(&self) -> &str {
        self.snapshot.unified_text()
    }

    /// Returns the full updated (new-side) content.
    pub fn updated(&self) -> &str {
        &self.updated
    }

    /// Whether the original side is empty, so every line of the file is
    /// added. Renderers draw such a file without the added background.
    pub fn is_new_file(&self) -> bool {
        self.original.is_empty()
    }

    /// Returns the enriched hunks.
    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    /// Returns the detected language used for tree-sitter scope expansion.
    pub fn language(&self) -> Option<Language> {
        self.language
    }

    /// What the change did to the file's definitions: which functions,
    /// types, constants, sections, and keys were added, removed, modified,
    /// renamed, or moved. Computed on first call and kept; `None` when the
    /// language has no tree-sitter support.
    pub fn definitions(&self) -> Option<&DefinitionDiff> {
        self.definitions
            .get_or_init(|| {
                let language = self.language?;
                DefinitionDiff::of(language, &self.original, &self.updated, self.snapshot.ops())
                    .map(Arc::new)
            })
            .as_deref()
    }

    /// The change as Markdown blocks (see [`MarkdownDiff`]). Computed on
    /// first call and kept; `None` when the file is not Markdown.
    pub fn markdown(&self) -> Option<&MarkdownDiff> {
        self.markdown
            .get_or_init(|| {
                (self.language == Some(Language::Markdown)).then(|| {
                    Arc::new(MarkdownDiff::of(
                        &self.original,
                        &self.updated,
                        self.snapshot.ops(),
                        &self.hunks,
                    ))
                })
            })
            .as_deref()
    }

    /// Returns the detected syntect syntax name used as the highlight key.
    pub fn highlight(&self) -> Option<&str> {
        self.highlight.as_deref()
    }
}

// ---------------------------------------------------------------------------
// Hunk construction
// ---------------------------------------------------------------------------

/// Old lines a hunk shows: its context and removed lines. Empty at the
/// insertion point for a hunk that only adds lines.
fn old_span(hunk: &Hunk) -> Range<usize> {
    let start = hunk.old_start - 1;
    let len = hunk
        .lines
        .iter()
        .filter(|line| line.kind != LineKind::Added)
        .count();
    start..start + len
}

/// New lines a hunk shows: its context and added lines.
fn new_span(hunk: &Hunk) -> Range<usize> {
    let start = hunk.new_start - 1;
    let len = hunk
        .lines
        .iter()
        .filter(|line| line.kind != LineKind::Removed)
        .count();
    start..start + len
}

/// How many lines `line` sits outside `span`; 0 inside it.
fn distance(span: Range<usize>, line: usize) -> usize {
    if line < span.start {
        span.start - line
    } else {
        line.saturating_sub(span.end.saturating_sub(1))
    }
}

/// Old lines from the hunk's first change to its last removed line. Empty
/// at the insertion point for a hunk that only adds lines.
fn changed_span(hunk: &Hunk) -> Range<usize> {
    let mut old_at = hunk.old_start - 1;
    let mut changed: Option<Range<usize>> = None;
    for line in &hunk.lines {
        match line.kind {
            LineKind::Context => old_at += 1,
            LineKind::Removed => {
                let start = changed.map_or(old_at, |range| range.start);
                changed = Some(start..old_at + 1);
                old_at += 1;
            }
            LineKind::Added => {
                changed.get_or_insert(old_at..old_at);
            }
        }
    }
    changed.unwrap_or(old_at..old_at)
}

/// Build the hunk list for a diff, showing at least the `widened` old
/// lines around the changes inside them.
fn build_hunks(
    snapshot: &Snapshot,
    original: &str,
    updated: &str,
    expansion: &Expansion<'_>,
    widened: &[Range<usize>],
) -> Vec<Hunk> {
    let old_lines: Vec<&str> = original.lines().collect();
    let new_lines: Vec<&str> = updated.lines().collect();
    hunks::build(snapshot.ops(), &old_lines, &new_lines, expansion, widened)
}

/// Run `f` with the diff's context policy. A new file (empty original) is
/// all additions, so scope context would only add misleading breadcrumbs;
/// it and files that do not parse get plain context.
fn with_expansion<R>(
    original: &str,
    updated: &str,
    language: Option<Language>,
    f: impl FnOnce(&Expansion<'_>) -> R,
) -> R {
    let parsed = language
        .filter(|_| !original.is_empty())
        .and_then(|language| {
            Some((
                ParsedFile::parse_as(language, original)?,
                ParsedFile::parse_as(language, updated)?,
            ))
        });
    let expansion = match &parsed {
        Some((old, new)) => Expansion::Scoped { old, new },
        None => Expansion::Plain,
    };
    f(&expansion)
}
