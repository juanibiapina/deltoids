//! A Markdown file's change as blocks: [`MarkdownDiff`] lists the blocks
//! a change touched, removed before added, with one unchanged block around
//! each group, gaps for the unchanged blocks left out, and the headings a
//! group sits under. Frontends render each block as Markdown.
//!
//! An unchanged block shows when the diff's hunks show one of its lines, so
//! the view grows and shrinks with the hunks' context.
//!
//! Blocks are the document's top-level blocks, with a top-level list split
//! into its items. A block is changed when one of its lines changed, and an
//! old and a new block that share an unchanged line are two versions of one
//! block: when either changed, both show. A change that touches no block
//! (blank lines between blocks) shows the whole document unchanged.

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::engine::DiffOp;
use crate::{Hunk, LineKind};

/// A Markdown file's change, in the order a reader goes through it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownDiff {
    pub items: Vec<MarkdownItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownItem {
    /// The headings, outermost first, that the next group of blocks sits
    /// under. Follows a [`MarkdownItem::Gap`].
    Breadcrumb(Vec<String>),
    Block(MarkdownBlock),
    /// This many unchanged blocks left out.
    Gap(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownBlock {
    pub change: BlockChange,
    /// The 1-based line the block starts on: in the old file when removed,
    /// in the new one otherwise.
    pub line: usize,
    /// The 1-based line the block ends on, on the same side as `line`.
    pub last_line: usize,
    pub content: BlockContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockChange {
    Context,
    Added,
    /// An old block, gone from the new file.
    Removed,
    /// A new block that is another version of the old block `before`,
    /// which started on old line `old_line`: the same kind of block in
    /// the same place, sharing an unchanged line or replacing it outright.
    Modified {
        before: BlockContent,
        old_line: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockContent {
    /// The block's Markdown source, to render as Markdown.
    Markdown(String),
    /// A top-level fenced code block: its info string's first word, its
    /// code without the fences, and the syntect syntax that word names.
    Fence {
        language: String,
        code: String,
        highlight: Option<String>,
    },
}

impl MarkdownDiff {
    pub(crate) fn of(
        original: &str,
        updated: &str,
        ops: &[DiffOp],
        hunks: &[Hunk],
    ) -> MarkdownDiff {
        let old = split(original);
        let new = split(updated);
        let rows = Rows::of(ops, original.lines().count(), updated.lines().count());
        let entries = Entries::of(&old, &new, &rows);
        let items = if entries.changed.iter().any(|changed| *changed) {
            let shown = entries.shown(&new, &shown_lines(hunks, updated.lines().count()));
            entries.items(&old, &new, &shown)
        } else {
            new.iter()
                .map(|block| block.item(BlockChange::Context))
                .collect()
        };
        MarkdownDiff { items }
    }
}

/// One block of a file.
#[derive(Debug)]
struct Block {
    /// 0-based, end-exclusive lines, trailing blank lines left out.
    lines: Range<usize>,
    /// Its level and text, for a heading.
    heading: Option<(u8, String)>,
    content: BlockContent,
}

impl Block {
    fn item(&self, change: BlockChange) -> MarkdownItem {
        MarkdownItem::Block(MarkdownBlock {
            change,
            line: self.lines.start + 1,
            last_line: self.lines.end,
            content: self.content.clone(),
        })
    }
}

/// The options `tui-markdown` parses with, so blocks split where they
/// render.
fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_GFM
        | Options::ENABLE_TABLES
}

/// `text`'s blocks in order.
fn split(text: &str) -> Vec<Block> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let line_of = |byte: usize| starts.partition_point(|start| *start <= byte) - 1;
    let mut splitter = Splitter::default();
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        splitter.event(event, range);
    }
    splitter
        .found
        .into_iter()
        .filter_map(|found| {
            let source = text[found.bytes.clone()].trim_end();
            if source.trim().is_empty() {
                return None;
            }
            let end = found.bytes.start + source.len();
            let lines = line_of(found.bytes.start)..line_of(end - 1) + 1;
            let content = match found.fence {
                Some(language) => BlockContent::Fence {
                    highlight: crate::language::highlight_name_for_token(&language),
                    language,
                    code: found
                        .text
                        .strip_suffix('\n')
                        .unwrap_or(&found.text)
                        .to_string(),
                },
                None => BlockContent::Markdown(source.to_string()),
            };
            Some(Block {
                lines,
                heading: found
                    .heading
                    .map(|level| (level, found.text.trim().to_string())),
                content,
            })
        })
        .collect()
}

/// A block found in the event stream, before its lines are known.
struct Found {
    bytes: Range<usize>,
    heading: Option<u8>,
    /// The language of a top-level fence.
    fence: Option<String>,
    /// A heading's text, or a fence's code.
    text: String,
}

#[derive(Default)]
struct Splitter {
    found: Vec<Found>,
    depth: usize,
    /// The open top-level block is a list, whose items are the blocks.
    in_list: bool,
    /// The open block gathers its text (a heading or a fence).
    gathering: bool,
}

impl Splitter {
    fn event(&mut self, event: Event<'_>, bytes: Range<usize>) {
        match event {
            Event::Start(tag) => {
                self.start(&tag, bytes);
                self.depth += 1;
            }
            Event::End(tag) => {
                self.depth -= 1;
                if self.depth == 0 {
                    self.in_list = false;
                    self.gathering = false;
                }
                if matches!(tag, TagEnd::Heading(_)) {
                    self.gathering = false;
                }
            }
            Event::Text(text) | Event::Code(text) if self.gathering => {
                if let Some(found) = self.found.last_mut() {
                    found.text.push_str(&text);
                }
            }
            Event::Rule | Event::Html(_) if self.depth == 0 => self.push(bytes, None, None),
            _ => {}
        }
    }

    fn start(&mut self, tag: &Tag<'_>, bytes: Range<usize>) {
        match (self.depth, tag) {
            (0, Tag::List(_)) => self.in_list = true,
            (0, Tag::Heading { level, .. }) => {
                self.push(bytes, Some(heading_level(*level)), None);
                self.gathering = true;
            }
            (0, Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                let language = info.split_whitespace().next().unwrap_or("").to_string();
                self.push(bytes, None, Some(language));
                self.gathering = true;
            }
            (0, _) => self.push(bytes, None, None),
            (1, Tag::Item) if self.in_list => self.push(bytes, None, None),
            _ => {}
        }
    }

    fn push(&mut self, bytes: Range<usize>, heading: Option<u8>, fence: Option<String>) {
        self.found.push(Found {
            bytes,
            heading,
            fence,
            text: String::new(),
        });
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// What the line ops say about each line.
struct Rows {
    removed: Vec<bool>,
    added: Vec<bool>,
    /// The new line an unchanged old line became.
    kept: Vec<Option<usize>>,
    /// Where each old line sits in the new file: its own line when kept,
    /// the start of what replaced it when removed.
    position: Vec<usize>,
}

impl Rows {
    fn of(ops: &[DiffOp], old_rows: usize, new_rows: usize) -> Rows {
        let mut rows = Rows {
            removed: vec![false; old_rows],
            added: vec![false; new_rows],
            kept: vec![None; old_rows],
            position: vec![new_rows; old_rows],
        };
        for op in ops {
            rows.mark(*op);
        }
        rows
    }

    fn mark(&mut self, op: DiffOp) {
        let (old, new) = match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for offset in 0..len.min(self.kept.len().saturating_sub(old_index)) {
                    self.kept[old_index + offset] = Some(new_index + offset);
                    self.position[old_index + offset] = new_index + offset;
                }
                return;
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => (0..0, new_index..new_index + new_len),
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index..old_index + old_len, new_index..new_index),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (
                old_index..old_index + old_len,
                new_index..new_index + new_len,
            ),
        };
        let old = old.start.min(self.removed.len())..old.end.min(self.removed.len());
        for line in old {
            self.removed[line] = true;
            self.position[line] = new.start;
        }
        let new = new.start.min(self.added.len())..new.end.min(self.added.len());
        for line in new {
            self.added[line] = true;
        }
    }
}

/// Every new block and every changed old block, in reading order.
struct Entries {
    /// `(old, index)`: an old block, or a new one.
    order: Vec<(bool, usize)>,
    changed: Vec<bool>,
    /// The entry is an old block whose new version is the next entry.
    modified: Vec<bool>,
}

impl Entries {
    fn of(old: &[Block], new: &[Block], rows: &Rows) -> Entries {
        let touched = |blocks: &[Block], marks: &[bool]| -> Vec<bool> {
            blocks
                .iter()
                .map(|block| block.lines.clone().any(|line| marks[line]))
                .collect()
        };
        let mut old_changed = touched(old, &rows.removed);
        let mut new_changed = touched(new, &rows.added);
        let pairs = pairs(old, new, rows);
        while spread(&pairs, &mut old_changed, &mut new_changed) {}
        let mut keyed: Vec<(usize, u8, bool, usize)> = new
            .iter()
            .enumerate()
            .map(|(n, block)| (block.lines.start, 1, false, n))
            .collect();
        for (o, block) in old.iter().enumerate().filter(|(o, _)| old_changed[*o]) {
            let paired = pairs.iter().find(|(p, _)| *p == o);
            let key = paired.map_or(rows.position[block.lines.start], |(_, n)| {
                new[*n].lines.start
            });
            keyed.push((key, 0, true, o));
        }
        keyed.sort_unstable();
        let modified = (0..keyed.len())
            .map(|at| {
                let (Some(&(key, _, true, o)), Some(&(next, _, false, n))) =
                    (keyed.get(at), keyed.get(at + 1))
                else {
                    return false;
                };
                let partners = |side: fn(&(usize, usize)) -> usize, index: usize| {
                    pairs.iter().filter(|pair| side(pair) == index).count()
                };
                let (old_partners, new_partners) = (partners(|p| p.0, o), partners(|p| p.1, n));
                let versions = if pairs.contains(&(o, n)) {
                    old_partners == 1 && new_partners == 1
                } else {
                    old_partners == 0 && new_partners == 0 && key == next
                };
                versions && new_changed[n] && same_kind(&old[o].content, &new[n].content)
            })
            .collect();
        let order: Vec<(bool, usize)> = keyed
            .into_iter()
            .map(|(_, _, is_old, index)| (is_old, index))
            .collect();
        let changed = order
            .iter()
            .map(|&(is_old, index)| is_old || new_changed[index])
            .collect();
        Entries {
            order,
            changed,
            modified,
        }
    }

    fn items(&self, old: &[Block], new: &[Block], shown: &[bool]) -> Vec<MarkdownItem> {
        let mut items = Vec::new();
        let mut headings: Vec<(u8, String)> = Vec::new();
        // The headings above the last block shown: a reader still under
        // them needs no breadcrumb for them.
        let mut seen: Vec<(u8, String)> = Vec::new();
        let mut hidden = 0;
        for (at, &(is_old, index)) in self.order.iter().enumerate() {
            let heading = (!is_old).then(|| new[index].heading.clone()).flatten();
            if !shown[at] {
                hidden += 1;
            } else if hidden > 0 {
                items.push(MarkdownItem::Gap(hidden));
                items.extend(breadcrumb(&headings, heading.as_ref(), &seen));
                hidden = 0;
            }
            if shown[at] {
                items.extend(self.item(at, old, new));
            }
            if let Some((level, text)) = heading {
                headings.retain(|(at_level, _)| *at_level < level);
                headings.push((level, text));
            }
            if shown[at] {
                seen.clone_from(&headings);
            }
        }
        if hidden > 0 {
            items.push(MarkdownItem::Gap(hidden));
        }
        items
    }

    /// Entry `at` as an item. The new version of a modified block carries
    /// the old one; the old one adds no item of its own.
    fn item(&self, at: usize, old: &[Block], new: &[Block]) -> Option<MarkdownItem> {
        let (is_old, index) = self.order[at];
        if is_old {
            return (!self.modified[at]).then(|| old[index].item(BlockChange::Removed));
        }
        let before = at.checked_sub(1).filter(|before| self.modified[*before]);
        Some(match before {
            Some(before) => {
                let block = &old[self.order[before].1];
                new[index].item(BlockChange::Modified {
                    before: block.content.clone(),
                    old_line: block.lines.start + 1,
                })
            }
            None if self.changed[at] => new[index].item(BlockChange::Added),
            None => new[index].item(BlockChange::Context),
        })
    }

    /// Which entries show: the changed ones, and the unchanged ones with a
    /// line among the new lines the hunks show.
    fn shown(&self, new: &[Block], lines: &[bool]) -> Vec<bool> {
        self.order
            .iter()
            .zip(&self.changed)
            .map(|(&(is_old, index), changed)| {
                *changed || !is_old && new[index].lines.clone().any(|line| lines[line])
            })
            .collect()
    }
}

/// Which of the new file's `rows` lines the hunks show.
fn shown_lines(hunks: &[Hunk], rows: usize) -> Vec<bool> {
    let mut shown = vec![false; rows];
    for hunk in hunks {
        let kept = hunk
            .lines
            .iter()
            .filter(|line| line.kind != LineKind::Removed);
        for (line, _) in (hunk.new_start.saturating_sub(1)..).zip(kept) {
            if let Some(slot) = shown.get_mut(line) {
                *slot = true;
            }
        }
    }
    shown
}

/// Whether two blocks can be versions of one block: both Markdown, or
/// both fences of the same language.
fn same_kind(old: &BlockContent, new: &BlockContent) -> bool {
    match (old, new) {
        (BlockContent::Markdown(_), BlockContent::Markdown(_)) => true,
        (BlockContent::Fence { language: a, .. }, BlockContent::Fence { language: b, .. }) => {
            a == b
        }
        _ => false,
    }
}

/// Mark both versions of a block changed when one of them is. Reports
/// whether anything moved, so the caller repeats until nothing does.
fn spread(pairs: &[(usize, usize)], old: &mut [bool], new: &mut [bool]) -> bool {
    let mut moved = false;
    for &(o, n) in pairs {
        if old[o] != new[n] {
            old[o] = true;
            new[n] = true;
            moved = true;
        }
    }
    moved
}

/// The headings above a group that starts with `first` (a heading or not),
/// unless there are none or the reader is still under them: they are
/// among the headings `seen` above the last block shown.
fn breadcrumb(
    headings: &[(u8, String)],
    first: Option<&(u8, String)>,
    seen: &[(u8, String)],
) -> Option<MarkdownItem> {
    let level = first.map_or(u8::MAX, |(level, _)| *level);
    let above: Vec<&(u8, String)> = headings
        .iter()
        .filter(|(at_level, _)| *at_level < level)
        .collect();
    let known = above.len() <= seen.len() && above.iter().zip(seen).all(|(a, b)| *a == b);
    (!above.is_empty() && !known).then(|| {
        MarkdownItem::Breadcrumb(above.into_iter().map(|(_, text)| text.clone()).collect())
    })
}

/// Old and new blocks that share an unchanged line: two versions of one
/// block.
fn pairs(old: &[Block], new: &[Block], rows: &Rows) -> Vec<(usize, usize)> {
    let mut block_at = vec![None; rows.added.len()];
    for (n, block) in new.iter().enumerate() {
        for line in block.lines.clone() {
            block_at[line] = Some(n);
        }
    }
    let mut pairs = Vec::new();
    for (o, block) in old.iter().enumerate() {
        let mut found: Vec<usize> = block
            .lines
            .clone()
            .filter_map(|line| rows.kept[line].and_then(|kept| block_at[kept]))
            .collect();
        found.dedup();
        pairs.extend(found.into_iter().map(|n| (o, n)));
    }
    pairs
}
