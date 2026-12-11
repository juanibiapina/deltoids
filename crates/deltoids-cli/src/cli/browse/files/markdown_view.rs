//! One file's change as rendered Markdown: the blocks
//! [`deltoids::Diff::markdown`] picks, each drawn as Markdown (headings,
//! lists, tables, quotes), highlighted code, or a Mermaid diagram, with
//! removed and added rows marked by a red or green bar in a gutter on the
//! left and in the pane's change overview, as in the diff. The render
//! cache draws it in the background (see [`super::render::BlockKind`]).
//!
//! The first row of every block leads to the file's diff at the block's
//! first line.

mod mermaid;
mod tables;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use tui_markdown::{Options, StyleSheet};

use deltoids::parse::FileDiff;
use deltoids::render_tui::{render_code_block, rgb_to_color};
use deltoids::{
    BlockChange, BlockContent, EmphKind, LineEmphasis, LineKind, MarkdownBlock, MarkdownItem,
    Theme, compute_subhunk_emphasis,
};

use std::collections::HashSet;

use crate::cli::browse::comments::{CommentAnchor, LineSide, Numbering, numbered_lines};
use crate::cli::browse::diff_cursor::{DiffRow, LinePlace, Opens};
use crate::cli::browse::text::display_width;
use crate::sidebar::display_path;

use super::model::FileBody;

/// The rendered view of the file `file` whose diff is `body`, `width`
/// columns wide.
pub(super) fn render_block(
    file: &FileDiff,
    body: &FileBody,
    numbering: Numbering,
    width: usize,
    theme: &Theme,
) -> Vec<DiffRow> {
    let mut view = View {
        path: display_path(file).to_string(),
        numbering,
        width: width.max(1),
        theme,
        sheet: Sheet::of(theme),
        rows: Vec::new(),
        plain: false,
        last: None,
        spaced: false,
        in_diff: HashSet::new(),
    };
    let markdown = match body {
        FileBody::Diff(diff) => {
            view.in_diff = diff
                .hunks()
                .iter()
                .flat_map(|hunk| numbered_lines(hunk, numbering))
                .map(|line| (line.side, line.number))
                .collect();
            diff.markdown()
        }
        _ => None,
    };
    match markdown {
        Some(markdown) => {
            view.plain = whole_file(&markdown.items);
            view.items(&markdown.items);
        }
        None => view.note("not a Markdown change"),
    }
    view.rows
}

struct View<'a> {
    path: String,
    numbering: Numbering,
    width: usize,
    theme: &'a Theme,
    sheet: Sheet,
    rows: Vec<DiffRow>,
    /// The whole file is new or gone: draw it without marks or gutter,
    /// since a mark would cover every row.
    plain: bool,
    /// The lines the diff's hunks show: the only lines a comment can be
    /// written against.
    in_diff: HashSet<(LineSide, usize)>,
    /// The mark of the last block row drawn; `None` after a muted row.
    last: Option<Mark>,
    /// A blank row goes before the next block row, marked like it when
    /// the rows on both sides share a mark.
    spaced: bool,
}

impl View<'_> {
    fn items(&mut self, items: &[MarkdownItem]) {
        let mut previous: Option<&MarkdownBlock> = None;
        for item in items {
            previous = match item {
                MarkdownItem::Breadcrumb(headings) => {
                    self.muted_row(&headings.join(" \u{203a} "));
                    previous
                }
                MarkdownItem::Gap(hidden) => {
                    self.gap(*hidden);
                    None
                }
                MarkdownItem::Block(block) => {
                    self.space_before(previous, block);
                    self.block(block);
                    Some(block)
                }
            };
        }
    }

    /// `⋯ N unchanged blocks`, set apart from the blocks above.
    fn gap(&mut self, hidden: usize) {
        self.space();
        let noun = if hidden == 1 { "block" } else { "blocks" };
        self.muted_row(&format!("\u{22ef} {hidden} unchanged {noun}"));
    }

    /// A blank row between two blocks, except between two list items.
    fn space_before(&mut self, previous: Option<&MarkdownBlock>, block: &MarkdownBlock) {
        if previous.is_some_and(|previous| !(is_item(previous) && is_item(block))) {
            self.spaced = true;
        }
    }

    /// `block`'s rows behind the gutter, the first one leading to its line
    /// in the diff. A modified block shows once: its unchanged lines plain,
    /// its changed ones behind a red or green bar with the changed words
    /// emphasized. A modified diagram shows whole, old above new.
    fn block(&mut self, block: &MarkdownBlock) {
        let on = |side, first, last| BlockLines { side, first, last };
        let new = on(self.numbering.new, block.line, block.last_line);
        let old = on(self.numbering.old, block.line, block.last_line);
        match &block.change {
            BlockChange::Modified { before, old_line }
                if is_diagram(before) || is_diagram(&block.content) =>
            {
                let before_lines = on(self.numbering.old, *old_line, *old_line);
                self.whole(before, Mark::Removed, before_lines);
                self.space();
                self.whole(&block.content, Mark::Added, new);
            }
            BlockChange::Modified { before, .. } => {
                let (before, after, fit) = self.lines_alike(before, &block.content);
                let marked = self.compare(before, after);
                self.emit(marked, fit, new);
            }
            BlockChange::Added => self.whole(&block.content, Mark::Added, new),
            BlockChange::Removed => self.whole(&block.content, Mark::Removed, old),
            BlockChange::Context => self.whole(&block.content, Mark::Context, new),
        }
    }

    /// Every line of `content`, all marked `mark`, leading to `lines`.
    fn whole(&mut self, content: &BlockContent, mark: Mark, lines: BlockLines) {
        let (rendered, fit) = self.lines(content);
        let marked = rendered.into_iter().map(|line| (mark, line)).collect();
        self.emit(marked, fit, lines);
    }

    /// `marked` lines fitted to the pane behind their marks. The first row
    /// leads to the block's first line; a comment on any row is written
    /// against its first line the diff shows, and drawn under its last row.
    fn emit(&mut self, marked: Vec<(Mark, Line<'static>)>, fit: Fit, lines: BlockLines) {
        let room = self.room();
        let rows: Vec<(Mark, Line<'static>)> = marked
            .into_iter()
            .flat_map(|(mark, logical)| {
                let rows = fit.apply(logical, room);
                rows.into_iter().map(move |row| (mark, row))
            })
            .collect();
        let at = |line| CommentAnchor {
            path: self.path.clone(),
            side: lines.side,
            line,
        };
        let opens = at(lines.first);
        let in_diff = (lines.first..=lines.last.max(lines.first))
            .find(|line| self.in_diff.contains(&(lines.side, *line)))
            .unwrap_or(lines.first);
        let anchor = at(in_diff);
        let last = rows.len().saturating_sub(1);
        for (index, (mark, row)) in rows.into_iter().enumerate() {
            self.spacer(mark);
            self.last = Some(mark);
            let (row, kind) = self.paint(row, mark);
            let base = if index == 0 {
                let place = LinePlace::summary(&self.path, self.rows.len() + 1);
                let opens = Opens {
                    path: self.path.clone(),
                    at: Some(opens.clone()),
                };
                DiffRow::summary(row, place, opens)
            } else {
                DiffRow::plain(row)
            };
            self.rows.push(DiffRow {
                kind,
                anchor: Some(anchor.clone()),
                ends_line: index == last,
                ..base
            });
        }
    }

    /// The blank row a block waits for, before a row marked `next`: marked
    /// like the rows around it when they share a mark, so a run of added or
    /// removed blocks reads as one.
    fn spacer(&mut self, next: Mark) {
        if !std::mem::take(&mut self.spaced) {
            return;
        }
        let shared = if self.last == Some(next) {
            next
        } else {
            Mark::Context
        };
        let (blank, kind) = self.paint(Line::default(), shared);
        self.rows.push(DiffRow {
            kind,
            ..DiffRow::plain(blank)
        });
    }

    /// `content` rendered, one line per rendered line before wrapping, and
    /// how its lines fit the pane.
    fn lines(&self, content: &BlockContent) -> (Vec<Line<'static>>, Fit) {
        let room = self.room();
        match content {
            BlockContent::Markdown(source) => (trim_blank(self.markdown(source)), Fit::Words),
            BlockContent::Fence { language, code, .. } if language == "mermaid" => {
                self.mermaid(code, room)
            }
            BlockContent::Fence {
                code, highlight, ..
            } => (self.code(code, highlight.as_deref()), Fit::Chars),
        }
    }

    /// `before` and `after` rendered as by [`Self::lines`], their tables
    /// with the same column widths, so unchanged rows render alike.
    fn lines_alike(
        &self,
        before: &BlockContent,
        after: &BlockContent,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>, Fit) {
        if let (BlockContent::Markdown(before), BlockContent::Markdown(after)) = (before, after)
            && let Some(old) = self.padded(before, after)
            && let Some(new) = self.padded(after, before)
        {
            return (old, new, Fit::Words);
        }
        let (before, _) = self.lines(before);
        let (after, fit) = self.lines(after);
        (before, after, fit)
    }

    /// `source` rendered with `other`'s table rows sizing its tables'
    /// columns, when its tables pair with `other`'s.
    fn padded(&self, source: &str, other: &str) -> Option<Vec<Line<'static>>> {
        tables::render_padded(source, other, |padded| self.markdown(padded)).map(trim_blank)
    }

    fn markdown(&self, source: &str) -> Vec<Line<'static>> {
        let room = self.room();
        let options =
            Options::new(self.sheet.clone()).table_width(room.min(u16::MAX as usize) as u16);
        let text = tui_markdown::from_str_with_options(source, &options);
        text.lines
            .into_iter()
            .map(|line| self.sheet.without_code_panel(owned(line)))
            .collect()
    }

    fn code(&self, code: &str, highlight: Option<&str>) -> Vec<Line<'static>> {
        render_code_block(code, highlight, self.theme)
            .into_iter()
            .map(Line::from)
            .collect()
    }

    /// A diagram clipped to `room`, with a note when it is wider; the
    /// source as code with the reason when it cannot be drawn.
    fn mermaid(&self, source: &str, room: usize) -> (Vec<Line<'static>>, Fit) {
        match mermaid::diagram(source, room) {
            Ok(diagram) => {
                let mut lines: Vec<Line<'static>> = diagram
                    .rows
                    .iter()
                    .map(|row| Line::from(clip(row, room)))
                    .collect();
                if diagram.width > room {
                    let note = format!("diagram is {} columns wide", diagram.width);
                    lines.push(Line::from(Span::styled(note, self.muted())));
                }
                (lines, Fit::Clipped)
            }
            Err(reason) => {
                let mut lines = self.code(source, None);
                let note = format!("mermaid: {reason}");
                lines.push(Line::from(Span::styled(note, self.muted())));
                (lines, Fit::Chars)
            }
        }
    }

    /// The new version's lines, with the old version's changed lines
    /// before the new ones they turned into, changed words emphasized.
    fn compare(
        &self,
        before: Vec<Line<'static>>,
        after: Vec<Line<'static>>,
    ) -> Vec<(Mark, Line<'static>)> {
        let old_text: Vec<String> = before.iter().map(plain).collect();
        let new_text: Vec<String> = after.iter().map(plain).collect();
        let mut marked = Vec::new();
        let mut gone = Vec::new();
        let mut came = Vec::new();
        for step in line_diff(&old_text, &new_text) {
            match step {
                Step::Gone(index) => gone.push(index),
                Step::New(index) => came.push(index),
                Step::Same(index) => {
                    self.changed_run(&mut marked, (&before, &gone), (&after, &came));
                    gone.clear();
                    came.clear();
                    marked.push((Mark::Context, after[index].clone()));
                }
            }
        }
        self.changed_run(&mut marked, (&before, &gone), (&after, &came));
        marked
    }

    /// One run of changed lines: the `gone` lines of `before`, then the
    /// `came` lines of `after`, with paired lines' changed words
    /// emphasized.
    fn changed_run(
        &self,
        marked: &mut Vec<(Mark, Line<'static>)>,
        (before, gone): (&[Line<'static>], &[usize]),
        (after, came): (&[Line<'static>], &[usize]),
    ) {
        let minus: Vec<String> = gone.iter().map(|index| plain(&before[*index])).collect();
        let plus: Vec<String> = came.iter().map(|index| plain(&after[*index])).collect();
        let minus: Vec<&str> = minus.iter().map(String::as_str).collect();
        let plus: Vec<&str> = plus.iter().map(String::as_str).collect();
        let (minus_emphasis, plus_emphasis) = compute_subhunk_emphasis(&minus, &plus);
        let deleted = rgb_to_color(self.theme.diff_deleted_emph_bg);
        let added = rgb_to_color(self.theme.diff_added_emph_bg);
        for (index, emphasis) in gone.iter().zip(&minus_emphasis) {
            let line = emphasize(before[*index].clone(), emphasis, deleted);
            marked.push((Mark::Removed, line));
        }
        for (index, emphasis) in came.iter().zip(&plus_emphasis) {
            let line = emphasize(after[*index].clone(), emphasis, added);
            marked.push((Mark::Added, line));
        }
    }

    /// The columns left for content after the gutter.
    fn room(&self) -> usize {
        self.width.saturating_sub(self.gutter_width()).max(1)
    }

    fn gutter_width(&self) -> usize {
        if self.plain { 0 } else { GUTTER_WIDTH }
    }

    /// `line` behind the gutter that shows `mark`, and the kind the
    /// change overview marks it with.
    fn paint(&self, line: Line<'static>, mark: Mark) -> (Line<'static>, Option<LineKind>) {
        let mark = if self.plain { Mark::Context } else { mark };
        let (bar, kind) = match mark {
            Mark::Added => (Some(self.theme.status_added), Some(LineKind::Added)),
            Mark::Removed => (Some(self.theme.status_deleted), Some(LineKind::Removed)),
            Mark::Context => (None, None),
        };
        (self.behind_gutter(line, bar.map(rgb_to_color)), kind)
    }

    /// `line` after the gutter, with a bar in `bar`'s color when it has
    /// one. The line's own style goes onto its spans, so it stays off the
    /// gutter, and a line with a background fills the row.
    fn behind_gutter(&self, line: Line<'static>, bar: Option<Color>) -> Line<'static> {
        let mut spans = Vec::with_capacity(line.spans.len() + 2);
        if !self.plain {
            spans.push(match bar {
                Some(color) => Span::styled(GUTTER_BAR, Style::new().fg(color)),
                None => Span::raw(" ".repeat(GUTTER_WIDTH)),
            });
        }
        let base = line.style;
        let used: usize = line
            .spans
            .iter()
            .map(|span| display_width(&span.content))
            .sum();
        spans.extend(
            line.spans
                .into_iter()
                .map(|span| Span::styled(span.content, base.patch(span.style))),
        );
        if let Some(background) = base.bg {
            let fill = self.room().saturating_sub(used);
            if fill > 0 {
                spans.push(Span::styled(" ".repeat(fill), Style::new().bg(background)));
            }
        }
        Line::from(spans)
    }

    fn muted(&self) -> Style {
        Style::default().fg(rgb_to_color(self.theme.muted))
    }

    fn muted_row(&mut self, text: &str) {
        let text = clip(text, self.room());
        let line = Line::from(Span::styled(text, self.muted()));
        let line = self.behind_gutter(line, None);
        self.rows.push(DiffRow::plain(line));
        self.last = None;
    }

    fn note(&mut self, text: &str) {
        self.muted_row(text);
    }

    fn space(&mut self) {
        if !self.rows.is_empty() {
            self.rows.push(DiffRow::plain(Line::default()));
        }
    }
}

/// The bar that marks a changed row, and the columns the gutter takes.
const GUTTER_BAR: &str = "\u{258e} ";
const GUTTER_WIDTH: usize = 2;

/// A block's lines on one side of the diff, 1-based and inclusive.
#[derive(Debug, Clone, Copy)]
struct BlockLines {
    side: LineSide,
    first: usize,
    last: usize,
}

/// How a row reads next to the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Context,
    Added,
    Removed,
}

/// How a rendered line goes onto rows narrower than it.
#[derive(Debug, Clone, Copy)]
enum Fit {
    /// Prose: wrap between words, under its list marker.
    Words,
    /// Code: split anywhere, keeping every space.
    Chars,
    /// A diagram, already clipped to the pane.
    Clipped,
}

impl Fit {
    fn apply(self, line: Line<'static>, room: usize) -> Vec<Line<'static>> {
        match self {
            Fit::Words => wrap(line, room),
            Fit::Chars => hard_wrap(line.spans, room),
            Fit::Clipped => vec![line],
        }
    }
}

/// Every item is a block, and every block was added, or every block
/// removed: the file is new or deleted.
fn whole_file(items: &[MarkdownItem]) -> bool {
    let change = |item: &MarkdownItem| match item {
        MarkdownItem::Block(block) => Some(block.change.clone()),
        MarkdownItem::Breadcrumb(_) | MarkdownItem::Gap(_) => None,
    };
    let changes: Option<Vec<BlockChange>> = items.iter().map(change).collect();
    changes.is_some_and(|changes| {
        !changes.is_empty()
            && (changes.iter().all(|change| *change == BlockChange::Added)
                || changes.iter().all(|change| *change == BlockChange::Removed))
    })
}

fn is_diagram(content: &BlockContent) -> bool {
    matches!(content, BlockContent::Fence { language, .. } if language == "mermaid")
}

fn plain(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

/// One step through two versions of a block's lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The new version's line, unchanged.
    Same(usize),
    /// The old version's line, gone.
    Gone(usize),
    /// The new version's line, new.
    New(usize),
}

/// The fewest lines gone and new that turn `old` into `new`. Blocks too
/// big to compare in a moment are all gone, then all new.
fn line_diff(old: &[String], new: &[String]) -> Vec<Step> {
    if old.len().saturating_mul(new.len()) > 1_000_000 {
        let gone = (0..old.len()).map(Step::Gone);
        return gone.chain((0..new.len()).map(Step::New)).collect();
    }
    let mut common = vec![vec![0u32; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i][j] = if old[i] == new[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut steps = Vec::new();
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            steps.push(Step::Same(j));
            (i, j) = (i + 1, j + 1);
        } else if i < old.len() && (j == new.len() || common[i + 1][j] >= common[i][j + 1]) {
            steps.push(Step::Gone(i));
            i += 1;
        } else {
            steps.push(Step::New(j));
            j += 1;
        }
    }
    steps
}

/// `line` with the changed words `emphasis` names on `background`.
fn emphasize(line: Line<'static>, emphasis: &LineEmphasis, background: Color) -> Line<'static> {
    let LineEmphasis::Paired(sections) = emphasis else {
        return line;
    };
    let mut changed = sections.iter().flat_map(|section| {
        let emph = matches!(section.kind, EmphKind::Emph);
        section.text.chars().map(move |_| emph)
    });
    let mut row = Row::default();
    for span in &line.spans {
        for ch in span.content.chars() {
            let style = if changed.next().unwrap_or(false) {
                span.style.bg(background)
            } else {
                span.style
            };
            row.push(ch, style);
        }
    }
    Line::from(row.spans).style(line.style)
}

/// Whether `block` is a list item, which sits right under the item
/// before it.
fn is_item(block: &MarkdownBlock) -> bool {
    match &block.content {
        BlockContent::Markdown(source) => {
            let marker = list_marker(source);
            marker > 0 && !source.starts_with('>')
        }
        BlockContent::Fence { .. } => false,
    }
}

/// The theme's colors for Markdown. Owns them: a style sheet lives as
/// long as the renderer wants.
#[derive(Clone)]
struct Sheet {
    accent: Color,
    muted: Color,
    border: Color,
    headings: [Style; 6],
    code: Style,
}

impl Sheet {
    fn of(theme: &Theme) -> Self {
        let background = syntax_background(theme);
        let headings = [
            theme.border,
            theme.status_partial,
            theme.status_added,
            theme.status_copied,
            theme.status_typechange,
            theme.border_active,
        ]
        .map(|color| {
            let style = Style::new()
                .fg(rgb_to_color(color))
                .add_modifier(Modifier::BOLD);
            tinted(style, color, background, HEADING_TINT)
        });
        let accent = rgb_to_color(theme.border_active);
        let code = tinted(Style::new().fg(accent), theme.muted, background, CODE_TINT);
        Self {
            accent,
            muted: rgb_to_color(theme.muted),
            border: rgb_to_color(theme.border),
            headings,
            code,
        }
    }

    /// `line` without the chip's background when it is a line of a code
    /// block, which takes the inline code style as its line style: the
    /// chip is for inline code, and a code block has no panel.
    fn without_code_panel(&self, mut line: Line<'static>) -> Line<'static> {
        if self.code.bg.is_some() && line.style == self.code {
            line.style.bg = None;
        }
        line
    }
}

/// A heading's icon per level, as Juan's render-markdown.nvim draws it:
/// a block per level ending in a Powerline arrow (U+E0B0, from a Nerd
/// Font), which points into the heading's bar.
const HEADING_ICONS: [&str; 6] = [
    "█\u{e0b0}",
    "██\u{e0b0}",
    "███\u{e0b0}",
    "████\u{e0b0}",
    "█████\u{e0b0}",
    "██████\u{e0b0}",
];

/// How much of a heading's color tints its bar.
const HEADING_TINT: f32 = 0.2;

/// How much of the muted color tints the chip behind inline code.
const CODE_TINT: f32 = 0.4;

/// `style` on `amount` of `color` blended into the syntax theme's
/// background, or as it is when that background is not a color.
fn tinted(
    style: Style,
    color: (u8, u8, u8),
    background: Option<(u8, u8, u8)>,
    amount: f32,
) -> Style {
    match background {
        Some(base) => style.bg(rgb_to_color(blend(color, base, amount))),
        None => style,
    }
}

fn heading_index(level: u8) -> usize {
    usize::from(level.clamp(1, 6)) - 1
}

/// The syntax theme's background, when it is a color: the `ansi` and
/// `base16` themes leave it to the terminal.
fn syntax_background(theme: &Theme) -> Option<(u8, u8, u8)> {
    let color = deltoids::theme_by_name(Some(&theme.syntax_theme_name))
        .settings
        .background?;
    (color.a == 0xff).then_some((color.r, color.g, color.b))
}

/// `amount` of `color` mixed into `base`.
fn blend(color: (u8, u8, u8), base: (u8, u8, u8), amount: f32) -> (u8, u8, u8) {
    let mix = |over: u8, under: u8| {
        (amount * f32::from(over) + (1.0 - amount) * f32::from(under)).round() as u8
    };
    (
        mix(color.0, base.0),
        mix(color.1, base.1),
        mix(color.2, base.2),
    )
}

impl StyleSheet for Sheet {
    fn heading(&self, level: u8) -> Style {
        self.headings[heading_index(level)]
    }

    fn heading_marker(&self, level: u8) -> &str {
        HEADING_ICONS[heading_index(level)]
    }

    fn code_block_fence(&self) -> &str {
        ""
    }

    fn code(&self) -> Style {
        self.code
    }

    fn link(&self) -> Style {
        Style::new()
            .fg(self.accent)
            .add_modifier(Modifier::UNDERLINED)
    }

    fn blockquote(&self) -> Style {
        Style::new().fg(self.muted).add_modifier(Modifier::ITALIC)
    }

    fn metadata_block(&self) -> Style {
        Style::new().fg(self.muted)
    }

    fn table_header(&self) -> Style {
        Style::new().fg(self.accent).add_modifier(Modifier::BOLD)
    }

    fn table_border(&self) -> Style {
        Style::new().fg(self.border)
    }

    fn list_marker(&self) -> Style {
        Style::new().fg(self.accent)
    }
}

fn owned(line: Line<'_>) -> Line<'static> {
    Line {
        spans: line
            .spans
            .into_iter()
            .map(|span| Span::styled(span.content.into_owned(), span.style))
            .collect(),
        style: line.style,
        alignment: line.alignment,
    }
}

fn trim_blank(mut lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    let blank = |line: &Line<'_>| line.spans.iter().all(|span| span.content.trim().is_empty());
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    let leading = lines.iter().take_while(|line| blank(line)).count();
    lines.split_off(leading)
}

/// How many bytes of `text` are list markers, quote bars and leading
/// spaces: what continuation rows indent under.
fn list_marker(text: &str) -> usize {
    let mut at = 0;
    loop {
        let spaces = text[at..].bytes().take_while(|byte| *byte == b' ').count();
        let rest = &text[at + spaces..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let marker = ["- ", "* ", "+ ", "> ", "[ ] ", "[x] ", "[X] "]
            .iter()
            .find(|marker| rest.starts_with(**marker))
            .map(|marker| marker.len())
            .or_else(|| {
                let after = &rest[digits..];
                (digits > 0 && (after.starts_with(". ") || after.starts_with(") ")))
                    .then_some(digits + 2)
            });
        match marker {
            Some(length) => at += spaces + length,
            None => return if at == 0 { 0 } else { at + spaces },
        }
    }
}

/// `line` word-wrapped to `width`, continuation rows indented under its
/// list marker or quote bar. A line that fits stays as it is.
fn wrap(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if line.width() <= width {
        return vec![line];
    }
    let style = line.style;
    let chars: Vec<(char, Style)> = line
        .spans
        .iter()
        .flat_map(|span| span.content.chars().map(move |ch| (ch, span.style)))
        .collect();
    let text: String = chars.iter().map(|(ch, _)| ch).collect();
    let prefix = text[..list_marker(&text)].chars().count();
    let indent = display_width(&text.chars().take(prefix).collect::<String>()).min(width / 2);
    let room = width - indent;
    let mut rows = vec![Row::default()];
    for (ch, style) in &chars[..prefix] {
        rows[0].push(*ch, *style);
    }
    for (space, word) in words(&chars[prefix..]) {
        let size: usize = word.iter().map(|(ch, _)| char_width(*ch)).sum();
        let filled = rows
            .last()
            .map_or(0, |row| row.width.saturating_sub(indent));
        if filled > 0 && filled + 1 + size > room {
            rows.push(Row::indented(indent));
        } else if filled > 0 {
            rows.last_mut().expect("a row").push(' ', space);
        }
        for (ch, style) in word {
            if rows
                .last()
                .is_some_and(|row| row.width + char_width(*ch) > width)
            {
                rows.push(Row::indented(indent));
            }
            rows.last_mut().expect("a row").push(*ch, *style);
        }
    }
    rows.into_iter()
        .map(|row| Line::from(row.spans).style(style))
        .collect()
}

/// Runs of non-space characters, each with the style of the first space
/// before it: the space that joins it to the word before keeps that style.
fn words(chars: &[(char, Style)]) -> Vec<(Style, &[(char, Style)])> {
    let mut words = Vec::new();
    let mut space = Style::default();
    let mut at = 0;
    while at < chars.len() {
        let gap = chars[at..]
            .iter()
            .take_while(|(ch, _)| ch.is_whitespace())
            .count();
        if gap > 0 {
            space = chars[at].1;
        }
        at += gap;
        let size = chars[at..]
            .iter()
            .take_while(|(ch, _)| !ch.is_whitespace())
            .count();
        if size > 0 {
            words.push((space, &chars[at..at + size]));
        }
        at += size;
    }
    words
}

/// Code split into rows of at most `width` columns, keeping every space.
fn hard_wrap(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let mut rows = vec![Row::default()];
    for span in &spans {
        for ch in span.content.chars() {
            if rows
                .last()
                .is_some_and(|row| row.width + char_width(ch) > width)
            {
                rows.push(Row::default());
            }
            rows.last_mut().expect("a row").push(ch, span.style);
        }
    }
    rows.into_iter().map(|row| Line::from(row.spans)).collect()
}

fn clip(text: &str, width: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|ch| {
            used += char_width(*ch);
            used <= width
        })
        .collect()
}

fn char_width(ch: char) -> usize {
    display_width(ch.encode_utf8(&mut [0; 4]))
}

/// A row being filled, span by span.
#[derive(Default)]
struct Row {
    spans: Vec<Span<'static>>,
    width: usize,
}

impl Row {
    fn indented(indent: usize) -> Self {
        let mut row = Row::default();
        if indent > 0 {
            row.spans.push(Span::raw(" ".repeat(indent)));
            row.width = indent;
        }
        row
    }

    fn push(&mut self, ch: char, style: Style) {
        self.width += char_width(ch);
        match self.spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(ch),
            _ => self.spans.push(Span::styled(ch.to_string(), style)),
        }
    }
}

#[cfg(test)]
mod tests;
