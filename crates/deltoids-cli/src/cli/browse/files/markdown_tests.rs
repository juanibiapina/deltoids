//! The rendered Markdown view (`m`) through keys and the drawn screen.

use crossterm::event::KeyCode;

use super::model::ResolvedFile;
use super::test_support::*;
use super::*;
use crate::cli::browse::test_screen::{self, PANE_HEIGHT};

fn files() -> Vec<ResolvedFile> {
    let file = |path: &str, before: &str, after: &str| ResolvedFile {
        file: file_diff(path),
        before: before.to_string(),
        after: after.to_string(),
    };
    vec![
        file(
            "README.md",
            "# Deltoids\n\nA **fast** pager.\n",
            "# Deltoids\n\nA **careful** pager.\n",
        ),
        file(
            "docs/guide.md",
            "## Keys\n\nPress q.\n",
            "## Keys\n\nPress m.\n",
        ),
        file("src/main.rs", "fn main() {}\n", "fn main() { run(); }\n"),
    ]
}

fn on_file(path: &str) -> FilesMode {
    let mut state = make_state(&files());
    select(&mut state, path);
    state
}

fn select(state: &mut FilesMode, path: &str) {
    let index = state.model.index_of(path).expect("a file");
    state.sidebar.select_file_index(index, 20);
    state.snap_diff_to_selected_file();
}

fn pane(state: &mut FilesMode) -> String {
    test_screen::right_text(state)
}

fn press(state: &mut FilesMode, key: KeyCode) {
    Mode::handle_key(state, key, PANE_HEIGHT);
}

#[test]
fn a_markdown_file_shows_rendered_and_m_switches_to_its_diff_and_back() {
    let mut state = on_file("README.md");
    let text = pane(&mut state);
    assert!(text.contains("README.md · rendered"), "{text}");
    assert!(text.contains("A careful pager."), "{text}");
    assert!(text.contains("A fast pager."), "{text}");
    assert!(!text.contains("**"), "no markup: {text}");

    press(&mut state, KeyCode::Char('m'));
    assert!(pane(&mut state).contains("**careful**"));

    press(&mut state, KeyCode::Char('m'));
    assert!(pane(&mut state).contains("README.md · rendered"));
}

#[test]
fn m_on_another_file_keeps_its_diff() {
    let mut state = on_file("src/main.rs");
    press(&mut state, KeyCode::Char('m'));
    assert_eq!(state.status.as_deref(), Some("not a Markdown file"));
    assert!(pane(&mut state).contains("run();"));
}

#[test]
fn the_choice_follows_the_selection_between_markdown_files() {
    let mut state = on_file("README.md");
    select(&mut state, "docs/guide.md");
    let text = pane(&mut state);
    assert!(text.contains("docs/guide.md · rendered"), "{text}");
    assert!(!text.contains("## Keys"), "{text}");

    select(&mut state, "src/main.rs");
    assert!(pane(&mut state).contains("run();"));

    press(&mut state, KeyCode::Char('m'));
    select(&mut state, "README.md");
    assert!(pane(&mut state).contains("README.md · rendered"));
    press(&mut state, KeyCode::Char('m'));
    select(&mut state, "docs/guide.md");
    assert!(pane(&mut state).contains("## Keys"), "diffs until m again");
}

#[test]
fn a_comment_on_a_rendered_block_shows_under_it_and_copies() {
    let mut state = on_file("README.md");
    pane(&mut state);
    state.focus = Focus::Diff;
    press(&mut state, KeyCode::Char('j'));
    press(&mut state, KeyCode::Char('c'));
    assert!(matches!(state.input, InputState::Commenting { .. }));
    for ch in "say why".chars() {
        press(&mut state, KeyCode::Char(ch));
    }
    press(&mut state, KeyCode::Enter);
    let text = pane(&mut state);
    let note = text.find("say why").expect("the comment shows");
    assert!(text.find("A careful pager.").unwrap() < note, "{text}");
    match Mode::handle_key(&mut state, KeyCode::Char('y'), PANE_HEIGHT) {
        AppCommand::CopyToClipboard(copied) => assert!(copied.contains("say why"), "{copied}"),
        other => panic!("expected a copy, got {other:?}"),
    }
}

#[test]
fn enter_on_a_block_opens_the_diff() {
    let mut state = on_file("README.md");
    pane(&mut state);
    state.focus = Focus::Diff;
    press(&mut state, KeyCode::Enter);
    let text = pane(&mut state);
    assert!(!text.contains("· rendered"), "{text}");
    assert!(text.contains("**careful**"), "{text}");
}

const GUIDE_BEFORE: &str =
    "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree.\n\nFour.\n\n## Use\n\nRun.\n";
const GUIDE_AFTER: &str =
    "# Guide\n\n## Install\n\nOne.\n\nTwo.\n\nThree!\n\nFour.\n\n## Use\n\nRun.\n";

fn on_guide() -> FilesMode {
    let mut state = make_state(&[ResolvedFile {
        file: file_diff("guide.md"),
        before: GUIDE_BEFORE.to_string(),
        after: GUIDE_AFTER.to_string(),
    }]);
    select(&mut state, "guide.md");
    state
}

#[test]
fn z_and_x_on_a_rendered_block_grow_and_fold_its_hunk() {
    let mut state = on_guide();
    let text = pane(&mut state);
    assert!(!text.contains("One."), "{text}");
    state.focus = Focus::Diff;
    press(&mut state, KeyCode::Char('j'));

    press(&mut state, KeyCode::Char('z'));
    let text = pane(&mut state);
    assert!(text.contains("One."), "the section shows: {text}");
    assert!(!text.contains("Run."), "{text}");

    press(&mut state, KeyCode::Char('z'));
    assert!(pane(&mut state).contains("Run."), "then the file");

    press(&mut state, KeyCode::Char('x'));
    press(&mut state, KeyCode::Char('x'));
    assert!(!pane(&mut state).contains("One."), "folded back");
}

#[test]
fn z_on_the_selection_grows_the_rendered_view_too() {
    let mut state = on_guide();
    assert_eq!(state.focus, Focus::Sidebar);
    press(&mut state, KeyCode::Char('z'));
    let text = pane(&mut state);
    assert!(text.contains("One."), "{text}");
}

#[test]
fn a_comment_on_a_long_block_anchors_to_its_first_line_in_the_diff() {
    let fence = |extra: &str| {
        format!("# Help\n\n```sh\n$ help\none\ntwo\nthree\nfour\nfive\n{extra}six\n```\n")
    };
    let mut state = make_state(&[ResolvedFile {
        file: file_diff("help.md"),
        before: fence(""),
        after: fence("log\n"),
    }]);
    select(&mut state, "help.md");
    pane(&mut state);
    state.focus = Focus::Diff;
    press(&mut state, KeyCode::Char('j'));
    press(&mut state, KeyCode::Char('c'));
    let InputState::Commenting { anchor, .. } = &state.input else {
        panic!("c opens a comment on the fence");
    };
    assert!(
        anchor.line > 3,
        "the fence opens on line 3, before the hunk"
    );
}

#[test]
fn o_on_a_rendered_file_shows_definitions() {
    let mut state = on_file("README.md");
    press(&mut state, KeyCode::Char('o'));
    let text = pane(&mut state);
    assert!(text.contains("README.md · definitions"), "{text}");
}
