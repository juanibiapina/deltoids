use std::sync::Arc;

use ratatui::style::{Color, Modifier, Style};

use deltoids::render_tui::rgb_to_color;
use deltoids::{Diff, LineKind, Theme};

use super::render_block;
use crate::cli::browse::comments::{LineSide, Numbering};
use crate::cli::browse::diff_cursor::DiffRow;
use crate::cli::browse::files::model::FileBody;
use crate::cli::browse::files::test_support::{file_diff, line_text, theme};

fn rows(before: &str, after: &str, width: usize) -> Vec<DiffRow> {
    rows_with(&theme(), before, after, width)
}

fn rows_with(theme: &Theme, before: &str, after: &str, width: usize) -> Vec<DiffRow> {
    let body = FileBody::Diff(Arc::new(Diff::compute(before, after, "README.md")));
    render_block(
        &file_diff("README.md"),
        &body,
        Numbering::PLAIN,
        width,
        theme,
    )
}

fn texts(rows: &[DiffRow]) -> Vec<String> {
    rows.iter()
        .map(|row| line_text(&row.line).trim_end().to_string())
        .collect()
}

fn backgrounds(row: &DiffRow) -> Vec<Option<Color>> {
    row.line.spans.iter().map(|span| span.style.bg).collect()
}

/// The background of the first span on `row` that holds `word`.
fn background(row: &DiffRow, word: &str) -> Option<Color> {
    style_of(row, word).bg
}

/// The style of the first span on `row` that holds `word`.
fn style_of(row: &DiffRow, word: &str) -> Style {
    row.line
        .spans
        .iter()
        .find(|span| span.content.contains(word))
        .expect("a span with the word")
        .style
}

/// The color of the row's gutter bar, if it has one.
fn bar(row: &DiffRow) -> Option<Color> {
    let first = row.line.spans.first()?;
    first
        .content
        .starts_with('\u{258e}')
        .then_some(first.style.fg)?
}

#[test]
fn a_changed_paragraph_renders_red_bars_above_green_wrapped_without_markup() {
    let before = "# Title\n\nThe **quick** fox jumps over the lazy dog.\n";
    let after = "# Title\n\nThe **slow** fox jumps over the lazy dog.\n";
    let rows = rows(before, after, 26);
    assert_eq!(
        texts(&rows),
        [
            "  █\u{e0b0} Title",
            "",
            "▎ The quick fox jumps over",
            "▎ the lazy dog.",
            "▎ The slow fox jumps over",
            "▎ the lazy dog.",
        ]
    );
    let theme = theme();
    let red = Some(rgb_to_color(theme.status_deleted));
    let green = Some(rgb_to_color(theme.status_added));
    assert_eq!(bar(&rows[0]), None);
    assert_eq!(bar(&rows[3]), red);
    assert_eq!(bar(&rows[5]), green);
    for row in [&rows[3], &rows[5]] {
        assert!(
            backgrounds(row).iter().all(Option::is_none),
            "a changed row without changed words keeps the pane's background"
        );
    }
    assert!(rows.iter().all(|row| row.line.width() <= 26));
}

#[test]
fn the_changed_word_of_a_modified_line_is_emphasized() {
    let rows = rows("The quick fox.\n", "The slow fox.\n", 40);
    let theme = theme();
    let emph_removed = Some(rgb_to_color(theme.diff_deleted_emph_bg));
    let emph_added = Some(rgb_to_color(theme.diff_added_emph_bg));
    assert_eq!(background(&rows[0], "quick"), emph_removed);
    assert_eq!(background(&rows[1], "slow"), emph_added);
    assert_eq!(background(&rows[1], "fox"), None);
}

#[test]
fn a_line_added_to_a_fence_marks_that_line_alone() {
    let before = "```sh\n$ butler help\ninit\nhelp\n```\n";
    let after = "```sh\n$ butler help\ninit\nlog\nhelp\n```\n";
    let rows = rows(before, after, 40);
    assert_eq!(
        texts(&rows),
        ["  $ butler help", "  init", "▎ log", "  help"]
    );
    let opens: Vec<_> = rows.iter().filter_map(|row| row.opens.as_ref()).collect();
    assert_eq!(opens.len(), 1, "one block, one way into the diff");
    let kinds: Vec<_> = rows.iter().map(|row| row.kind.clone()).collect();
    assert_eq!(
        kinds,
        [None, None, Some(LineKind::Added), None],
        "the change overview marks the added line"
    );
}

#[test]
fn list_items_sit_together_and_wrap_under_their_text() {
    let before = "- one\n- two\n";
    let after = "- one\n- two, now a much longer item\n";
    assert_eq!(
        texts(&rows(before, after, 20)),
        [
            "  - one",
            "▎ - two",
            "▎ - two, now a much",
            "▎   longer item",
        ]
    );
}

#[test]
fn a_fence_is_highlighted_without_its_fences() {
    let rows = rows(
        "Intro.\n",
        "Intro.\n\n```rust\nfn main() { let x = 1; }\n```\n",
        60,
    );
    let text = texts(&rows);
    assert_eq!(text, ["  Intro.", "", "▎ fn main() { let x = 1; }"]);
    let colors: std::collections::HashSet<_> = rows[2]
        .line
        .spans
        .iter()
        .map(|span| span.style.fg)
        .collect();
    assert!(colors.len() > 3, "highlighted: {:?}", rows[2].line);
}

#[test]
fn every_row_of_an_added_block_has_the_green_bar() {
    let rows = rows(
        "Intro.\n",
        "Intro.\n\n- use `cargo`\n\n  ```sh\n  make\n  ```\n",
        40,
    );
    let green = Some(rgb_to_color(theme().status_added));
    for row in &rows[2..] {
        assert_eq!(bar(row), green, "{:?}", row.line);
    }
}

#[test]
fn a_table_fits_the_width() {
    let after =
        "| name | what it does |\n|---|---|\n| deltoids | reviews code changes in a terminal |\n";
    let rows = rows("Intro.\n", &format!("Intro.\n\n{after}"), 30);
    let text = texts(&rows);
    assert!(text[2].starts_with("▎ ┌"), "{text:#?}");
    assert!(rows.iter().all(|row| row.line.width() <= 30), "{text:#?}");
}

#[test]
fn the_space_between_two_added_blocks_is_added_too() {
    let rows = rows("Intro.\n", "Intro.\n\nOne.\n\nTwo.\n", 40);
    assert_eq!(texts(&rows), ["  Intro.", "", "▎ One.", "▎", "▎ Two."]);
    assert_eq!(bar(&rows[1]), None);
    assert_eq!(bar(&rows[3]), Some(rgb_to_color(theme().status_added)));
    assert_eq!(rows[3].kind, Some(LineKind::Added));
}

#[test]
fn a_new_file_renders_whole_without_marks() {
    let rows = rows("", "# Title\n\nText.\n\n```sh\nmake\n```\n", 40);
    assert_eq!(texts(&rows), ["█\u{e0b0} Title", "", "Text.", "", "make"]);
    assert!(rows.iter().all(|row| bar(row).is_none()));
}

#[test]
fn a_deleted_file_renders_whole_without_marks_and_opens_old_lines() {
    let rows = rows("# Title\n\nText.\n", "", 40);
    assert_eq!(texts(&rows), ["█\u{e0b0} Title", "", "Text."]);
    assert!(rows.iter().all(|row| bar(row).is_none()));
    let sides: Vec<_> = rows
        .iter()
        .filter_map(|row| row.opens.as_ref()?.at.as_ref())
        .map(|at| at.side)
        .collect();
    assert_eq!(sides, [LineSide::Old, LineSide::Old]);
}

#[test]
fn headings_draw_an_icon_per_level_on_a_bar_across_the_row() {
    let before = "# One\n\nIntro.\n\n## Two\n\nText.\n";
    let after = "# One\n\nIntro!\n\n## Two\n\nText.\n";
    let rows = rows(before, after, 30);
    let text = texts(&rows);
    let one = text
        .iter()
        .position(|row| row == "  █\u{e0b0} One")
        .expect("H1");
    let two = text
        .iter()
        .position(|row| row == "  ██\u{e0b0} Two")
        .expect("H2");
    let theme = theme();
    let mut bars = Vec::new();
    for (index, color) in [(one, theme.border), (two, theme.status_partial)] {
        let row = &rows[index];
        assert_eq!(row.line.width(), 30, "{:?}", row.line);
        let backgrounds = backgrounds(row);
        assert_eq!(backgrounds[0], None, "the gutter stays off the bar");
        let bar = backgrounds[1];
        assert!(bar.is_some());
        assert!(
            backgrounds[1..].iter().all(|bg| *bg == bar),
            "{:?}",
            row.line
        );
        assert_ne!(bar, Some(rgb_to_color(color)), "the bar is dim");
        let style = style_of(row, "█");
        assert_eq!(style.fg, Some(rgb_to_color(color)));
        assert!(style.add_modifier.contains(Modifier::BOLD));
        bars.push(bar);
    }
    assert_ne!(bars[0], bars[1], "each level has its own bar");
}

#[test]
fn a_changed_heading_keeps_its_gutter_bar_and_changed_word_emphasis() {
    let rows = rows("# Old title\n", "# New title\n", 30);
    assert_eq!(
        texts(&rows),
        ["▎ █\u{e0b0} Old title", "▎ █\u{e0b0} New title"]
    );
    let theme = theme();
    assert_eq!(bar(&rows[0]), Some(rgb_to_color(theme.status_deleted)));
    assert_eq!(bar(&rows[1]), Some(rgb_to_color(theme.status_added)));
    assert_eq!(
        background(&rows[0], "Old"),
        Some(rgb_to_color(theme.diff_deleted_emph_bg))
    );
    assert_eq!(
        background(&rows[1], "New"),
        Some(rgb_to_color(theme.diff_added_emph_bg))
    );
    let heading_bar = background(&rows[1], "title");
    assert!(heading_bar.is_some());
    assert_ne!(heading_bar, Some(rgb_to_color(theme.diff_added_emph_bg)));
    let padding = rows[1].line.spans.last().expect("padding");
    assert!(padding.content.trim().is_empty());
    assert_eq!(padding.style.bg, heading_bar);
}

#[test]
fn every_row_of_a_wrapped_heading_carries_its_bar() {
    let heading = "# A heading long enough to wrap\n\n";
    let rows = rows(
        &format!("{heading}Intro.\n"),
        &format!("{heading}Intro!\n"),
        16,
    );
    let text = texts(&rows);
    let blank = text.iter().position(String::is_empty).expect("a blank row");
    assert!(blank > 1, "the heading wraps: {text:#?}");
    for row in &rows[..blank] {
        assert_eq!(row.line.width(), 16, "{:?}", row.line);
        assert!(
            backgrounds(row)[1..].iter().all(Option::is_some),
            "{:?}",
            row.line
        );
    }
}

#[test]
fn a_heading_in_a_new_file_fills_the_full_width() {
    let rows = rows("", "# Title\n\nText.\n", 30);
    assert_eq!(rows[0].line.width(), 30);
    assert!(rows[0].line.spans[0].style.bg.is_some());
}

#[test]
fn a_heading_has_no_bar_without_an_opaque_syntax_background() {
    let theme = Theme {
        syntax_theme_name: "ansi".to_string(),
        ..theme()
    };
    let before = "# One\n\nIntro.\n";
    let after = "# One\n\nIntro!\n";
    let rows = rows_with(&theme, before, after, 30);
    assert_eq!(texts(&rows)[0], "  █\u{e0b0} One");
    let style = style_of(&rows[0], "One");
    assert_eq!(style.fg, Some(rgb_to_color(theme.border)));
    assert!(style.add_modifier.contains(Modifier::BOLD));
    assert!(backgrounds(&rows[0]).iter().all(Option::is_none));
    assert_eq!(rows[0].line.width(), 8, "not padded past its text");
}

#[test]
fn inline_code_sits_on_a_chip() {
    let rows = rows("Intro.\n", "Intro.\n\nUse `make` here.\n", 40);
    let row = &rows[2];
    assert_eq!(line_text(&row.line).trim_end(), "▎ Use make here.");
    let accent = Some(rgb_to_color(theme().border_active));
    let code = style_of(row, "make");
    assert_eq!(code.fg, accent);
    assert!(code.bg.is_some());
    assert_ne!(code.bg, accent);
    assert_eq!(background(row, "Use"), None);
}

#[test]
fn a_changed_word_inside_inline_code_keeps_its_emphasis() {
    let rows = rows("Run `cargo test` now.\n", "Run `cargo build` now.\n", 40);
    let theme = theme();
    let removed = Some(rgb_to_color(theme.diff_deleted_emph_bg));
    let added = Some(rgb_to_color(theme.diff_added_emph_bg));
    assert_eq!(background(&rows[0], "test"), removed);
    assert_eq!(background(&rows[1], "build"), added);
    let chip = background(&rows[1], "cargo");
    assert!(chip.is_some());
    assert_ne!(chip, added);
}

#[test]
fn a_wrapped_line_keeps_the_chip_across_a_code_span_s_spaces() {
    let after = "Intro.\n\nWords `a b c` then more words here.\n";
    let rows = rows("Intro.\n", after, 20);
    assert_eq!(
        texts(&rows)[2..],
        ["▎ Words a b c then", "▎ more words here."]
    );
    assert!(style_of(&rows[2], "a b c").bg.is_some());
}

#[test]
fn inline_code_has_no_chip_without_an_opaque_syntax_background() {
    let theme = Theme {
        syntax_theme_name: "ansi".to_string(),
        ..theme()
    };
    let rows = rows_with(&theme, "Intro.\n", "Intro.\n\nUse `make` here.\n", 40);
    let code = style_of(&rows[2], "make");
    assert_eq!(code.fg, Some(rgb_to_color(theme.border_active)));
    assert_eq!(code.bg, None);
}

#[test]
fn a_code_block_nested_in_a_list_item_or_quote_has_no_panel() {
    for item in [
        "- item\n\n      indented code\n",
        "- item\n\n  ```sh\n  make\n  ```\n",
        "> quote\n>\n>     indented code\n",
        "> quote\n>\n> ```sh\n> make\n> ```\n",
    ] {
        let rows = rows("Intro.\n", &format!("Intro.\n\n{item}"), 40);
        let code: Vec<_> = rows
            .iter()
            .filter(|row| {
                let text = line_text(&row.line);
                text.contains("indented code") || text.contains("make")
            })
            .collect();
        assert!(!code.is_empty(), "{:#?}", texts(&rows));
        for row in code {
            assert!(
                backgrounds(row).iter().all(Option::is_none),
                "{:?}",
                row.line
            );
            assert!(row.line.width() < 40, "{:?}", row.line);
        }
    }
}

const TABLE: &str = "| Term | Meaning |\n|---|---|\n| Forge | A host |\n";
const SPACE_ROW: &str = "| Space | A place on a forge that holds repositories |\n";

fn kinds(rows: &[DiffRow]) -> Vec<Option<LineKind>> {
    rows.iter().map(|row| row.kind.clone()).collect()
}

#[test]
fn a_row_added_to_a_table_marks_that_row_alone() {
    let rows = rows(TABLE, &format!("{TABLE}{SPACE_ROW}"), 80);
    assert_eq!(
        texts(&rows),
        [
            "  ┌───────┬────────────────────────────────────────────┐",
            "  │ Term  │ Meaning                                    │",
            "  ├───────┼────────────────────────────────────────────┤",
            "  │ Forge │ A host                                     │",
            "▎ │ Space │ A place on a forge that holds repositories │",
            "  └───────┴────────────────────────────────────────────┘",
        ]
    );
    assert_eq!(
        kinds(&rows),
        [None, None, None, None, Some(LineKind::Added), None]
    );
}

#[test]
fn a_wrapped_row_added_to_a_table_marks_its_lines_alone() {
    let rows = rows(TABLE, &format!("{TABLE}{SPACE_ROW}"), 30);
    let text = texts(&rows);
    assert_eq!(
        text.iter().filter(|row| row.contains('┌')).count(),
        1,
        "{text:#?}"
    );
    let first = text
        .iter()
        .position(|row| row.contains("Space"))
        .expect("the new row");
    let last = text.len() - 1;
    assert!(first + 1 < last, "the new row wraps: {text:#?}");
    for (index, kind) in kinds(&rows).into_iter().enumerate() {
        let expected = (first..last).contains(&index).then_some(LineKind::Added);
        assert_eq!(kind, expected, "row {index}: {text:#?}");
    }
    assert!(rows.iter().all(|row| row.line.width() <= 30), "{text:#?}");
}

#[test]
fn a_changed_table_cell_shows_as_a_red_and_green_row() {
    let after = TABLE.replace("A host", "A code host");
    let rows = rows(TABLE, &after, 80);
    let text = texts(&rows);
    let changed: Vec<_> = kinds(&rows).into_iter().flatten().collect();
    assert_eq!(changed, [LineKind::Removed, LineKind::Added], "{text:#?}");
    let added = rows
        .iter()
        .find(|row| row.kind == Some(LineKind::Added))
        .expect("the new row");
    assert_eq!(
        background(added, "code"),
        Some(rgb_to_color(theme().diff_added_emph_bg))
    );
}

#[test]
fn a_changed_table_header_shows_as_one_modified_row() {
    let rows = rows(TABLE, &TABLE.replace("Meaning", "Definition"), 80);
    let text = texts(&rows);
    let changed: Vec<_> = rows
        .iter()
        .filter_map(|row| Some((row.kind.clone()?, line_text(&row.line))))
        .collect();
    assert_eq!(changed.len(), 2, "{text:#?}");
    assert_eq!(changed[0].0, LineKind::Removed);
    assert!(changed[0].1.contains("Meaning"), "{text:#?}");
    assert_eq!(changed[1].0, LineKind::Added);
    assert!(changed[1].1.contains("Definition"), "{text:#?}");
}

#[test]
fn a_row_added_to_a_nested_table_marks_that_row_alone() {
    let nest = |table: &str, first: &str, rest: &str| -> String {
        let lines: Vec<String> = table.lines().map(|line| format!("{rest}{line}")).collect();
        format!("{first}{}\n", lines.join("\n"))
    };
    let new = format!("{TABLE}{SPACE_ROW}");
    for (before, after) in [
        (
            nest(TABLE, "- item\n\n", "  "),
            nest(&new, "- item\n\n", "  "),
        ),
        (nest(TABLE, "", "> "), nest(&new, "", "> ")),
    ] {
        let rows = rows(&before, &after, 80);
        let text = texts(&rows);
        let marked: Vec<_> = rows
            .iter()
            .filter_map(|row| Some((row.kind.clone()?, line_text(&row.line))))
            .collect();
        assert_eq!(marked.len(), 1, "{text:#?}");
        assert_eq!(marked[0].0, LineKind::Added);
        assert!(marked[0].1.contains("Space"), "{text:#?}");
    }
}

#[test]
fn a_column_added_to_a_table_shows_the_old_table_then_the_new() {
    let after = "| Term | Meaning | X |\n|---|---|---|\n| Forge | A host | y |\n";
    let rows = rows(TABLE, after, 80);
    let text = texts(&rows);
    let kinds = kinds(&rows);
    let removed = kinds
        .iter()
        .take_while(|kind| **kind == Some(LineKind::Removed))
        .count();
    assert!(removed > 0, "{text:#?}");
    assert!(
        kinds[removed..]
            .iter()
            .all(|kind| *kind == Some(LineKind::Added)),
        "{text:#?}"
    );
    assert_eq!(text[0].matches('┬').count(), 1, "{text:#?}");
    assert_eq!(text[removed].matches('┬').count(), 2, "{text:#?}");
}

#[test]
fn gaps_and_breadcrumbs_are_muted_rows() {
    let before = "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree.\n";
    let after = "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree!\n";
    assert_eq!(
        texts(&rows(before, after, 40)),
        [
            "  ⋯ 3 unchanged blocks",
            "  Guide › Install",
            "  Two.",
            "",
            "▎ Three.",
            "▎ Three!",
        ]
    );
}

#[test]
fn a_block_opens_the_diff_at_its_first_line_on_its_side() {
    let rows = rows("A.\n\nB.\n\nC.\n", "A.\n\nC!\n", 40);
    let opens: Vec<_> = rows
        .iter()
        .filter_map(|row| row.opens.as_ref()?.at.as_ref())
        .map(|at| (at.side, at.line))
        .collect();
    assert_eq!(
        opens,
        [(LineSide::New, 1), (LineSide::Old, 3), (LineSide::New, 3)],
        "the unchanged A, the removed B, the modified C"
    );
}

#[cfg(feature = "mermaid")]
#[test]
fn a_mermaid_fence_is_drawn() {
    let before = "```mermaid\ngraph TD\n  A --> B\n```\n";
    let after = "```mermaid\ngraph TD\n  A --> C\n```\n";
    let text = texts(&rows(before, after, 40)).join("\n");
    assert!(!text.contains("graph TD"), "{text}");
    assert!(!text.contains("```"), "{text}");
    let old = text.find("│ B │").expect("the old diagram");
    let new = text.find("│ C │").expect("the new diagram");
    assert!(old < new, "{text}");
    assert!(text.contains('▼'), "{text}");
}

#[cfg(feature = "mermaid")]
#[test]
fn a_diagram_wider_than_the_pane_is_clipped_with_a_note() {
    let after = "```mermaid\nflowchart LR\n  A[Parse the diff] --> B[Split into blocks] --> C[Mark added and removed]\n```\n";
    let rows = rows("", after, 40);
    assert!(rows.iter().all(|row| row.line.width() <= 40));
    let text = texts(&rows).join("\n");
    assert!(text.contains("diagram is"), "{text}");
    assert!(text.contains("columns wide"), "{text}");
}

#[test]
fn a_mermaid_fence_that_cannot_be_drawn_shows_its_source() {
    let after = "```mermaid\ngraph TD\n  A -->\n```\n";
    let text = texts(&rows("", after, 60)).join("\n");
    assert!(text.contains("A -->"), "{text}");
    assert!(text.contains("mermaid: "), "{text}");
}

#[cfg(not(feature = "mermaid"))]
#[test]
fn without_mermaid_support_a_diagram_shows_as_code() {
    let after = "```mermaid\ngraph TD\n  A --> B\n```\n";
    let text = texts(&rows("", after, 60)).join("\n");
    assert!(text.contains("A --> B"), "{text}");
    assert!(
        text.contains("mermaid: this build has no Mermaid support"),
        "{text}"
    );
}
