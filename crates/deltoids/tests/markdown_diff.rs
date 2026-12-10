//! What `Diff::markdown` reports for a change to a Markdown file: the
//! changed blocks with one unchanged block around them, removed before
//! added, and gaps and heading breadcrumbs between groups.

use deltoids::{BlockChange, BlockContent, Diff, MarkdownItem};

/// The items as text, one per line: `crumb A › B`, `gap N`,
/// `{+|-| } {line} {content}`, or `~ {line} {content} | was {line} {content}`
/// for a modified block, with a block's text joined by `⏎`.
fn report(before: &str, after: &str) -> Vec<String> {
    let diff = Diff::compute(before, after, "doc.md");
    let markdown = diff.markdown().expect("a Markdown file");
    markdown.items.iter().map(item).collect()
}

fn item(item: &MarkdownItem) -> String {
    match item {
        MarkdownItem::Breadcrumb(headings) => format!("crumb {}", headings.join(" › ")),
        MarkdownItem::Gap(hidden) => format!("gap {hidden}"),
        MarkdownItem::Block(block) => {
            let line = block.line;
            let content = content(&block.content);
            match &block.change {
                BlockChange::Added => format!("+ {line} {content}"),
                BlockChange::Removed => format!("- {line} {content}"),
                BlockChange::Context => format!("  {line} {content}"),
                BlockChange::Modified { before, old_line } => {
                    format!(
                        "~ {line} {content} | was {old_line} {}",
                        self::content(before)
                    )
                }
            }
        }
    }
}

fn content(content: &BlockContent) -> String {
    match content {
        BlockContent::Markdown(source) => source.replace('\n', "⏎"),
        BlockContent::Fence {
            language,
            code,
            highlight,
        } => format!(
            "fence {language} {} {}",
            highlight.as_deref().unwrap_or("-"),
            code.replace('\n', "⏎")
        ),
    }
}

#[test]
fn a_changed_word_shows_the_old_paragraph_above_the_new_one() {
    let before = "# Title\n\nOne fine day.\n\nThe end.\n";
    let after = "# Title\n\nOne rainy day.\n\nThe end.\n";
    assert_eq!(
        report(before, after),
        [
            "  1 # Title",
            "~ 3 One rainy day. | was 3 One fine day.",
            "  5 The end.",
        ]
    );
}

#[test]
fn a_line_removed_from_a_paragraph_modifies_it() {
    let before = "First line\nsecond line\nthird line\n";
    let after = "First line\nthird line\n";
    assert_eq!(
        report(before, after),
        ["~ 1 First line⏎third line | was 1 First line⏎second line⏎third line"]
    );
}

#[test]
fn a_line_added_to_a_fence_modifies_it() {
    let before = "```sh\n$ butler help\ninit\nhelp\n```\n";
    let after = "```sh\n$ butler help\ninit\nlog\nhelp\n```\n";
    assert_eq!(
        report(before, after),
        [
            "~ 1 fence sh Bourne Again Shell (bash) $ butler help⏎init⏎log⏎help | was 1 fence sh Bourne Again Shell (bash) $ butler help⏎init⏎help"
        ]
    );
}

#[test]
fn a_fence_that_changes_language_is_removed_and_added() {
    let before = "```sh\nmake\n```\n";
    let after = "```bash\nmake\n```\n";
    assert_eq!(
        report(before, after),
        [
            "- 1 fence sh Bourne Again Shell (bash) make",
            "+ 1 fence bash Bourne Again Shell (bash) make",
        ]
    );
}

#[test]
fn one_changed_bullet_marks_that_item_alone_among_the_hunks_context() {
    let before = "- 1\n- 2\n- 3\n- 4\n- 5\n- 6\n- 7\n- 8\n- 9\n";
    let after = "- 1\n- 2\n- 3\n- 4\n- FIVE\n- 6\n- 7\n- 8\n- 9\n";
    assert_eq!(
        report(before, after),
        [
            "gap 1",
            "  2 - 2",
            "  3 - 3",
            "  4 - 4",
            "~ 5 - FIVE | was 5 - 5",
            "  6 - 6",
            "  7 - 7",
            "  8 - 8",
            "gap 1",
        ]
    );
}

#[test]
fn a_group_after_a_gap_names_the_headings_it_sits_under() {
    let before =
        "# Guide\n\n## Install\n\nFirst.\n\nSecond.\n\nThird.\n\n### From source\n\nRun make.\n";
    let after =
        "# Guide\n\n## Install\n\nFirst.\n\nSecond.\n\nThird.\n\n### From source\n\nRun cargo.\n";
    assert_eq!(
        report(before, after),
        [
            "gap 5",
            "crumb Guide › Install",
            "  11 ### From source",
            "~ 13 Run cargo. | was 13 Run make.",
        ]
    );
}

#[test]
fn a_breadcrumb_is_left_out_when_the_reader_is_still_under_those_headings() {
    let before =
        "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\n## Use\n\nRun it.\n";
    let after =
        "# Guide\n\n## Install\n\nOne!\n\nTwo.\n\nThree.\n\nFour.\n\nFive!\n\n## Use\n\nRun it!\n";
    assert_eq!(
        report(before, after),
        [
            "gap 1",
            "crumb Guide",
            "  3 ## Install",
            "~ 5 One! | was 5 One.",
            "  7 Two.",
            "gap 1",
            "  11 Four.",
            "~ 13 Five! | was 13 Five.",
            "  15 ## Use",
            "~ 17 Run it! | was 17 Run it.",
        ]
    );
}

#[test]
fn a_removed_block_sits_where_it_was() {
    let before = "A.\n\nB.\n\nC.\n";
    let after = "A.\n\nC.\n";
    assert_eq!(report(before, after), ["  1 A.", "- 3 B.", "  3 C."]);
}

#[test]
fn an_added_block_between_two_others() {
    let before = "A.\n\nC.\n";
    let after = "A.\n\nB.\n\nC.\n";
    assert_eq!(report(before, after), ["  1 A.", "+ 3 B.", "  5 C."]);
}

#[test]
fn a_top_level_fence_carries_its_language_and_syntax() {
    let before = "Intro.\n";
    let after = "Intro.\n\n```rust\nlet x = 1;\n```\n\n```mermaid\ngraph TD\n  A --> B\n```\n";
    assert_eq!(
        report(before, after),
        [
            "  1 Intro.",
            "+ 3 fence rust Rust let x = 1;",
            "+ 7 fence mermaid - graph TD⏎  A --> B",
        ]
    );
}

#[test]
fn a_fence_inside_a_list_item_stays_in_the_item() {
    let before = "- item\n";
    let after = "- item\n\n  ```rust\n  let x = 1;\n  ```\n";
    assert_eq!(
        report(before, after),
        ["~ 1 - item⏎⏎  ```rust⏎  let x = 1;⏎  ``` | was 1 - item"]
    );
}

#[test]
fn blank_lines_alone_change_no_block() {
    let before = "A.\n\nB.\n";
    let after = "A.\n\n\nB.\n";
    assert_eq!(report(before, after), ["  1 A.", "  4 B."]);
}

#[test]
fn the_last_item_of_a_list_before_a_blank_line() {
    let before = "- one\n- two\n\nAfter.\n";
    let after = "- one\n- TWO\n\nAfter.\n";
    assert_eq!(
        report(before, after),
        ["  1 - one", "~ 2 - TWO | was 2 - two", "  4 After."]
    );
}

#[test]
fn a_new_file_is_all_added_and_a_deleted_one_all_removed() {
    assert_eq!(report("", "# T\n\nText.\n"), ["+ 1 # T", "+ 3 Text."]);
    assert_eq!(report("# T\n\nText.\n", ""), ["- 1 # T", "- 3 Text."]);
}

#[test]
fn an_unchanged_file_shown_whole_is_all_context() {
    let diff = Diff::whole("# T\n\nText.\n\nMore.\n", "doc.md");
    let items: Vec<String> = diff.markdown().unwrap().items.iter().map(item).collect();
    assert_eq!(items, ["  1 # T", "  3 Text.", "  5 More."]);
}

#[test]
fn other_languages_have_no_markdown() {
    assert!(Diff::compute("a", "b", "a.rs").markdown().is_none());
}

#[test]
fn expanding_a_hunk_shows_its_section_then_the_file_and_shrinking_undoes_it() {
    let before = "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n\n## Use\n\nRun.\n";
    let after = "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree!\n\nFour.\n\n## Use\n\nRun.\n";
    let items =
        |diff: &Diff| -> Vec<String> { diff.markdown().unwrap().items.iter().map(item).collect() };
    let diff = Diff::compute(before, after, "doc.md");
    assert_eq!(
        items(&diff),
        [
            "gap 3",
            "crumb Guide › Install",
            "  7 Two.",
            "~ 9 Three! | was 9 Three.",
            "  11 Four.",
            "gap 2",
        ]
    );
    let section = diff.expand(0).expect("the hunk grows to its section");
    assert_eq!(
        items(&section),
        [
            "gap 1",
            "crumb Guide",
            "  3 ## Install",
            "  5 One.",
            "  7 Two.",
            "~ 9 Three! | was 9 Three.",
            "  11 Four.",
            "gap 2",
        ]
    );
    let file = section.expand(0).expect("then to the file");
    assert_eq!(items(&file).len(), 8);
    assert!(!items(&file).iter().any(|item| item.starts_with("gap")));
    let back = file.shrink(0).expect("x folds one step back");
    assert_eq!(items(&back), items(&section));
}
