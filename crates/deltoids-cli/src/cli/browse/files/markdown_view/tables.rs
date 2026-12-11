//! Shared column widths for the tables of a modified block's two
//! versions. Each version's tables get a sentinel row and the other
//! version's rows appended, so the renderer sizes their columns over the
//! cells of both; the rows after the sentinel are removed again once
//! rendered. Unchanged rows then render alike on both sides and the line
//! diff marks only the rows that changed.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use ratatui::text::Line;

/// The only content of the sentinel row's cells: one column wide, so it
/// never widens a column, and not expected in a Markdown file.
const SENTINEL: char = '\u{E000}';

/// A Markdown block's source with a sentinel row and the other
/// version's table rows appended to each of its tables, so both
/// versions' tables share column widths.
pub(super) struct Padded {
    pub(super) source: String,
    /// How many tables got a sentinel row.
    tables: usize,
}

/// `source` padded with `other`'s table rows, or `None` when no table
/// pairs with one of `other`'s, or the padded source does not parse as
/// the same tables with the rows appended. Tables pair in order when both
/// versions have as many, and pad when they have as many columns.
pub(super) fn padded(source: &str, other: &str) -> Option<Padded> {
    let mine = tables(source);
    if mine.is_empty() {
        return None;
    }
    let theirs = tables(other);
    if mine.len() != theirs.len() {
        return None;
    }
    let mut padded = source.to_string();
    let mut expected: Vec<usize> = mine.iter().map(|table| table.rows.len()).collect();
    let mut count = 0;
    for ((table, their), rows) in mine.iter().zip(&theirs).zip(&mut expected).rev() {
        if table.columns != their.columns {
            continue;
        }
        let sentinel = format!("|{}", format!(" {SENTINEL} |").repeat(table.columns));
        let appended: String = std::iter::once(sentinel.as_str())
            .chain(their.rows.iter().map(String::as_str))
            .map(|row| format!("\n{}{row}", table.prefix))
            .collect();
        padded.insert_str(table.end, &appended);
        *rows += 1 + their.rows.len();
        count += 1;
    }
    let parsed: Vec<usize> = tables(&padded)
        .iter()
        .map(|table| table.rows.len())
        .collect();
    (count > 0 && parsed == expected).then_some(Padded {
        source: padded,
        tables: count,
    })
}

impl Padded {
    /// `lines`, rendered from `self.source`, without each table's
    /// sentinel line and the lines after it up to its bottom border;
    /// `None` when the sentinel lines do not match.
    pub(super) fn trim(&self, lines: Vec<Line<'static>>) -> Option<Vec<Line<'static>>> {
        let mut kept = Vec::with_capacity(lines.len());
        let mut sentinels = 0;
        let mut dropping = false;
        for line in lines {
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let sentinel = text.contains(SENTINEL);
            if sentinel && dropping {
                return None;
            }
            if sentinel {
                sentinels += 1;
                dropping = true;
            } else if !dropping || is_bottom_border(&text) {
                dropping = false;
                kept.push(line);
            }
        }
        (sentinels == self.tables && !dropping).then_some(kept)
    }
}

/// `└`, then `─` and `┴`, then `┘`, from the first `└` to the end.
fn is_bottom_border(text: &str) -> bool {
    let Some(start) = text.find('└') else {
        return false;
    };
    let border = text[start..].trim_end();
    let inner = border
        .strip_prefix('└')
        .and_then(|rest| rest.strip_suffix('┘'));
    inner.is_some_and(|inner| inner.chars().all(|ch| ch == '─' || ch == '┴'))
}

/// One table in a block's source.
struct Table {
    columns: usize,
    /// The header and body rows' source, without line prefixes.
    rows: Vec<String>,
    /// Where the last row ends.
    end: usize,
    /// The spaces, tabs and `>` that start the last row's line.
    prefix: String,
}

fn tables(source: &str) -> Vec<Table> {
    let mut tables: Vec<Table> = Vec::new();
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(alignments)) => tables.push(Table {
                columns: alignments.len(),
                rows: Vec::new(),
                end: range.start,
                prefix: String::new(),
            }),
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                if let Some(table) = tables.last_mut() {
                    let row = source[range.clone()].trim_end_matches(['\r', '\n']);
                    table.rows.push(row.to_string());
                    table.end = range.start + row.len();
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(table) = tables.last_mut() {
                    let line = source[..table.end].rfind('\n').map_or(0, |at| at + 1);
                    table.prefix = source[line..table.end]
                        .chars()
                        .take_while(|ch| matches!(ch, ' ' | '\t' | '>'))
                        .collect();
                }
            }
            _ => {}
        }
    }
    tables
}

/// The parser options tui-markdown renders with (`renderer/mod.rs` in
/// tui-markdown 0.3.13), so tables are found where it draws them.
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
