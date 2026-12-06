use std::fs;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use deltoids::Theme;

use super::Workspace;
use crate::cli::browse::files::FilesMode;
use crate::cli::browse::mode::{AppCommand, Mode, Viewport};
use crate::cli::browse::test_screen::{
    LEFT, PANE_HEIGHT, RIGHT, draw, left_focused, left_text, right_focused, right_text,
};
use crate::cli::browse::vcs::Backend;
#[cfg(unix)]
use crate::cli::browse::vcs::test_support::{
    adopt, fixture as but_fixture, stub_but, stub_failing_file_reads,
};
use crate::test_git::TestRepo;

/// A repo on `main` with two commits, a `feature` branch forked from
/// the first with one commit of its own, and a staged edit on `main`.
/// The edit is staged so its blob resolves from the object database
/// rather than the process cwd.
///
/// main:    add greeting -> shout greeting
/// feature: add greeting -> add feature
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let repo = TestRepo::init(dir.path());
    commit(
        dir.path(),
        &repo,
        &[("greet.rs", "fn greet() {\n    println!(\"hello\");\n}\n")],
        "add greeting",
        100,
    );
    let first = repo.rev("HEAD");
    commit(
        dir.path(),
        &repo,
        &[("greet.rs", "fn greet() {\n    println!(\"HELLO\");\n}\n")],
        "shout greeting",
        300,
    );
    repo.git(&["branch", "feature", &first]);
    repo.git(&["checkout", "-q", "-f", "feature"]);
    commit(
        dir.path(),
        &repo,
        &[("feature.rs", "fn feature() {}\n")],
        "add feature",
        200,
    );
    repo.git(&["checkout", "-q", "-f", "main"]);
    fs::write(
        dir.path().join("greet.rs"),
        "fn greet() {\n    println!(\"Hi\");\n}\n",
    )
    .unwrap();
    repo.stage_all();
    dir
}

/// Edit the staged `greet.rs` again without staging, so it has both a
/// staged and an unstaged change. The edit's blob goes into the object
/// database so it resolves without reading the process cwd.
fn edit_unstaged(dir: &Path) {
    let text = "fn greet() {\n    println!(\"Hey\");\n}\n";
    fs::write(dir.join("greet.rs"), text).unwrap();
    TestRepo::open(dir).blob(text.as_bytes());
}

fn commit(dir: &Path, repo: &TestRepo, files: &[(&str, &str)], msg: &str, seconds: i64) {
    for (path, text) in files {
        fs::write(dir.join(path), text).unwrap();
    }
    repo.stage_all();
    repo.commit_at(msg, seconds);
}

/// [`fixture`] with its staged edit committed: a clean working tree.
fn clean_fixture() -> tempfile::TempDir {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    commit(dir.path(), &repo, &[], "say hi", 400);
    dir
}

fn reload(workspace: &mut Workspace) {
    let viewport = Viewport {
        height: PANE_HEIGHT,
        diff_width: 60,
    };
    workspace.reload(viewport, &Theme::default()).unwrap();
}

fn workspace(dir: &Path) -> Workspace {
    Workspace::new(
        FilesMode::discover_at(dir, &Theme::default(), 60, Backend::Git),
        Backend::Git,
    )
}

fn press(workspace: &mut Workspace, keys: &[KeyCode]) {
    for key in keys {
        workspace.handle_key(*key, PANE_HEIGHT);
    }
}

fn click(workspace: &mut Workspace, column: u16, row: u16) {
    workspace.handle_mouse(
        MouseEvent::new(
            MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            KeyModifiers::NONE,
        ),
        PANE_HEIGHT,
    );
}

/// The rows of the left column, top to bottom.
fn left_rows(workspace: &mut Workspace) -> Vec<String> {
    left_text(workspace).lines().map(str::to_string).collect()
}

/// Where the cursor is: `'1'` for the uncommitted changes or an open
/// review, `'2'` for the branches.
fn current_tab(workspace: &mut Workspace) -> char {
    left_rows(workspace);
    if workspace.review.is_none() && workspace.status.cursor_in_branches() {
        '2'
    } else {
        '1'
    }
}

/// The left column's text while the cursor is in part `n`.
fn panel(workspace: &mut Workspace, n: char) -> String {
    assert_eq!(current_tab(workspace), n, "{}", left_text(workspace));
    left_text(workspace)
}

/// Move the cursor into part `n` the way a user does: leave the main
/// view, then `Tab` until it is there.
fn show(workspace: &mut Workspace, n: char) {
    if right_focused(workspace) {
        press(workspace, &[KeyCode::Esc]);
    }
    for _ in 0..2 {
        if current_tab(workspace) == n {
            return;
        }
        press(workspace, &[KeyCode::Tab]);
    }
    assert_eq!(current_tab(workspace), n, "{}", left_text(workspace));
}

/// Focus the main view the way a user does: click its title.
fn focus_main(workspace: &mut Workspace) {
    left_rows(workspace);
    click(workspace, RIGHT, 0);
    assert!(right_focused(workspace));
}

/// The side panel's title row.
fn title(workspace: &mut Workspace) -> String {
    left_rows(workspace).swap_remove(0)
}

/// The part with the cursor, while the side panel has focus.
fn focused_panel(workspace: &mut Workspace) -> Option<char> {
    left_focused(workspace).then(|| current_tab(workspace))
}

#[test]
fn the_status_panel_shows_the_changes_above_the_branches() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    let rows = left_rows(&mut workspace);
    assert!(rows[0].starts_with(" Status"), "{}", rows[0]);
    assert!(
        rows[2].trim_end().ends_with("╭┄ [uncommitted]"),
        "{rows:#?}"
    );
    assert!(rows[3].starts_with(" ┊ "), "{rows:#?}");
    assert!(row_of(&mut workspace, "greet.rs") < row_of(&mut workspace, "feature"));
    assert_eq!(current_tab(&mut workspace), '1');
    assert!(right_text(&mut workspace).contains("Hi"));

    show(&mut workspace, '2');
    let right = right_text(&mut workspace);
    assert!(right.lines().next().unwrap().starts_with(" Log"), "{right}");
}

#[cfg(unix)]
#[test]
fn a_lane_with_a_pull_request_names_it_over_the_main_view() {
    assert_eq!(
        main_view_title_on("[fix-tui-terminal-query]"),
        " #31: Query the terminal color once in the TUI"
    );
}

#[cfg(unix)]
#[test]
fn a_lane_without_a_pull_request_says_log_over_the_main_view() {
    assert_eq!(main_view_title_on("[feat-tui-repo-config]"), " Log");
}

/// The title row of the main view once a click selects `lane` and its
/// review is in. Only `fix-tui-terminal-query` has a PR.
#[cfg(unix)]
fn main_view_title_on(lane: &str) -> String {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace(dir.path());
    show(&mut workspace, '2');
    // One click: a second one on the same row would open the review.
    let row = row_of(&mut workspace, lane);
    click(&mut workspace, 10, row);
    let right = right_until(&mut workspace, |right| {
        right
            .lines()
            .next()
            .is_some_and(|title| title.trim_end() != " #31")
    });
    right.lines().next().unwrap().trim_end().to_string()
}

#[cfg(unix)]
#[test]
fn only_the_selected_lane_with_a_pull_request_reads_its_review() {
    use crate::cli::browse::vcs::test_support::but_log;
    let dir = fixture();
    let (mut workspace, stubs) = reviewing_workspace(dir.path());
    show(&mut workspace, '2');
    let shows = || -> Vec<String> {
        but_log(stubs.path())
            .into_iter()
            .filter(|line| line.starts_with("branch show"))
            .collect()
    };

    let row = row_of(&mut workspace, "[feat-tui-repo-config]");
    click(&mut workspace, 10, row);
    assert_eq!(shows(), Vec::<String>::new());

    let row = row_of(&mut workspace, "[fix-tui-terminal-query]");
    click(&mut workspace, 10, row);
    right_until(&mut workspace, |right| right.contains("pull request #31"));
    assert_eq!(shows(), ["branch show fix-tui-terminal-query --review"]);
}

/// A GitButler workspace over `dir` whose lane `fix-tui-terminal-query`
/// has PR #31, its review read from the recorded fixture. The returned
/// directory holds the stubbed `but`; keep it alive.
#[cfg(unix)]
fn reviewing_workspace(dir: &Path) -> (Workspace, tempfile::TempDir) {
    let stubs = tempfile::tempdir().unwrap();
    let review = but_fixture("but-branch-show-review.json");
    reviewing_workspace_with(dir, stubs, &review)
}

/// [`reviewing_workspace`] with the review JSON at `review`, and the
/// stubbed `but` in `stubs`.
#[cfg(unix)]
fn reviewing_workspace_with(
    dir: &Path,
    stubs: tempfile::TempDir,
    review: &Path,
) -> (Workspace, tempfile::TempDir) {
    use crate::cli::browse::vcs::test_support::stub_but_reviewing;
    let but = stub_but_reviewing(
        stubs.path(),
        &but_fixture("but-status-review.json"),
        &[("fix-tui-terminal-query", review)],
    );
    let workspace = Workspace::with_but(
        FilesMode::discover_at(dir, &Theme::default(), 60, Backend::GitButler),
        Some(but.into_os_string()),
        Backend::GitButler,
    );
    (workspace, stubs)
}

/// The right column's text once `done` holds for it, or after 5 s.
fn right_until(workspace: &mut Workspace, done: impl Fn(&str) -> bool) -> String {
    let start = std::time::Instant::now();
    loop {
        let right = right_text(workspace);
        if done(&right) || start.elapsed() > std::time::Duration::from_secs(5) {
            return right;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn j_and_k_cross_between_the_changes_and_the_branches() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    press(&mut workspace, &[KeyCode::Char('j')]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(right_text(&mut workspace).contains("shout greeting"));

    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("add feature"));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(
        right_text(&mut workspace).contains("add feature"),
        "the last row stays"
    );

    press(&mut workspace, &[KeyCode::Char('k'), KeyCode::Char('k')]);
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(right_text(&mut workspace).contains("Hi"));

    press(&mut workspace, &[KeyCode::Char('G')]);
    assert!(right_text(&mut workspace).contains("add feature"));
    press(&mut workspace, &[KeyCode::Char('g')]);
    assert_eq!(focused_panel(&mut workspace), Some('1'));
}

#[test]
fn clicking_a_row_moves_the_cursor_into_its_section() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    focus_main(&mut workspace);

    let feature = row_of(&mut workspace, "feature");
    click(&mut workspace, 10, feature);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(right_text(&mut workspace).contains("add feature"));

    let greet = row_of(&mut workspace, "greet.rs");
    click(&mut workspace, 10, greet);
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(right_text(&mut workspace).contains("Hi"));
}

#[test]
fn tab_keeps_each_section_selection() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j')]);
    let branches = panel(&mut workspace, '2');

    show(&mut workspace, '1');
    show(&mut workspace, '2');

    assert_eq!(panel(&mut workspace, '2'), branches);
    assert!(right_text(&mut workspace).contains("add feature"));
}

#[test]
fn a_clean_tree_says_so_and_puts_the_cursor_on_the_branches() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());

    let left = left_text(&mut workspace);
    assert!(left.contains("╭┄ [uncommitted] (no changes)"), "{left}");
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(right_text(&mut workspace).contains("say hi"));
}

#[test]
fn on_a_clean_tree_the_cursor_stays_on_the_branches() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());

    for key in [KeyCode::Tab, KeyCode::BackTab, KeyCode::Char('k')] {
        press(&mut workspace, &[key]);
        assert_eq!(focused_panel(&mut workspace), Some('2'), "{key:?}");
    }
}

#[test]
fn committing_every_change_moves_the_cursor_to_the_branches() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(right_focused(&mut workspace));

    let repo = TestRepo::open(dir.path());
    commit(dir.path(), &repo, &[], "say hi", 400);
    reload(&mut workspace);

    assert!(left_text(&mut workspace).contains("(no changes)"));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(right_text(&mut workspace).contains("say hi"));
}

#[test]
fn a_new_change_on_a_clean_tree_takes_the_cursor() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());

    edit_unstaged(dir.path());
    reload(&mut workspace);

    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
}

#[test]
fn a_new_change_moves_focus_from_the_branches_main_view_to_the_changes() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());
    focus_main(&mut workspace);

    edit_unstaged(dir.path());
    reload(&mut workspace);

    assert!(!right_focused(&mut workspace));
    assert_eq!(focused_panel(&mut workspace), Some('1'));
}

#[test]
fn further_changes_leave_the_cursor_on_the_branches() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');

    edit_unstaged(dir.path());
    reload(&mut workspace);

    assert_eq!(focused_panel(&mut workspace), Some('2'));
}

#[test]
fn a_review_on_a_clean_tree_takes_the_column_until_esc() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());

    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(panel(&mut workspace, '1').contains("Commit "));
    assert_eq!(focused_panel(&mut workspace), Some('1'));

    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!left_text(&mut workspace).contains("Commit "));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
}

#[test]
fn the_startup_placeholder_opens_on_the_changes_once_built() {
    let dir = fixture();
    let theme = Theme::default();
    let mut workspace = Workspace::new(FilesMode::empty(&theme, 60), Backend::Git);

    workspace.adopt_files(FilesMode::discover_at(dir.path(), &theme, 60, Backend::Git));

    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(left_text(&mut workspace).contains("feature"));
}

#[cfg(unix)]
#[test]
fn a_repo_opens_in_the_configured_gitbutler_mode() {
    let dir = fixture();
    adopt(dir.path());
    let stubs = tempfile::tempdir().unwrap();
    let but = stub_but(stubs.path(), &but_fixture("but-status-stacks.json")).into_os_string();
    let theme = Theme::default();
    let mut workspace =
        Workspace::with_but(FilesMode::empty(&theme, 60), Some(but), Backend::GitButler);

    workspace.open_at(dir.path(), &theme, 60);

    show(&mut workspace, '2');
    let lines = panel_lines(&mut workspace, '2');
    assert!(
        lines.iter().any(|l| l.contains("(common base")),
        "{lines:#?}"
    );
}

#[cfg(unix)]
#[test]
fn a_gitbutler_repo_opens_in_the_configured_git_mode() {
    let dir = fixture();
    adopt(dir.path());
    let theme = Theme::default();
    let mut workspace = Workspace::new(FilesMode::empty(&theme, 60), Backend::Git);

    workspace.open_at(dir.path(), &theme, 60);

    show(&mut workspace, '2');
    let lines = panel_lines(&mut workspace, '2');
    assert!(lines.iter().any(|l| l == "branches"), "{lines:#?}");
    assert!(
        !lines.iter().any(|l| l.contains("(common base")),
        "{lines:#?}"
    );
}

#[test]
fn edits_reach_the_language_servers_while_the_terminal_is_unfocused() {
    use crate::lsp::fake;
    use serde_json::json;

    let dir = fixture();
    let mut workspace = workspace(dir.path());
    let (lsp, record) = fake::lsp(
        dir.path(),
        json!({}),
        fake::watching(json!([{ "globPattern": "**/*.rs" }])),
    );
    workspace
        .status
        .changes_mut()
        .attach_servers(Some((lsp.clone(), dir.path().to_path_buf())));
    lsp.warm(deltoids::Language::Rust);
    let unfocused_until = |workspace: &mut Workspace, done: &dyn Fn() -> bool| {
        (0..300).any(|_| {
            Mode::background(workspace, false);
            done() || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        })
    };
    assert!(unfocused_until(&mut workspace, &|| record.replied("register")));

    let path = dir.path().join("greet.rs");
    fs::write(&path, "fn greet() {}\n").unwrap();
    lsp.file_events().record(
        &notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any))
            .add_path(path),
    );
    assert!(unfocused_until(&mut workspace, &|| {
        !record.params("workspace/didChangeWatchedFiles").is_empty()
    }));
}

#[test]
fn opens_on_the_files_panel_with_the_working_tree_diff() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(!right_focused(&mut workspace));
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
    let right = right_text(&mut workspace);
    assert!(right.contains("Hi"), "{right}");
}

#[test]
fn the_branches_panel_lists_local_branches_checked_out_first() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');

    let branches = panel(&mut workspace, '2');

    let main = branches.find("main").expect("main listed");
    let feature = branches.find("feature").expect("feature listed");
    assert!(main < feature, "{branches}");
}

#[test]
fn a_git_mode_branch_row_ends_with_the_branch_name() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');

    let lines = panel_lines(&mut workspace, '2');
    let row = |name: &str| {
        lines
            .iter()
            .find(|l| l.contains(name) && !l.contains("add "))
            .cloned()
    };

    assert!(
        row("main").is_some_and(|r| r.ends_with(" * main")),
        "{lines:#?}"
    );
    assert!(
        row("feature").is_some_and(|r| r.ends_with("   feature")),
        "{lines:#?}"
    );
}

#[test]
fn enter_lists_a_branch_commits_newest_first() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter]);

    let commits = panel(&mut workspace, '2');
    assert!(commits.contains("Commits (main)"), "{commits}");
    let newest = commits.find("shout greeting").expect("head listed");
    let oldest = commits.find("add greeting").expect("root listed");
    assert!(newest < oldest, "{commits}");
    assert!(!commits.contains("add feature"), "{commits}");
}

#[test]
fn number_keys_leave_focus_alone_and_free_for_custom_commands() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    for n in ['0', '1', '2', '3'] {
        press(&mut workspace, &[KeyCode::Char(n)]);
        assert_eq!(focused_panel(&mut workspace), Some('1'));
        assert!(!workspace.reserves_key(KeyCode::Char(n)));
    }
}

#[test]
fn tab_and_shift_tab_switch_between_the_side_panels() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    press(&mut workspace, &[KeyCode::Tab]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    press(&mut workspace, &[KeyCode::Tab]);
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    press(&mut workspace, &[KeyCode::BackTab]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(!right_focused(&mut workspace));
}

#[test]
fn h_l_and_arrows_do_not_switch_side_panels() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    for key in [
        KeyCode::Char('l'),
        KeyCode::Char('h'),
        KeyCode::Right,
        KeyCode::Left,
    ] {
        press(&mut workspace, &[key]);
        assert_eq!(focused_panel(&mut workspace), Some('1'), "{key:?}");
    }
}

#[test]
fn enter_on_a_file_focuses_its_diff_and_esc_comes_back() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(right_focused(&mut workspace));

    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!right_focused(&mut workspace));
    assert_eq!(focused_panel(&mut workspace), Some('1'));
}

#[test]
fn enter_on_a_commit_file_focuses_its_diff() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(panel(&mut workspace, '1').contains("Commit "));
    assert!(!right_focused(&mut workspace));

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(right_focused(&mut workspace));

    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!right_focused(&mut workspace));
    // Still in the commit's files: Esc left the diff, not the commit.
    assert!(panel(&mut workspace, '1').contains("Commit "));
}

#[test]
fn tab_in_the_main_view_switches_staged_and_unstaged() {
    let dir = fixture();
    edit_unstaged(dir.path());
    let mut workspace = workspace(dir.path());
    focus_main(&mut workspace);
    let unstaged = right_text(&mut workspace);
    assert!(unstaged.contains("Hey"), "{unstaged}");
    assert!(!unstaged.contains("HELLO"), "{unstaged}");

    press(&mut workspace, &[KeyCode::Tab]);
    let staged = right_text(&mut workspace);
    assert!(staged.contains("HELLO"), "{staged}");
    assert!(!staged.contains("Hey"), "{staged}");
    assert!(right_focused(&mut workspace));

    press(&mut workspace, &[KeyCode::BackTab]);
    assert!(right_text(&mut workspace).contains("Hey"));
}

#[test]
fn tab_in_the_main_view_never_leaves_it() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    focus_main(&mut workspace);

    press(&mut workspace, &[KeyCode::Tab]);

    assert!(right_focused(&mut workspace));
    press(&mut workspace, &[KeyCode::Esc]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
}

#[test]
fn the_main_view_shows_the_focused_branch_log() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    show(&mut workspace, '2');
    let right = right_text(&mut workspace);
    assert!(right.contains("shout greeting"), "{right}");
    assert!(right.contains("add greeting"), "{right}");

    press(&mut workspace, &[KeyCode::Char('j')]);
    let right = right_text(&mut workspace);
    assert!(right.contains("add feature"), "{right}");
    assert!(!right.contains("shout greeting"), "{right}");
}

#[test]
fn keys_in_the_focused_log_leave_the_side_selection() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    focus_main(&mut workspace);

    press(&mut workspace, &[KeyCode::Char('j')]);

    let right = right_text(&mut workspace);
    assert!(right.contains("shout greeting"), "{right}");
    assert!(right.contains("add greeting"), "{right}");
    // Still main's branch: the side selection did not move.
    assert!(!right.contains("add feature"), "{right}");
}

#[test]
fn the_main_view_shows_the_selected_commit_diff() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter]);
    let right = right_text(&mut workspace);
    assert!(right.contains("HELLO"), "{right}");

    press(&mut workspace, &[KeyCode::Char('j')]);
    let right = right_text(&mut workspace);
    assert!(right.contains("hello"), "{right}");
    assert!(!right.contains("HELLO"), "{right}");
}

#[test]
fn a_preview_that_finishes_after_enter_lets_the_screen_settle() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter]);
    // One frame starts the selected commit's preview; Enter opens the
    // review before the preview is ever drawn again.
    draw(&mut workspace);
    press(&mut workspace, &[KeyCode::Enter]);

    assert!(panel(&mut workspace, '1').contains("Commit "));
}

#[test]
fn enter_on_a_branch_lists_its_commits_and_enter_reviews_one_in_files() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);

    let commits = panel(&mut workspace, '2');
    assert!(commits.contains("Commits (feature)"), "{commits}");
    assert!(commits.contains("add feature"), "{commits}");
    assert!(right_text(&mut workspace).contains("fn feature()"));

    press(&mut workspace, &[KeyCode::Enter]);
    let files = panel(&mut workspace, '1');
    let short = feature_tip(dir.path());
    assert!(files.contains(&format!("Commit {short}")), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("fn feature()"));

    assert_eq!(esc(&mut workspace), AppCommand::Continue);
    assert!(title(&mut workspace).starts_with(" Commits (feature)"));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert_eq!(esc(&mut workspace), AppCommand::Continue);
    assert!(title(&mut workspace).starts_with(" Status"));
    // The branch selection survived the round trip.
    assert!(right_text(&mut workspace).contains("add feature"));
    assert_eq!(esc(&mut workspace), AppCommand::EscapeAtTop);
    assert!(title(&mut workspace).starts_with(" Status"));
}

#[test]
fn enter_on_a_commit_reviews_it_after_the_changes_fail_to_read() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    *workspace.status.changes_mut() =
        FilesMode::error(&Theme::default(), 60, "failed to read".into());
    assert!(left_text(&mut workspace).contains("(failed to read)"));

    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);
    press(&mut workspace, &[KeyCode::Enter]);

    let files = panel(&mut workspace, '1');
    let short = feature_tip(dir.path());
    assert!(files.contains(&format!("Commit {short}")), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
}

#[test]
fn esc_leaves_the_focused_main_view_before_reaching_the_top() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    focus_main(&mut workspace);

    assert_eq!(esc(&mut workspace), AppCommand::Continue);
    assert!(!right_focused(&mut workspace));
    assert_eq!(esc(&mut workspace), AppCommand::EscapeAtTop);
}

fn esc(workspace: &mut Workspace) -> AppCommand {
    workspace.handle_key(KeyCode::Esc, PANE_HEIGHT)
}

/// [`fixture`] with one more commit on `main` whose message has a
/// subject and a body, so its review has details to show.
fn explained_fixture(body: &str) -> tempfile::TempDir {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    let message = format!("explain the change\n\n{body}\n");
    commit(
        dir.path(),
        &repo,
        &[("greet.rs", "fn greet() {\n    println!(\"Hi\");\n}\n")],
        &message,
        400,
    );
    dir
}

fn head_short(dir: &Path) -> String {
    let repo = TestRepo::open(dir);
    let id = repo.rev("HEAD");
    id[..7].to_string()
}

#[test]
fn a_commit_review_opens_on_its_commit_row_and_header() {
    let dir = explained_fixture("The body says why the change matters.");
    let mut workspace = workspace(dir.path());

    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);

    let short = head_short(dir.path());
    let files = panel(&mut workspace, '1');
    assert!(files.starts_with(&format!(" Commit {short}")), "{files}");
    let rows = panel_lines(&mut workspace, '1');
    assert!(rows[0].ends_with("explain the change"), "{rows:#?}");
    assert!(!rows[0].contains(&short), "{rows:#?}");
    let lines: Vec<&str> = files.lines().collect();
    assert!(
        !lines[3].trim().is_empty() && lines[3].trim().chars().all(|c| c == '─'),
        "{files}"
    );
    let header = right_text(&mut workspace);
    assert!(
        header.contains("Author: Ada Lovelace <ada@example.com>"),
        "{header}"
    );
    assert!(header.contains("The body says why the change"), "{header}");
    assert!(!header.contains("println!"), "{header}");
}

#[test]
fn closing_a_commit_review_brings_back_the_commit_list() {
    let dir = explained_fixture("Why.");
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(
        &mut workspace,
        &[KeyCode::Enter, KeyCode::Char('j'), KeyCode::Enter],
    );
    press(&mut workspace, &[KeyCode::Esc]);

    let commits = panel(&mut workspace, '2');
    assert!(commits.contains("Commits (main)"), "{commits}");
    assert!(commits.contains("shout greeting"), "{commits}");
    show(&mut workspace, '2');
    let preview = right_text(&mut workspace);
    assert!(preview.contains("shout greeting"), "{preview}");
    assert!(!preview.contains("explain the change"), "{preview}");
}

#[test]
fn a_review_is_the_only_tab_until_esc_returns_to_the_reviewed_row() {
    let dir = explained_fixture("Why.");
    let mut workspace = workspace(dir.path());
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    let short = head_short(dir.path());
    assert_eq!(current_tab(&mut workspace), '1');
    assert!(!left_text(&mut workspace).contains("[uncommitted]"));
    assert!(title(&mut workspace).starts_with(&format!(" Commit {short}  ")));

    for key in [KeyCode::Tab, KeyCode::BackTab] {
        press(&mut workspace, &[key]);
        assert_eq!(focused_panel(&mut workspace), Some('1'), "{key:?}");
    }

    press(&mut workspace, &[KeyCode::Esc]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(panel(&mut workspace, '2').contains("Commits (main)"));
    let preview = right_text(&mut workspace);
    assert!(preview.contains("explain the change"), "{preview}");
}

fn feature_tip(dir: &Path) -> String {
    let repo = TestRepo::open(dir);
    let id = repo.rev("feature");
    id[..7].to_string()
}

#[test]
fn clicking_the_main_view_focuses_it_and_esc_returns_to_the_side() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter]);
    focus_main(&mut workspace);
    assert!(right_focused(&mut workspace));

    // `j` walks the diff, not the commit list.
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("HELLO"));

    press(&mut workspace, &[KeyCode::Esc, KeyCode::Char('j')]);
    assert!(!right_focused(&mut workspace));
    let right = right_text(&mut workspace);
    assert!(right.contains("hello"), "{right}");
    assert!(!right.contains("HELLO"), "{right}");
}

#[test]
fn clicking_a_panel_row_focuses_the_panel_and_selects_the_row() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    focus_main(&mut workspace);
    let rows = left_rows(&mut workspace);
    let feature = rows
        .iter()
        .position(|row| row.contains("feature") && !row.contains("add feature"))
        .expect("feature branch on screen") as u16;

    click(&mut workspace, 5, feature);

    assert_eq!(focused_panel(&mut workspace), Some('2'));
    assert!(right_text(&mut workspace).contains("add feature"));
}

/// The screen row of the left column that contains `text`.
fn row_of(workspace: &mut Workspace, text: &str) -> u16 {
    let rows = left_rows(workspace);
    rows.iter()
        .position(|row| row.contains(text))
        .unwrap_or_else(|| panic!("no {text:?} on screen:\n{}", rows.join("\n"))) as u16
}

#[test]
fn double_clicking_a_commit_opens_it_like_enter() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);
    let commit = row_of(&mut workspace, "add feature");

    click(&mut workspace, 5, commit);
    assert!(title(&mut workspace).starts_with(" Commits (feature)"));
    assert_eq!(current_tab(&mut workspace), '2');
    click(&mut workspace, 5, commit);

    let files = panel(&mut workspace, '1');
    let short = feature_tip(dir.path());
    assert!(files.contains(&format!("Commit {short}")), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
}

#[test]
fn double_clicking_a_branch_lists_its_commits() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    let branch = row_of(&mut workspace, "  feature");

    click(&mut workspace, 5, branch);
    click(&mut workspace, 5, branch);

    let commits = panel(&mut workspace, '2');
    assert!(commits.contains("Commits (feature)"), "{commits}");
}

#[test]
fn a_comment_editor_takes_digits_and_tab_as_text() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    right_text(&mut workspace);
    focus_main(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Char('c')]);
    assert!(workspace.captures_text_input());

    press(&mut workspace, &[KeyCode::Char('2'), KeyCode::Tab]);

    assert!(workspace.captures_text_input());
    assert!(right_focused(&mut workspace));
}

#[test]
fn h_and_l_are_reserved_over_custom_commands_only_in_the_diff() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());

    for key in ['h', 'l'] {
        assert!(!workspace.reserves_key(KeyCode::Char(key)), "{key}");
    }
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(right_focused(&mut workspace));
    for key in ['h', 'l'] {
        assert!(workspace.reserves_key(KeyCode::Char(key)), "{key}");
    }
}

/// Whether this machine's git has `git history reword` (Git 2.54+).
#[cfg(unix)]
fn git_has_history_reword() -> bool {
    let output = std::process::Command::new("git")
        .args(["history", "-h"])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.contains("git history reword")
}

/// Send `code` with `modifiers`, as a terminal reports a chord.
fn chord(workspace: &mut Workspace, code: KeyCode, modifiers: KeyModifiers) -> AppCommand {
    workspace.handle_key_event(KeyEvent::new(code, modifiers), PANE_HEIGHT)
}

/// Type `text` one key at a time.
fn type_text(workspace: &mut Workspace, text: &str) {
    for c in text.chars() {
        workspace.handle_key(KeyCode::Char(c), PANE_HEIGHT);
    }
}

/// Empty the reword popup's one-line message.
fn clear_line(workspace: &mut Workspace) {
    chord(workspace, KeyCode::Char('a'), KeyModifiers::CONTROL);
    chord(workspace, KeyCode::Char('k'), KeyModifiers::CONTROL);
}

#[cfg(unix)]
#[test]
fn r_rewords_a_commit_in_a_popup_and_the_commits_above_follow() {
    if !git_has_history_reword() {
        eprintln!("skipped: this git has no `git history reword` (Git 2.54+)");
        return;
    }
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("add greeting"));

    press(&mut workspace, &[KeyCode::Char('r')]);
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Reword"), "{popup}");
    assert!(popup.contains("add greeting"), "{popup}");

    type_text(&mut workspace, " loudly");
    chord(&mut workspace, KeyCode::Enter, KeyModifiers::SHIFT);
    chord(&mut workspace, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(&mut workspace, "# kept");
    press(&mut workspace, &[KeyCode::Enter]);

    assert!(!workspace.captures_text_input());
    let repo = TestRepo::open(dir.path());
    let reworded = repo.rev("main~1");
    assert_eq!(
        repo.git(&["log", "--format=%B", "-1", &reworded]),
        "add greeting loudly\n\n# kept"
    );
    assert_eq!(
        repo.git(&["log", "--format=%s", "main"]),
        "shout greeting\nadd greeting loudly"
    );
    assert_eq!(repo.rev("feature~1"), reworded);
    let commits = panel(&mut workspace, '2');
    assert!(commits.contains("add greeting loudly"), "{commits}");
    let preview = right_text(&mut workspace);
    assert!(preview.contains("add greeting loudly"), "{preview}");
}

#[test]
fn only_shift_enter_adds_a_line_in_the_reword_popup() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(
        &mut workspace,
        &[KeyCode::Enter, KeyCode::Char('j'), KeyCode::Char('r')],
    );

    chord(&mut workspace, KeyCode::Enter, KeyModifiers::ALT);
    chord(&mut workspace, KeyCode::Enter, KeyModifiers::CONTROL);
    chord(&mut workspace, KeyCode::Char('m'), KeyModifiers::CONTROL);
    type_text(&mut workspace, "!");
    chord(&mut workspace, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(&mut workspace, "body");

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("add greeting!"), "{popup}");
    assert!(!popup.contains("add greeting!body"), "{popup}");
    assert!(popup.contains("body"), "{popup}");
}

#[test]
fn ctrl_g_hands_the_message_to_the_editor_and_brings_it_back() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(
        &mut workspace,
        &[KeyCode::Enter, KeyCode::Char('j'), KeyCode::Char('r')],
    );

    let AppCommand::Edit(path) = chord(&mut workspace, KeyCode::Char('g'), KeyModifiers::CONTROL)
    else {
        panic!("Ctrl+g asked for no editor");
    };
    assert_eq!(path.file_name().unwrap(), "COMMIT_EDITMSG");
    assert_eq!(fs::read_to_string(&path).unwrap(), "add greeting\n");
    fs::write(&path, "from editor\n\nbody\n").unwrap();
    workspace.report_edit(Ok(()));

    let popup = right_text(&mut workspace);
    assert!(popup.contains("from editor"), "{popup}");
    assert!(popup.contains("body"), "{popup}");
    assert!(!path.parent().unwrap().exists());

    let AppCommand::Edit(path) = chord(&mut workspace, KeyCode::Char('g'), KeyModifiers::CONTROL)
    else {
        panic!("Ctrl+g asked for no editor");
    };
    fs::write(&path, "other").unwrap();
    workspace.report_edit(Err("The editor exited with an error".into()));

    let popup = right_text(&mut workspace);
    assert!(popup.contains("from editor"), "{popup}");
    assert!(!popup.contains("other"), "{popup}");
    assert!(popup.contains("The editor exited with an error"), "{popup}");
    assert!(!path.parent().unwrap().exists());
}

#[cfg(unix)]
#[test]
fn a_reload_that_dirties_a_clean_tree_leaves_the_popup_open() {
    let dir = clean_fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reword_feature(dir.path(), stubs.path());

    edit_unstaged(dir.path());
    reload(&mut workspace);

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Reword"), "{popup}");
}

#[test]
fn r_is_reserved_only_on_a_commit_in_the_side_list() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    assert!(!workspace.reserves_key(KeyCode::Char('r')));
    let before = left_text(&mut workspace);
    assert_eq!(
        workspace.handle_key(KeyCode::Char('r'), PANE_HEIGHT),
        AppCommand::Continue
    );
    assert!(!workspace.captures_text_input());
    assert_eq!(left_text(&mut workspace), before);

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(workspace.reserves_key(KeyCode::Char('r')));

    focus_main(&mut workspace);
    right_text(&mut workspace);
    assert!(workspace.reserves_key(KeyCode::Char('r')));
}

#[test]
fn outside_a_repository_the_branches_panel_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut workspace = workspace(dir.path());

    assert!(panel(&mut workspace, '1').contains("Not a git repository"));
}

#[test]
fn a_reload_picks_up_new_commits_and_branches() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    assert!(!right_text(&mut workspace).contains("say hi"));
    let repo = TestRepo::open(dir.path());
    commit(dir.path(), &repo, &[], "say hi", 400);
    repo.git(&["branch", "fresh"]);

    let viewport = Viewport {
        height: PANE_HEIGHT,
        diff_width: 60,
    };
    workspace.reload(viewport, &Theme::default()).unwrap();

    // The checked-out branch's log, in the main view.
    assert!(right_text(&mut workspace).contains("say hi"));
    assert!(panel(&mut workspace, '2').contains("fresh"));
}

#[test]
fn a_commit_review_shows_the_header_and_a_summary_then_follows_its_file_tree() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);
    assert!(right_text(&mut workspace).contains("Author: Ada Lovelace"));

    press(&mut workspace, &[KeyCode::Enter]);
    let header = right_text(&mut workspace);
    assert!(header.contains("Author: Ada Lovelace"), "{header}");
    assert!(header.contains("1 file changed"), "{header}");
    assert!(header.contains("+ fn feature()"), "{header}");

    press(&mut workspace, &[KeyCode::Char('j')]);
    let diff = right_text(&mut workspace);
    assert!(!diff.contains("Author:"), "{diff}");
    assert!(diff.contains("fn feature()"), "{diff}");
}

/// A workspace whose branches panel runs a `but` stand-in answering
/// `status` with the JSON at `status`.
#[cfg(unix)]
fn gitbutler_workspace(dir: &Path, stubs: &Path, status: &Path) -> Workspace {
    let but = stub_but(stubs, status).into_os_string();
    Workspace::with_but(
        FilesMode::discover_at(dir, &Theme::default(), 60, Backend::GitButler),
        Some(but),
        Backend::GitButler,
    )
}

/// The body rows of panel `[n]`, title row, rule, left inset, and
/// trailing blanks removed.
fn panel_lines(workspace: &mut Workspace, n: char) -> Vec<String> {
    let text = panel(workspace, n);
    let rows: Vec<&str> = text.lines().collect();
    let mut lines: Vec<String> = rows[2..]
        .iter()
        .map(|row| {
            let chars: Vec<char> = row.chars().collect();
            chars[1..].iter().collect::<String>().trim_end().to_string()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[cfg(unix)]
#[test]
fn a_gitbutler_workspace_panel_reads_like_but_status() {
    let dir = fixture();
    adopt(dir.path());
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = gitbutler_workspace(
        dir.path(),
        stubs.path(),
        &but_fixture("but-status-stacks.json"),
    );
    show(&mut workspace, '2');

    let lines = panel_lines(&mut workspace, '2');
    let first_stack = lines.iter().position(|l| l.starts_with("┊╭┄")).unwrap();
    let shown = &lines[first_stack..];

    assert!(lines[0].starts_with("╭┄ [uncommitted]"), "{lines:#?}");
    let reference = fs::read_to_string(but_fixture("but-status-stacks.txt")).unwrap();
    let fit = |line: &str| {
        let inner = LEFT as usize - 2;
        line.chars()
            .take(inner)
            .collect::<String>()
            .trim_end()
            .to_string()
    };
    let expected: Vec<String> = reference.lines().map(fit).take(shown.len()).collect();
    assert_eq!(
        shown[..expected.len()],
        expected[..],
        "{}",
        shown.join("\n")
    );

    press(&mut workspace, &[KeyCode::Char('G')]);
    let bottom = panel_lines(&mut workspace, '2');
    let tail: Vec<String> = reference
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .chain([
            "┴ 3917b63 (common base, origin/main) 2026-10-14 init",
            "",
            "unapplied",
        ])
        .map(fit)
        .collect();
    let (parked, bottom) = bottom.split_last().unwrap();
    assert!(parked.ends_with("  parked"), "{parked}");
    let tail = &tail[tail.len().saturating_sub(bottom.len())..];
    assert_eq!(
        bottom[bottom.len() - tail.len()..],
        tail[..],
        "{}",
        bottom.join("\n")
    );
}

#[cfg(unix)]
#[test]
fn a_lane_with_a_pull_request_shows_its_number_and_a_lane_without_looks_as_before() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = gitbutler_workspace(
        dir.path(),
        stubs.path(),
        &but_fixture("but-status-review.json"),
    );
    show(&mut workspace, '2');

    let lines = panel_lines(&mut workspace, '2');
    let lanes: Vec<&String> = lines.iter().filter(|l| l.starts_with("┊╭┄")).collect();

    assert_eq!(
        lanes,
        [
            "┊╭┄ at [feat-tui-repo-config]",
            "┊╭┄ fi [fix-tui-terminal-query] #31",
        ],
        "{}",
        lines.join("\n")
    );
}

#[cfg(unix)]
#[test]
fn a_lane_row_leaves_the_pull_request_title_to_the_main_view() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace(dir.path());
    show(&mut workspace, '2');
    let row = row_of(&mut workspace, "[fix-tui-terminal-query]");
    click(&mut workspace, 10, row);
    let right = right_until(&mut workspace, |right| right.starts_with(" #31:"));
    assert!(right.starts_with(" #31:"), "{right}");

    let lane = panel_lines(&mut workspace, '2')
        .into_iter()
        .find(|l| l.contains("[fix-tui-terminal-query]"));

    assert_eq!(lane.as_deref(), Some("┊╭┄ fi [fix-tui-terminal-query] #31"));
}

/// The main view's lines below its title and rule, trimmed, once a click selects
/// the lane with PR #31 and its review is in.
#[cfg(unix)]
fn main_view_on_the_reviewed_lane(workspace: &mut Workspace) -> Vec<String> {
    show(workspace, '2');
    let row = row_of(workspace, "[fix-tui-terminal-query]");
    click(workspace, 10, row);
    right_until(workspace, |right| right.contains("pull request #31"))
        .lines()
        .skip(2)
        .map(|line| line.trim_end().to_string())
        .collect()
}

#[cfg(unix)]
#[test]
fn a_lane_with_a_pull_request_shows_its_header_above_its_log() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace(dir.path());

    let body = main_view_on_the_reviewed_lane(&mut workspace);

    let header = [
        " pull request #31",
        " URL:    https://github.com/juanibiapina/deltoids/pull/31",
        "",
        "     Query the terminal color once in the TUI",
        "",
    ];
    assert_eq!(body[..header.len()], header, "{body:#?}");
    let description = body
        .iter()
        .position(|l| l.contains("With mode = \"auto\", a second color query sends its"));
    let log = body
        .iter()
        .position(|l| l.contains("failed to read commits of refs/heads/fix-tui-terminal"));
    assert_eq!(description, Some(header.len()), "{body:#?}");
    assert!(log > description, "{body:#?}");
}

#[cfg(unix)]
#[test]
fn keys_in_one_burst_scroll_the_main_view_no_further_than_its_last_line() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace_with_a_long_pr(dir.path());
    main_view_on_the_reviewed_lane(&mut workspace);
    focus_main(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('G')]);
    let end = main_view_body(&mut workspace);

    press(
        &mut workspace,
        &[KeyCode::Char('G'), KeyCode::Char('j'), KeyCode::Char('k')],
    );

    let body = main_view_body(&mut workspace);
    assert!(
        end.last().unwrap().starts_with(" failed to read commits"),
        "{end:#?}"
    );
    assert_eq!(body[1..], end[..end.len() - 1], "{body:#?}");
}

#[cfg(unix)]
#[test]
fn keys_do_not_scroll_a_lane_view_that_fits_the_pane() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace(dir.path());
    let top = main_view_on_the_reviewed_lane(&mut workspace);
    focus_main(&mut workspace);

    press(&mut workspace, &[KeyCode::Char('J'), KeyCode::Char('j')]);

    let body = main_view_body(&mut workspace);
    assert_eq!(body, top, "{body:#?}");
}

#[cfg(unix)]
#[test]
fn shift_j_and_k_from_the_side_panel_scroll_a_lane_by_three_lines() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace_with_a_long_pr(dir.path());
    let top = main_view_on_the_reviewed_lane(&mut workspace);

    press(&mut workspace, &[KeyCode::Char('J')]);
    let down = main_view_body(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('K')]);
    let back = main_view_body(&mut workspace);

    assert_eq!(down[0], top[3], "{down:#?}");
    assert_eq!(back[0], top[0], "{back:#?}");
    assert!(left_focused(&mut workspace));
}

#[cfg(unix)]
#[test]
fn shift_j_and_k_in_the_focused_main_view_scroll_a_lane_by_three_lines() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace_with_a_long_pr(dir.path());
    let top = main_view_on_the_reviewed_lane(&mut workspace);
    focus_main(&mut workspace);

    press(&mut workspace, &[KeyCode::Char('J')]);
    let down = main_view_body(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('K')]);
    let back = main_view_body(&mut workspace);

    assert_eq!(down[0], top[3], "{down:#?}");
    assert_eq!(back[0], top[0], "{back:#?}");
}

#[cfg(unix)]
#[test]
fn shift_j_and_j_stop_a_long_lane_view_with_its_last_line_on_the_bottom_row() {
    for (key, main) in [('J', false), ('j', true)] {
        let dir = fixture();
        let (mut workspace, _stubs) = reviewing_workspace_with_a_long_pr(dir.path());
        main_view_on_the_reviewed_lane(&mut workspace);
        if main {
            focus_main(&mut workspace);
        }

        press(&mut workspace, &[KeyCode::Char(key); 60]);

        let body = main_view_body(&mut workspace);
        assert!(
            body.last().unwrap().starts_with(" failed to read commits"),
            "{key}: {body:#?}"
        );
    }
}

/// The main view's lines below its title and rule, trimmed at the end.
#[cfg(unix)]
fn main_view_body(workspace: &mut Workspace) -> Vec<String> {
    right_text(workspace)
        .lines()
        .skip(2)
        .map(|line| line.trim_end().to_string())
        .collect()
}

/// [`reviewing_workspace`] with a PR description of 40 lines, too long
/// for the main view.
#[cfg(unix)]
fn reviewing_workspace_with_a_long_pr(dir: &Path) -> (Workspace, tempfile::TempDir) {
    let stubs = tempfile::tempdir().unwrap();
    let recorded = std::fs::read_to_string(but_fixture("but-branch-show-review.json")).unwrap();
    let mut review: serde_json::Value = serde_json::from_str(&recorded).unwrap();
    let body: Vec<String> = (1..=40).map(|n| format!("- line {n}")).collect();
    review["reviews"][0]["body"] = body.join("\n").into();
    let path = stubs.path().join("review.json");
    std::fs::write(&path, review.to_string()).unwrap();
    reviewing_workspace_with(dir, stubs, &path)
}

#[cfg(unix)]
#[test]
fn the_cursor_skips_rows_that_are_not_branches_or_commits() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = gitbutler_workspace(
        dir.path(),
        stubs.path(),
        &but_fixture("but-status-stacks.json"),
    );
    show(&mut workspace, '2');

    // From [empty], past its stack's end, to the next stack's branch.
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);

    assert!(panel(&mut workspace, '1').contains("Review top-feature"));
}

/// The fixture repo in a GitButler workspace with `feature` applied:
/// `but status` lists its one commit, by its real id.
#[cfg(unix)]
fn feature_status(dir: &Path) -> std::path::PathBuf {
    let repo = TestRepo::open(dir);
    let feature = repo.rev("feature");
    let branch = status_branch("fe", "feature", &[("abcd", &feature, "add feature")]);
    write_status(dir, &[&[branch]])
}

/// Write `but status` JSON into the fixture repo's `.git`: `stacks` of
/// [`status_branch`]es, top first, all resting on `feature`'s parent.
#[cfg(unix)]
fn write_status(dir: &Path, stacks: &[&[String]]) -> std::path::PathBuf {
    let repo = TestRepo::open(dir);
    let base = repo.rev("feature~1");
    let stacks: Vec<String> = stacks
        .iter()
        .enumerate()
        .map(|(index, branches)| {
            format!(
                r#"{{"cliId": "g{index}", "assignedChanges": [], "branches": [{}]}}"#,
                branches.join(",")
            )
        })
        .collect();
    let json = format!(
        r#"{{
  "uncommittedChanges": [],
  "stacks": [{}],
  "mergeBase": {{"cliId": "", "commitId": "{base}",
    "createdAt": "1970-01-01T00:01:40+00:00", "message": "add greeting",
    "authorName": "Ada Lovelace", "authorEmail": "ada@example.com"}},
  "upstreamState": {{"behind": 0, "latestCommit": null, "lastFetched": null}}
}}"#,
        stacks.join(",")
    );
    let path = dir.join(".git").join("but-status.json");
    fs::write(&path, json).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn a_gitbutler_workspace_with_no_branches_lists_the_base_commits() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = write_status(dir.path(), &[]);
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (common base)"));
    assert!(left_text(&mut workspace).contains("add greeting"));

    press(&mut workspace, &[KeyCode::Enter]);
    let files = panel(&mut workspace, '1');
    assert!(files.contains("Commit "), "{files}");
    assert!(files.contains("greet.rs"), "{files}");
}

#[cfg(unix)]
#[test]
fn a_commit_row_previews_its_diff_and_enter_reviews_it_in_files() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');

    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("fn feature()"));

    press(&mut workspace, &[KeyCode::Enter]);
    let files = panel(&mut workspace, '1');
    assert!(files.contains("Commit "), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
    assert!(!files.contains("greet.rs"), "{files}");
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(right_text(&mut workspace).contains("Author: Ada Lovelace"));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("fn feature()"));

    press(&mut workspace, &[KeyCode::Esc]);
    assert!(title(&mut workspace).starts_with(" Status"));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    show(&mut workspace, '1');
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
}

/// The fixture in a GitButler workspace, with the reword popup open on
/// `abcd add feature`.
#[cfg(unix)]
fn reword_feature(dir: &Path, stubs: &Path) -> Workspace {
    let status = feature_status(dir);
    let mut workspace = gitbutler_workspace(dir, stubs, &status);
    show(&mut workspace, '2');
    let commit = row_of(&mut workspace, "abcd add feature");
    click(&mut workspace, 5, commit);
    press(&mut workspace, &[KeyCode::Char('r')]);
    assert!(workspace.captures_text_input());
    workspace
}

#[cfg(unix)]
#[test]
fn enter_rewords_a_workspace_commit_through_but_and_a_failure_keeps_the_popup() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reword_feature(dir.path(), stubs.path());
    clear_line(&mut workspace);
    type_text(&mut workspace, "reworded");
    press(&mut workspace, &[KeyCode::Enter]);

    let feature = TestRepo::open(dir.path()).rev("feature");
    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    assert!(log.contains(&format!("reword {feature} -F -")), "{log:#?}");
    let message = fs::read_to_string(stubs.path().join("reword-message")).unwrap();
    assert_eq!(message, "reworded");
    assert!(!workspace.captures_text_input());

    press(&mut workspace, &[KeyCode::Char('r')]);
    clear_line(&mut workspace);
    type_text(&mut workspace, "fail");
    press(&mut workspace, &[KeyCode::Enter]);

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("cannot reword this commit"), "{popup}");
}

#[cfg(unix)]
#[test]
fn an_unchanged_or_empty_message_writes_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reword_feature(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(!workspace.captures_text_input());

    press(&mut workspace, &[KeyCode::Char('r')]);
    clear_line(&mut workspace);
    press(&mut workspace, &[KeyCode::Enter]);

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("The message is empty"), "{popup}");
    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    assert!(
        !log.iter().any(|line| line.starts_with("reword")),
        "{log:#?}"
    );
}

/// The remote of the target in the land tests.
#[cfg(unix)]
const REMOTE: &str = "https://example.com/deltoids.git";

/// The fixture in a GitButler workspace with the branches of `status`,
/// a target whose remote is `remote` (none for a local target), and the
/// cursor in the branches.
#[cfg(unix)]
fn land_workspace(dir: &Path, stubs: &Path, status: &Path, remote: Option<&str>) -> Workspace {
    let mut workspace = gitbutler_workspace(dir, stubs, status);
    crate::cli::browse::vcs::test_support::stub_land(stubs, remote);
    crate::cli::browse::vcs::test_support::stub_after_run(stubs);
    show(&mut workspace, '2');
    workspace
}

/// Select the row that holds `text`, and press `m`.
#[cfg(unix)]
fn press_m_on(workspace: &mut Workspace, text: &str) {
    select_row(workspace, text);
    press(workspace, &[KeyCode::Char('m')]);
}

#[cfg(unix)]
#[test]
fn m_on_a_lane_shows_the_command_that_lands_it_and_the_remote_it_pushes_to() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    assert!(
        !log.iter().any(|line| line.starts_with("config")),
        "{log:#?}"
    );

    press_m_on(&mut workspace, "[feature]");

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Land or move feature"), "{popup}");
    assert!(popup.contains("but merge feature --yes"), "{popup}");
    assert!(!popup.contains("--whole-stack"), "{popup}");
    assert!(popup.contains(&format!("pushes to {REMOTE}")), "{popup}");
}

#[cfg(unix)]
#[test]
fn a_target_with_no_remote_says_that_the_land_stays_local() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, None);

    press_m_on(&mut workspace, "[feature]");

    let popup = right_text(&mut workspace);
    assert!(popup.contains("stays local"), "{popup}");
    assert!(!popup.contains("pushes to"), "{popup}");
}

/// The `merge` command lines that the stand-in in `stubs` ran.
#[cfg(unix)]
fn merges(stubs: &Path) -> Vec<String> {
    crate::cli::browse::vcs::test_support::but_log(stubs)
        .into_iter()
        .filter(|line| line.starts_with("merge"))
        .collect()
}

/// Make `but status` list `stacks` once the stand-in in `stubs` ran a
/// `merge` or a `move`. Until then it lists what it listed before.
#[cfg(unix)]
fn after_the_run(dir: &Path, stubs: &Path, stacks: &[&[String]]) {
    let status = dir.join(".git").join("but-status.json");
    let before = fs::read_to_string(&status).unwrap();
    let after = stubs.join("status-after-run.json");
    fs::rename(write_status(dir, stacks), &after).unwrap();
    fs::write(&status, before).unwrap();
    let script = format!("cp '{}' '{}'\n", after.display(), status.display());
    fs::write(stubs.join("run-after"), script).unwrap();
}

#[cfg(unix)]
#[test]
fn enter_on_the_command_lands_the_lane_by_its_name_and_reads_the_workspace_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[feature]");
    // What `but status` shows after the land.
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "landed"]);

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

    let branches = left_text(&mut workspace);
    assert_eq!(merges(stubs.path()), ["merge feature --yes"]);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[feature]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn esc_or_enter_on_cancel_closes_the_land_popup_and_runs_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));

    for keys in [&[KeyCode::Esc][..], &[KeyCode::Enter]] {
        press_m_on(&mut workspace, "[feature]");
        press(&mut workspace, keys);
        right_text(&mut workspace);
        assert!(!workspace.captures_text_input(), "{keys:?}");
    }

    assert_eq!(merges(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn m_on_a_commit_row_offers_to_move_the_commit_to_another_lane() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let commit = TestRepo::open(dir.path()).rev("upper");

    press_m_on(&mut workspace, "u2 finish upper");
    press(&mut workspace, &[KeyCode::Down]);

    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("Cancel feature empty"), "{popup}");
    assert!(
        popup.contains(&format!("but move {commit} -b feature")),
        "{popup}"
    );
}

#[cfg(unix)]
#[test]
fn enter_on_a_lane_moves_the_commit_by_its_full_id_and_reads_the_workspace_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let commit = TestRepo::open(dir.path()).rev("upper");
    press_m_on(&mut workspace, "u2 finish upper");
    // What `but status` shows after the move.
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "moved"]);

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

    let branches = left_text(&mut workspace);
    assert_eq!(moves(stubs.path()), [format!("move {commit} -b feature")]);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[upper]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn esc_or_enter_on_cancel_closes_the_move_popup_and_runs_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));

    for keys in [&[KeyCode::Esc][..], &[KeyCode::Enter]] {
        press_m_on(&mut workspace, "u2 finish upper");
        press(&mut workspace, keys);
        right_text(&mut workspace);
        assert!(!workspace.captures_text_input(), "{keys:?}");
    }

    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn with_no_other_lane_the_move_popup_says_so_and_offers_only_cancel() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "abcd add feature");

    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("No other lane to move it to"), "{popup}");
    assert!(popup.contains("Cancel ╰"), "{popup}");

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);
    right_text(&mut workspace);
    assert!(!workspace.captures_text_input());
    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_refused_move_keeps_the_popup_open_with_every_line_of_the_error() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Error: Cannot move this commit\n\nHint: Move the commit above it first\n";
    fs::write(stubs.path().join("move-error"), error).unwrap();
    press_m_on(&mut workspace, "u2 finish upper");

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert_eq!(moves(stubs.path()).len(), 1);
    assert!(workspace.captures_text_input());
    assert!(
        popup.contains("Error: Cannot move this commit Hint: Move the commit above it first"),
        "{popup}"
    );
}

#[cfg(unix)]
#[test]
fn a_commit_move_runs_nothing_when_the_commit_or_the_lane_is_gone_since_m() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let before = fs::read_to_string(&status).unwrap();
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let repo = TestRepo::open(dir.path());
    let (tip, draft) = (repo.rev("upper"), repo.rev("upper~1"));
    let upper = status_branch("up", "upper", &[("u1", &draft, "draft upper")]);
    let alone = status_branch(
        "up",
        "upper",
        &[("u2", &tip, "finish upper"), ("u1", &draft, "draft upper")],
    );
    let short = &tip[..7];
    let cases = [
        (
            upper,
            format!("but status no longer lists the commit {short}."),
        ),
        (
            alone,
            "but status no longer lists the lane feature.".to_string(),
        ),
    ];
    select_row(&mut workspace, "u2 finish upper");

    for (after, message) in cases {
        fs::write(&status, &before).unwrap();
        press(&mut workspace, &[KeyCode::Char('m')]);
        write_status(dir.path(), &[std::slice::from_ref(&after)]);
        press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        assert!(workspace.captures_text_input(), "{message}");
        assert!(popup.contains(&message), "{message}\n{popup}");
        assert!(popup.contains("Nothing ran."), "{popup}");
        press(&mut workspace, &[KeyCode::Esc]);
    }

    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn m_on_a_commit_does_nothing_in_git_mode() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');

    press_m_on(&mut workspace, "shout greeting");

    assert!(!workspace.captures_text_input());
    assert!(!workspace.reserves_key(KeyCode::Char('m')));
}

/// The `move` command lines that the stand-in in `stubs` ran.
#[cfg(unix)]
fn moves(stubs: &Path) -> Vec<String> {
    crate::cli::browse::vcs::test_support::but_log(stubs)
        .into_iter()
        .filter(|line| line.starts_with("move"))
        .collect()
}

/// The words of `text` one space apart, without the side borders and the
/// selection marker of a popup.
#[cfg(unix)]
fn words(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '│' || c == '›')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(unix)]
#[test]
fn a_lane_in_a_stack_offers_to_land_the_whole_stack() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[upper]");
    let popup = right_text(&mut workspace);
    let commands: Vec<&str> = popup
        .lines()
        .filter_map(|line| Some(line.split_once("but merge")?.1.trim_end_matches([' ', '│'])))
        .collect();
    assert_eq!(
        commands,
        [" upper --yes", " upper --yes --whole-stack"],
        "{popup}"
    );

    press(
        &mut workspace,
        &[KeyCode::Down, KeyCode::Down, KeyCode::Enter],
    );
    right_text(&mut workspace);

    assert_eq!(merges(stubs.path()), ["merge upper --yes --whole-stack"]);
}

#[cfg(unix)]
#[test]
fn a_refused_land_keeps_the_popup_open_with_the_message_of_but() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Error: Cannot land feature\nHint: Land the lane below first\n";
    fs::write(stubs.path().join("merge-error"), error).unwrap();
    press_m_on(&mut workspace, "[feature]");

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

    let popup = right_text(&mut workspace);
    assert_eq!(merges(stubs.path()), ["merge feature --yes"]);
    assert!(workspace.captures_text_input());
    assert!(popup.contains("Cannot land feature"), "{popup}");
}

#[cfg(unix)]
#[test]
fn a_land_that_fails_inside_but_shows_every_line_of_its_error() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Failed to merge branch. git command exited with non-zero exit code 1:\n\
                 ARGS:\npush origin main\nSTDOUT:\n\nSTDERR:\n\
                 ! [remote rejected] main -> main (pre-receive hook declined)\n";
    fs::write(stubs.path().join("merge-error"), error).unwrap();
    press_m_on(&mut workspace, "[feature]");

    press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert_eq!(merges(stubs.path()), ["merge feature --yes"]);
    assert!(workspace.captures_text_input());
    assert!(
        popup.contains("Failed to merge branch. git command exited"),
        "{popup}"
    );
    assert!(
        popup.contains("STDERR: ! [remote rejected] main -> main (pre-receive hook declined)"),
        "{popup}"
    );
}

#[cfg(unix)]
#[test]
fn a_lane_action_runs_nothing_when_the_lane_changed_since_m() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let before = fs::read_to_string(&status).unwrap();
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let repo = TestRepo::open(dir.path());
    let draft = repo.rev("upper~1");
    let upper = status_branch("up", "upper", &[("u1", &draft, "draft upper")]);
    let changed = "The lane upper changed since the popup opened. Nothing ran. Press m again.";
    let cases = [
        (1, None, "but status no longer lists the lane upper."),
        (2, Some(&upper), changed),
        (3, Some(&upper), changed),
        (5, None, "but status no longer lists the lane upper."),
    ];
    select_row(&mut workspace, "[upper]");

    for (downs, after, message) in cases {
        fs::write(&status, &before).unwrap();
        press(&mut workspace, &[KeyCode::Char('m')]);
        let stacks: Vec<&[String]> = after.map(std::slice::from_ref).into_iter().collect();
        write_status(dir.path(), &stacks);
        press(&mut workspace, &vec![KeyCode::Down; downs]);
        press(&mut workspace, &[KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        assert!(workspace.captures_text_input(), "{downs}");
        assert!(popup.contains(message), "{message}\n{popup}");
        assert!(popup.contains("Nothing ran."), "{popup}");
        press(&mut workspace, &[KeyCode::Esc]);
    }

    assert_eq!(merges(stubs.path()), Vec::<String>::new());
    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn m_does_nothing_in_git_mode_or_on_an_unapplied_branch() {
    let dir = fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    press(&mut git, &[KeyCode::Char('m')]);
    assert!(!git.captures_text_input());

    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "parked");

    assert!(!workspace.captures_text_input());
    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    assert!(
        !log.iter().any(|line| line.starts_with("config")),
        "{log:#?}"
    );
}

#[cfg(unix)]
#[test]
fn m_is_reserved_only_on_an_applied_lane_or_its_commits_in_the_side_list() {
    let dir = fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    assert!(!git.reserves_key(KeyCode::Char('m')));

    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    for (text, reserved) in [
        ("[feature]", true),
        ("abcd add feature", true),
        ("parked", false),
    ] {
        select_row(&mut workspace, text);
        assert_eq!(
            workspace.reserves_key(KeyCode::Char('m')),
            reserved,
            "{text}"
        );
    }

    select_row(&mut workspace, "[feature]");
    focus_main(&mut workspace);
    assert!(!workspace.reserves_key(KeyCode::Char('m')));
}

/// The `but merge` and `but move` rows of the open popup, in order.
#[cfg(unix)]
fn popup_commands(workspace: &mut Workspace) -> Vec<String> {
    popup_rows(workspace, &["but merge", "but move"])
}

/// The rows of the open popup that start with one of `starts`, in
/// order.
#[cfg(unix)]
fn popup_rows(workspace: &mut Workspace, starts: &[&str]) -> Vec<String> {
    right_text(workspace)
        .lines()
        .filter_map(|line| {
            let inside = line.split_once('│')?.1.rsplit_once('│')?.0;
            let row = words(inside);
            let command = starts.iter().any(|start| row.starts_with(start));
            command.then_some(row)
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn m_on_a_lane_offers_to_stack_it_on_each_other_lane_and_to_unstack_it_when_stacked() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));

    press_m_on(&mut workspace, "[upper]");
    assert_eq!(
        popup_commands(&mut workspace),
        [
            "but merge upper --yes",
            "but merge upper --yes --whole-stack",
            "but move upper --above feature",
            "but move upper --above empty",
            "but move upper --unstack",
        ]
    );

    press(&mut workspace, &[KeyCode::Esc]);
    press_m_on(&mut workspace, "[empty]");
    assert_eq!(
        popup_commands(&mut workspace),
        [
            "but merge empty --yes",
            "but move empty --above upper",
            "but move empty --above feature",
        ]
    );
}

#[cfg(unix)]
#[test]
fn esc_or_enter_on_cancel_closes_the_lane_popup_and_moves_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));

    for keys in [&[KeyCode::Esc][..], &[KeyCode::Enter]] {
        press_m_on(&mut workspace, "[upper]");
        press(&mut workspace, keys);
        right_text(&mut workspace);
        assert!(!workspace.captures_text_input(), "{keys:?}");
    }

    assert_eq!(moves(stubs.path()), Vec::<String>::new());
    assert_eq!(merges(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn enter_on_a_stack_choice_moves_the_lane_above_the_other_and_reads_the_workspace_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[upper]");
    // What `but status` shows after the move.
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "moved"]);

    press(
        &mut workspace,
        &[KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Enter],
    );

    let branches = left_text(&mut workspace);
    assert_eq!(moves(stubs.path()), ["move upper --above feature"]);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[upper]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn enter_on_the_unstack_choice_takes_the_lane_out_of_its_stack() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[upper]");

    press(&mut workspace, &[KeyCode::Down; 5]);
    press(&mut workspace, &[KeyCode::Enter]);
    right_text(&mut workspace);

    assert_eq!(moves(stubs.path()), ["move upper --unstack"]);
    assert!(!workspace.captures_text_input());
}

#[cfg(unix)]
#[test]
fn a_refused_lane_move_keeps_the_popup_open_with_every_line_of_the_error() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Error: Cannot stack upper on empty\n\nHint: Unstack it first\n";
    fs::write(stubs.path().join("move-error"), error).unwrap();
    press_m_on(&mut workspace, "[upper]");

    press(&mut workspace, &[KeyCode::Down; 4]);
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert_eq!(moves(stubs.path()), ["move upper --above empty"]);
    assert!(workspace.captures_text_input());
    assert!(
        popup.contains("Error: Cannot stack upper on empty Hint: Unstack it first"),
        "{popup}"
    );
}

#[cfg(unix)]
#[test]
fn a_lane_move_that_leaves_a_conflict_shows_the_warning_of_but_after_the_refresh() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let warning = "warning: this operation left 1 commit(s) conflicted: 1c3cfab.";
    let stderr = format!("Moved upper\n{warning}\n");
    fs::write(stubs.path().join("move-warning"), stderr).unwrap();
    press_m_on(&mut workspace, "[upper]");
    // What `but status` shows after the move: `upper` on its own.
    let repo = TestRepo::open(dir.path());
    let upper = status_branch(
        "up",
        "upper",
        &[
            ("u2", &repo.rev("upper"), "finish upper"),
            ("u1", &repo.rev("upper~1"), "draft upper"),
        ],
    );
    let lower = status_branch(
        "fe",
        "feature",
        &[("f1", &repo.rev("feature"), "add feature")],
    );
    after_the_run(dir.path(), stubs.path(), &[&[upper], &[lower]]);
    repo.git(&["branch", "moved"]);

    press(&mut workspace, &[KeyCode::Down; 5]);
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert_eq!(moves(stubs.path()), ["move upper --unstack"]);
    assert!(workspace.captures_text_input());
    assert!(popup.contains(warning), "{popup}");
    assert!(!popup.contains("Moved upper"), "{popup}");
    assert_eq!(
        popup_commands(&mut workspace),
        ["but merge upper --yes", "but move upper --above feature"]
    );
}

#[cfg(unix)]
#[test]
fn the_warning_of_a_lane_move_shows_even_when_the_lane_is_gone_after_the_refresh() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let warning = "warning: this operation left 1 commit(s) conflicted: 1c3cfab.";
    fs::write(stubs.path().join("move-warning"), warning).unwrap();
    press_m_on(&mut workspace, "[upper]");
    // What `but status` shows after the move: no lane.
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "moved"]);

    press(&mut workspace, &[KeyCode::Down; 5]);
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert_eq!(moves(stubs.path()), ["move upper --unstack"]);
    assert!(workspace.captures_text_input());
    assert!(popup.contains(warning), "{popup}");
}

/// The push remote in the rename tests: a fork, not the remote of the
/// target.
#[cfg(unix)]
const PUSH_REMOTE: &str = "fork";

/// The fixture in a GitButler workspace with the branches of `status`,
/// the push remote [`PUSH_REMOTE`], and the cursor in the branches.
#[cfg(unix)]
fn rename_workspace(dir: &Path, stubs: &Path, status: &Path) -> Workspace {
    let mut workspace = gitbutler_workspace(dir, stubs, status);
    crate::cli::browse::vcs::test_support::stub_rename(stubs, PUSH_REMOTE);
    show(&mut workspace, '2');
    workspace
}

/// Select the row that holds `text`, and press `r`.
#[cfg(unix)]
fn press_r_on(workspace: &mut Workspace, text: &str) {
    select_row(workspace, text);
    press(workspace, &[KeyCode::Char('r')]);
}

#[cfg(unix)]
#[test]
fn r_on_a_lane_opens_a_rename_popup_with_its_name() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);

    press_r_on(&mut workspace, "[feature]");
    type_text(&mut workspace, "-two");

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Rename feature"), "{popup}");
    assert!(popup.contains("feature-two"), "{popup}");
}

/// The `reword` command lines that the stand-in in `stubs` ran.
#[cfg(unix)]
fn rewords(stubs: &Path) -> Vec<String> {
    crate::cli::browse::vcs::test_support::but_log(stubs)
        .into_iter()
        .filter(|line| line.starts_with("reword"))
        .collect()
}

#[cfg(unix)]
#[test]
fn enter_renames_the_lane_through_but_with_the_new_name_on_stdin() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    press_r_on(&mut workspace, "[feature]");
    clear_line(&mut workspace);
    type_text(&mut workspace, "renamed");
    // What `but status` shows after the rename.
    let repo = TestRepo::open(dir.path());
    let feature = repo.rev("feature");
    let renamed = status_branch("fe", "renamed", &[("abcd", &feature, "add feature")]);
    write_status(dir.path(), &[&[renamed]]);
    repo.git(&["branch", "other"]);

    press(&mut workspace, &[KeyCode::Enter]);

    assert_eq!(rewords(stubs.path()), ["reword feature -F -"]);
    let name = fs::read_to_string(stubs.path().join("reword-message")).unwrap();
    assert_eq!(name, "renamed");
    assert!(!workspace.captures_text_input());
    let branches = left_text(&mut workspace);
    assert!(branches.contains("[renamed]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn an_unchanged_or_empty_lane_name_writes_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    press_r_on(&mut workspace, "[feature]");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(!workspace.captures_text_input());

    press(&mut workspace, &[KeyCode::Char('r')]);
    clear_line(&mut workspace);
    press(&mut workspace, &[KeyCode::Enter]);

    assert_eq!(rewords(stubs.path()), Vec::<String>::new());
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("The name is empty"), "{popup}");
}

#[cfg(unix)]
#[test]
fn a_name_on_the_push_remote_or_of_a_local_branch_is_refused() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    let repo = TestRepo::open(dir.path());
    let feature = repo.rev("feature");
    repo.git(&["update-ref", "refs/remotes/origin/elsewhere", &feature]);
    repo.git(&["update-ref", "refs/remotes/fork/taken", &feature]);
    press_r_on(&mut workspace, "[feature]");

    clear_line(&mut workspace);
    type_text(&mut workspace, "taken");
    press(&mut workspace, &[KeyCode::Enter]);
    let popup = words(&right_text(&mut workspace));
    assert!(
        popup.contains("The remote branch fork/taken exists"),
        "{popup}"
    );
    assert!(popup.contains("would overwrite it"), "{popup}");

    clear_line(&mut workspace);
    type_text(&mut workspace, "main");
    press(&mut workspace, &[KeyCode::Enter]);
    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("The branch main exists"), "{popup}");

    assert!(workspace.captures_text_input());
    assert_eq!(rewords(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_pushed_lane_or_one_with_a_pull_request_warns_that_the_remote_branch_stays() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let feature = TestRepo::open(dir.path()).rev("feature");
    let lane = status_branch("fe", "feature", &[("abcd", &feature, "add feature")]);
    let status = write_status(dir.path(), &[std::slice::from_ref(&lane)]);
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    select_row(&mut workspace, "[feature]");
    let warning = "The remote branch fork/feature stays. The next push creates \
                   fork/renamed. Delete fork/feature yourself.";
    let mut popup_after = |lane: String| {
        write_status(dir.path(), &[&[lane]]);
        press(&mut workspace, &[KeyCode::Char('r')]);
        clear_line(&mut workspace);
        type_text(&mut workspace, "renamed");
        let popup = words(&right_text(&mut workspace));
        press(&mut workspace, &[KeyCode::Esc]);
        popup
    };

    let unpushed = popup_after(lane.clone());
    let pushed = popup_after(lane.replace("completelyUnpushed", "nothingToPush"));
    let reviewed = popup_after(lane.replace(
        "\"branchStatus\"",
        "\"reviewId\": \"(#12)\", \"branchStatus\"",
    ));

    assert!(!unpushed.contains("stays"), "{unpushed}");
    assert!(pushed.contains(warning), "{pushed}");
    assert!(!pushed.contains("PR"), "{pushed}");
    assert!(reviewed.contains(warning), "{reviewed}");
    assert!(
        reviewed.contains("PR #12 likely stays on feature."),
        "{reviewed}"
    );
}

#[cfg(unix)]
#[test]
fn a_refused_rename_keeps_the_popup_open_with_each_line_of_the_error() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    let error =
        "Error: Bad input 'has space'\n\nInvalid branch name\n\nHint: Try 'has-space' instead\n";
    fs::write(stubs.path().join("rename-error"), error).unwrap();
    press_r_on(&mut workspace, "[feature]");
    clear_line(&mut workspace);
    type_text(&mut workspace, "has space");

    press(&mut workspace, &[KeyCode::Enter]);

    assert_eq!(rewords(stubs.path()), ["reword feature -F -"]);
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    let rows: Vec<&str> = popup
        .lines()
        .flat_map(|line| line.split('│'))
        .map(str::trim)
        .collect();
    for line in [
        "Error: Bad input 'has space'",
        "Invalid branch name",
        "Hint: Try 'has-space' instead",
    ] {
        assert!(rows.contains(&line), "{line}\n{popup}");
    }
}

#[cfg(unix)]
#[test]
fn the_rename_popup_keeps_the_name_on_one_line_with_no_editor() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    press_r_on(&mut workspace, "[feature]");

    chord(&mut workspace, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(&mut workspace, "x");
    let edit = chord(&mut workspace, KeyCode::Char('g'), KeyModifiers::CONTROL);

    assert_eq!(edit, AppCommand::Continue);
    let popup = right_text(&mut workspace);
    assert!(popup.contains("featurex"), "{popup}");
    assert!(popup.contains("Enter rename · Esc cancel"), "{popup}");
    assert!(!popup.contains("$EDITOR"), "{popup}");
}

#[cfg(unix)]
#[test]
fn r_is_reserved_on_an_applied_lane_or_a_commit_in_the_side_list() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    for (text, reserved) in [
        ("[feature]", true),
        ("abcd add feature", true),
        ("parked", false),
    ] {
        select_row(&mut workspace, text);
        assert_eq!(
            workspace.reserves_key(KeyCode::Char('r')),
            reserved,
            "{text}"
        );
    }

    select_row(&mut workspace, "[feature]");
    focus_main(&mut workspace);
    assert!(!workspace.reserves_key(KeyCode::Char('r')));
}

#[cfg(unix)]
#[test]
fn r_renames_nothing_in_git_mode_or_outside_the_applied_lanes() {
    let dir = fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    press_r_on(&mut git, "feature");
    assert!(!git.captures_text_input());

    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = rename_workspace(dir.path(), stubs.path(), &status);
    for text in ["parked", "(common base)"] {
        press_r_on(&mut workspace, text);
        assert!(!workspace.captures_text_input(), "{text}");
    }
}

/// The fixture in a GitButler workspace with the branches of `status`,
/// the push remote [`PUSH_REMOTE`], and the cursor in the branches. A
/// `discard`, `unapply` or `uncommit` fails with the text of
/// `remove-error` in `stubs`, or succeeds and prints the text of
/// `remove-warning`.
#[cfg(unix)]
fn remove_workspace(dir: &Path, stubs: &Path, status: &Path) -> Workspace {
    let mut workspace = gitbutler_workspace(dir, stubs, status);
    crate::cli::browse::vcs::test_support::stub_rename(stubs, PUSH_REMOTE);
    crate::cli::browse::vcs::test_support::stub_remove(stubs);
    show(&mut workspace, '2');
    workspace
}

/// Select the row that holds `text`, and press `d`.
#[cfg(unix)]
fn press_d_on(workspace: &mut Workspace, text: &str) {
    select_row(workspace, text);
    press(workspace, &[KeyCode::Char('d')]);
}

/// The `but discard`, `but unapply` and `but uncommit` rows of the open
/// popup, in order.
#[cfg(unix)]
fn removal_rows(workspace: &mut Workspace) -> Vec<String> {
    popup_rows(
        workspace,
        &["but discard ", "but unapply ", "but uncommit "],
    )
}

#[cfg(unix)]
#[test]
fn d_on_a_lane_offers_to_discard_unapply_or_uncommit_it_with_cancel_first() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);

    press_d_on(&mut workspace, "[feature]");

    assert!(workspace.captures_text_input());
    assert_eq!(
        removal_rows(&mut workspace),
        [
            "but discard feature",
            "but unapply feature",
            "but uncommit feature"
        ]
    );
    let popup = words(&right_text(&mut workspace));
    assert!(
        popup.contains("Run `but undo` before you edit files"),
        "{popup}"
    );
    let details = [
        "Delete the lane and its commits. The remote branch stays.",
        "Take the lane and its stack out of the workspace. `but apply <top>` brings it back.",
        "Delete the lane and keep its changes as uncommitted changes.",
    ];
    assert!(!details.iter().any(|d| popup.contains(d)), "{popup}");
    for detail in details {
        press(&mut workspace, &[KeyCode::Down]);
        let popup = words(&right_text(&mut workspace));
        assert!(popup.contains(detail), "{detail}\n{popup}");
    }
}

/// The `discard`, `unapply` and `uncommit` command lines that the
/// stand-in in `stubs` ran.
#[cfg(unix)]
fn removals(stubs: &Path) -> Vec<String> {
    crate::cli::browse::vcs::test_support::but_log(stubs)
        .into_iter()
        .filter(|line| {
            let verb = line.split(' ').next().unwrap_or_default();
            ["discard", "unapply", "uncommit"].contains(&verb)
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn enter_on_a_lane_choice_runs_it_on_the_lane_by_its_name() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);

    select_row(&mut workspace, "[feature]");
    for downs in 1..=3 {
        press(&mut workspace, &[KeyCode::Char('d')]);
        press(&mut workspace, &vec![KeyCode::Down; downs]);
        press(&mut workspace, &[KeyCode::Enter]);
        right_text(&mut workspace);
        assert!(!workspace.captures_text_input(), "{downs}");
    }

    assert_eq!(
        removals(stubs.path()),
        ["discard feature", "unapply feature", "uncommit feature"]
    );
}

#[cfg(unix)]
#[test]
fn d_on_a_commit_offers_to_discard_or_uncommit_it_by_its_full_id() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    let commit = TestRepo::open(dir.path()).rev("feature");

    press_d_on(&mut workspace, "abcd add feature");
    assert_eq!(
        removal_rows(&mut workspace),
        [
            format!("but discard {commit}"),
            format!("but uncommit {commit}")
        ]
    );
    for detail in [
        "Drop the commit. Commits above it rebase and can conflict.",
        "Move the changes of the commit to uncommitted changes.",
    ] {
        press(&mut workspace, &[KeyCode::Down]);
        let popup = words(&right_text(&mut workspace));
        assert!(popup.contains(detail), "{detail}\n{popup}");
    }
    press(&mut workspace, &[KeyCode::Esc]);

    for downs in 1..=2 {
        press(&mut workspace, &[KeyCode::Char('d')]);
        press(&mut workspace, &vec![KeyCode::Down; downs]);
        press(&mut workspace, &[KeyCode::Enter]);
        right_text(&mut workspace);
        assert!(!workspace.captures_text_input(), "{downs}");
    }
    assert_eq!(
        removals(stubs.path()),
        [format!("discard {commit}"), format!("uncommit {commit}")]
    );
}

#[cfg(unix)]
#[test]
fn esc_or_enter_on_cancel_closes_the_removal_popup_and_runs_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);

    for text in ["[feature]", "abcd add feature"] {
        select_row(&mut workspace, text);
        for keys in [&[KeyCode::Esc][..], &[KeyCode::Enter]] {
            press(&mut workspace, &[KeyCode::Char('d')]);
            assert!(workspace.captures_text_input(), "{text}");
            press(&mut workspace, keys);
            right_text(&mut workspace);
            assert!(!workspace.captures_text_input(), "{text} {keys:?}");
        }
    }

    assert_eq!(removals(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn d_on_a_pushed_lane_or_one_with_a_pull_request_warns_that_they_stay() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let feature = TestRepo::open(dir.path()).rev("feature");
    let lane = status_branch("fe", "feature", &[("abcd", &feature, "add feature")]);
    let status = write_status(dir.path(), &[std::slice::from_ref(&lane)]);
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    let pushed_lane = lane.replace("completelyUnpushed", "nothingToPush");
    let reviewed_lane = lane.replace(
        "\"branchStatus\"",
        "\"reviewId\": \"(#12)\", \"branchStatus\"",
    );
    let mut popup_on = |text: &str, lane: &String| {
        write_status(dir.path(), &[std::slice::from_ref(lane)]);
        press_d_on(&mut workspace, text);
        let popup = words(&right_text(&mut workspace));
        press(&mut workspace, &[KeyCode::Esc]);
        popup
    };

    let unpushed = popup_on("[feature]", &lane);
    let pushed = popup_on("abcd add feature", &pushed_lane);
    let reviewed = popup_on("[feature]", &reviewed_lane);
    write_status(dir.path(), &[]);
    press_d_on(&mut workspace, "abcd add feature");
    let unread = words(&right_text(&mut workspace));

    assert!(!unpushed.contains("stay"), "{unpushed}");
    assert!(
        pushed.contains("The remote branch fork/feature stays."),
        "{pushed}"
    );
    assert!(
        reviewed.contains("The remote branch fork/feature and PR #12 stay."),
        "{reviewed}"
    );
    assert!(
        unread.contains("Cannot read the push state: but status does not list feature"),
        "{unread}"
    );
}

#[cfg(unix)]
#[test]
fn a_removal_runs_nothing_when_the_lane_or_the_commit_changed_since_d() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let repo = TestRepo::open(dir.path());
    let feature = repo.rev("feature");
    let lane = status_branch("fe", "feature", &[("abcd", &feature, "add feature")]);
    let status = write_status(dir.path(), &[std::slice::from_ref(&lane)]);
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    let parent = repo.rev("feature~1");
    let moved = status_branch("fe", "feature", &[("abcd", &parent, "add feature")]);
    let short = &feature[..7];
    let cases = [
        (
            "[feature]",
            None,
            "but status no longer lists the lane feature.".to_string(),
        ),
        (
            "abcd add feature",
            Some(&moved),
            format!("but status no longer lists the commit {short}."),
        ),
        (
            "[feature]",
            Some(&moved),
            "The lane feature changed since the popup opened.".to_string(),
        ),
    ];

    for (text, after, message) in cases {
        write_status(dir.path(), &[std::slice::from_ref(&lane)]);
        press_d_on(&mut workspace, text);
        let stacks: Vec<&[String]> = after.map(std::slice::from_ref).into_iter().collect();
        write_status(dir.path(), &stacks);
        press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        assert!(workspace.captures_text_input(), "{text}");
        assert!(popup.contains(&message), "{message}\n{popup}");
        assert!(popup.contains("Nothing ran."), "{popup}");
        press(&mut workspace, &[KeyCode::Esc]);
    }

    assert_eq!(removals(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_refused_removal_shows_every_line_of_the_error_and_offers_no_undo() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    let commit = TestRepo::open(dir.path()).rev("feature");
    let error = "Error: Cannot uncommit commits that would result in merge conflicts\n\n\
                 Hint: Later commits depend on these changes.\n";
    fs::write(stubs.path().join("remove-error"), error).unwrap();
    press_d_on(&mut workspace, "abcd add feature");

    press(
        &mut workspace,
        &[KeyCode::Down, KeyCode::Down, KeyCode::Enter],
    );

    let popup = words(&right_text(&mut workspace));
    assert_eq!(removals(stubs.path()), [format!("uncommit {commit}")]);
    assert!(workspace.captures_text_input());
    assert!(
        popup.contains(
            "Error: Cannot uncommit commits that would result in merge conflicts \
             Hint: Later commits depend on these changes."
        ),
        "{popup}"
    );
    assert!(!popup.contains("but undo"), "{popup}");
}

#[cfg(unix)]
#[test]
fn a_removal_that_leaves_a_conflict_shows_the_warning_of_but_after_the_refresh() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    let repo = TestRepo::open(dir.path());
    let warning = "warning: this operation left 1 commit(s) conflicted: 1c3cfab. \
                   Resolve with `but resolve`, or back out with `but undo`.";
    fs::write(stubs.path().join("remove-warning"), format!("{warning}\n")).unwrap();

    for (text, run) in [
        ("u1 draft upper", format!("discard {}", repo.rev("upper~1"))),
        ("[feature]", "discard feature".to_string()),
    ] {
        press_d_on(&mut workspace, text);
        // A ref moves, so the refresh reads `but status` again.
        repo.git(&["branch", &format!("moved-{}", run.len())]);
        press(&mut workspace, &[KeyCode::Down, KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
        let after: Vec<&String> = log.iter().skip_while(|line| **line != run).collect();
        assert!(after.iter().any(|line| *line == "status"), "{log:#?}");
        assert!(workspace.captures_text_input(), "{text}");
        assert!(popup.contains(warning), "{popup}");
        assert!(popup.contains("Discard"), "{popup}");
        assert_eq!(removal_rows(&mut workspace), Vec::<String>::new());
        press(&mut workspace, &[KeyCode::Esc]);
    }
}

#[cfg(unix)]
#[test]
fn an_unapply_that_checks_out_the_last_stack_leaves_its_lanes_in_gitbutler_mode() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let repo = TestRepo::open(dir.path());
    let status = stacked_status(dir.path());
    let before = fs::read_to_string(&status).unwrap();
    let upper = status_branch(
        "up",
        "upper",
        &[
            ("u2", &repo.rev("upper"), "finish upper"),
            ("u1", &repo.rev("upper~1"), "draft upper"),
        ],
    );
    let lower = status_branch(
        "fe",
        "feature",
        &[("f1", &repo.rev("feature"), "add feature")],
    );
    write_status(dir.path(), &[&[upper, lower]]);
    let after = stubs.path().join("after-status.json");
    fs::rename(&status, &after).unwrap();
    fs::write(&status, before).unwrap();
    repo.git(&["branch", "-f", "gitbutler/workspace"]);
    repo.set_head("gitbutler/workspace");
    // What `but unapply` does when one stack is left: `but status`
    // lists that stack, and HEAD leaves `gitbutler/workspace`.
    let script = format!(
        "cp '{}' '{}'\ngit -C '{}' symbolic-ref HEAD refs/heads/upper\n",
        after.display(),
        status.display(),
        dir.path().display()
    );
    fs::write(stubs.path().join("remove-after"), script).unwrap();
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    press_d_on(&mut workspace, "[empty]");

    press(
        &mut workspace,
        &[KeyCode::Down, KeyCode::Down, KeyCode::Enter],
    );

    let branches = left_text(&mut workspace);
    assert_eq!(removals(stubs.path()), ["unapply empty"]);
    assert_eq!(repo.git(&["symbolic-ref", "HEAD"]), "refs/heads/upper");
    assert!(!workspace.captures_text_input());
    assert!(branches.contains("┊╭┄ up [upper]"), "{branches}");
    assert!(branches.contains("[feature]"), "{branches}");
    assert!(!branches.contains("[empty]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn d_does_nothing_in_git_mode_or_outside_the_applied_lanes() {
    let dir = based_fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    for text in ["shout greeting", "feature"] {
        press_d_on(&mut git, text);
        assert!(!git.captures_text_input(), "{text}");
    }

    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    for text in ["parked", "(common base)"] {
        press_d_on(&mut workspace, text);
        assert!(!workspace.captures_text_input(), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn d_is_reserved_only_on_an_applied_lane_or_its_commits_in_the_side_list() {
    let dir = fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    assert!(!git.reserves_key(KeyCode::Char('d')));

    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = remove_workspace(dir.path(), stubs.path(), &status);
    for (text, reserved) in [
        ("[feature]", true),
        ("abcd add feature", true),
        ("parked", false),
        ("(common base)", false),
    ] {
        select_row(&mut workspace, text);
        assert_eq!(
            workspace.reserves_key(KeyCode::Char('d')),
            reserved,
            "{text}"
        );
    }

    select_row(&mut workspace, "[feature]");
    focus_main(&mut workspace);
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
}

#[cfg(unix)]
#[test]
fn double_clicking_a_workspace_commit_reviews_it_in_files() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');
    let commit = row_of(&mut workspace, "abcd add feature");

    click(&mut workspace, 5, commit);
    assert!(title(&mut workspace).starts_with(" Status"));
    click(&mut workspace, 5, commit);

    let files = panel(&mut workspace, '1');
    assert!(files.contains("Commit "), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
    assert!(!files.contains("greet.rs"), "{files}");
    assert_eq!(focused_panel(&mut workspace), Some('1'));
}

#[cfg(unix)]
#[test]
fn double_clicking_a_workspace_branch_reviews_it_in_files() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    let branch = row_of(&mut workspace, "[feature]");

    click(&mut workspace, 5, branch);
    click(&mut workspace, 5, branch);

    let files = panel(&mut workspace, '1');
    assert!(files.contains("Review feature"), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(!left_text(&mut workspace).contains("[uncommitted]"));
}

/// Commit `files` on top of `branch` without touching the working tree,
/// and move `branch` to the new commit.
#[cfg(unix)]
fn commit_on(repo: &TestRepo, branch: &str, files: &[(&str, &str)], msg: &str) -> String {
    repo.commit_files_on(branch, files, msg, 400)
}

/// One `but status` branch: its CLI ID, name, and commits newest first
/// as (CLI ID, commit id, message).
#[cfg(unix)]
fn status_branch(cli_id: &str, name: &str, commits: &[(&str, &str, &str)]) -> String {
    let commits: Vec<FilesCommit> = commits
        .iter()
        .map(|&(cli_id, id, message)| (cli_id, id, message, &[][..]))
        .collect();
    status_branch_with_files(cli_id, name, &commits)
}

/// A commit of `but status -f`: its CLI ID, commit id and message, and
/// its files as (CLI ID, change type, path).
#[cfg(unix)]
type FilesCommit<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str, &'a str)]);

/// [`status_branch`], with the files of each commit as `but status -f`
/// lists them.
#[cfg(unix)]
fn status_branch_with_files(cli_id: &str, name: &str, commits: &[FilesCommit]) -> String {
    let commits: Vec<String> = commits
        .iter()
        .map(|(cli_id, id, message, files)| {
            let changes: Vec<String> = files
                .iter()
                .map(|(cli_id, kind, path)| {
                    format!(
                        r#"{{"cliId": "{cli_id}", "filePath": "{path}", "changeType": "{kind}"}}"#
                    )
                })
                .collect();
            format!(
                r#"{{"cliId": "{cli_id}", "commitId": "{id}",
                  "createdAt": "1970-01-01T00:06:40+00:00", "message": "{message}",
                  "authorName": "Ada Lovelace", "authorEmail": "ada@example.com",
                  "changes": [{}]}}"#,
                changes.join(",")
            )
        })
        .collect();
    format!(
        r#"{{"cliId": "{cli_id}", "name": "{name}", "branchStatus": "completelyUnpushed",
            "commits": [{}]}}"#,
        commits.join(",")
    )
}

/// The fixture repo in a GitButler workspace with two stacks: `upper`
/// (two commits: add `upper.rs`, then rewrite it) on `feature` (adds
/// `feature.rs`), and `empty` with no commits. `parked` is unapplied.
#[cfg(unix)]
fn stacked_status(dir: &Path) -> std::path::PathBuf {
    let repo = TestRepo::open(dir);
    let feature = repo.rev("feature");
    repo.git(&["branch", "upper", &feature]);
    let draft = commit_on(&repo, "upper", &[("upper.rs", "draft\n")], "draft upper");
    let last = commit_on(
        &repo,
        "upper",
        &[("upper.rs", "final\n"), ("upper.md", "# Upper\n")],
        "finish upper",
    );
    let upper = status_branch_with_files(
        "up",
        "upper",
        &[
            ("u2", &last, "finish upper", UPPER_FILES),
            ("u1", &draft, "draft upper", DRAFT_FILES),
        ],
    );
    let lower = feature_lane(&feature);
    let empty = status_branch("em", "empty", &[]);
    write_status(dir, &[&[upper, lower], &[empty]])
}

/// The files of `finish upper` and of `draft upper`, as `but status -f`
/// lists them.
#[cfg(unix)]
const UPPER_FILES: &[(&str, &str, &str)] = &[
    ("u2:um", "added", "upper.md"),
    ("u2:ur", "modified", "upper.rs"),
];
#[cfg(unix)]
const DRAFT_FILES: &[(&str, &str, &str)] = &[("u1:ur", "added", "upper.rs")];

/// The `feature` lane of [`stacked_status`]: `f1` at `feature` adds
/// `feature.rs`.
#[cfg(unix)]
fn feature_lane(feature: &str) -> String {
    let files = &[("f1:fe", "added", "feature.rs")][..];
    status_branch_with_files("fe", "feature", &[("f1", feature, "add feature", files)])
}

/// A workspace on the stacked fixture with the Workspace panel focused
/// on `upper`, its first row.
#[cfg(unix)]
fn stacked_workspace(dir: &Path, stubs: &Path) -> Workspace {
    let status = stacked_status(dir);
    let mut workspace = gitbutler_workspace(dir, stubs, &status);
    show(&mut workspace, '2');
    workspace
}

#[cfg(unix)]
#[test]
fn enter_on_a_stacked_branch_reviews_its_own_commits_in_files() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    press(&mut workspace, &[KeyCode::Enter]);

    let files = panel(&mut workspace, '1');
    assert!(files.contains("Review upper"), "{files}");
    assert!(files.contains("upper.rs"), "{files}");
    assert!(!files.contains("feature.rs"), "{files}");
    assert!(!files.contains("greet.rs"), "{files}");
    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert!(files.contains("upper.md"), "{files}");
    let rows = panel_lines(&mut workspace, '1');
    assert!(rows[0].contains("upper · 2 commits"), "{rows:#?}");

    let header = right_text(&mut workspace);
    let at = |text: &str| header.find(text);
    assert!(at("finish upper") < at("draft upper"), "{header}");
    assert!(at("draft upper").is_some(), "{header}");
    assert_eq!(at("add feature"), None, "{header}");

    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Char('j')]);
    let right = right_text(&mut workspace);
    assert!(right.contains("final"), "{right}");
    assert!(!right.contains("draft"), "{right}");
}

#[cfg(unix)]
#[test]
fn enter_on_a_lower_branch_reviews_only_its_commits() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    let to_feature = [KeyCode::Char('j'); 3];
    press(&mut workspace, &to_feature);
    press(&mut workspace, &[KeyCode::Enter]);

    let files = panel(&mut workspace, '1');
    assert!(files.contains("Review feature"), "{files}");
    assert!(files.contains("feature.rs"), "{files}");
    assert!(!files.contains("upper.rs"), "{files}");
}

#[cfg(unix)]
#[test]
fn a_review_keeps_its_comments_until_esc_brings_back_the_working_tree() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Enter]);
    panel(&mut workspace, '1');

    // Staging and discarding do nothing to a review.
    press(&mut workspace, &[KeyCode::Char(' '), KeyCode::Char('d')]);
    assert!(panel(&mut workspace, '1').contains("Review upper"));

    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);
    right_text(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Char('c')]);
    for ch in "why final".chars() {
        press(&mut workspace, &[KeyCode::Char(ch)]);
    }
    press(&mut workspace, &[KeyCode::Enter]);
    let copied =
        |workspace: &mut Workspace| match workspace.handle_key(KeyCode::Char('y'), PANE_HEIGHT) {
            crate::cli::browse::mode::AppCommand::CopyToClipboard(text) => text,
            other => panic!("expected a copy, got {other:?}"),
        };
    assert!(copied(&mut workspace).contains("why final"));

    press(&mut workspace, &[KeyCode::Esc, KeyCode::Esc]);
    assert!(title(&mut workspace).starts_with(" Status"));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    show(&mut workspace, '1');
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
}

#[cfg(unix)]
#[test]
fn enter_on_an_empty_branch_does_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    let to_empty = [KeyCode::Char('j'); 5];
    press(&mut workspace, &to_empty);
    assert!(left_text(&mut workspace).contains("[empty]"));
    press(&mut workspace, &[KeyCode::Enter]);

    assert!(title(&mut workspace).starts_with(" Status"));
    assert_eq!(focused_panel(&mut workspace), Some('2'));
}

#[cfg(unix)]
#[test]
fn enter_on_an_unapplied_branch_lists_its_commits() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    press(&mut workspace, &[KeyCode::Char('G'), KeyCode::Enter]);

    assert!(title(&mut workspace).starts_with(" Commits (parked)"));
}

#[cfg(unix)]
#[test]
fn a_gitbutler_branch_log_stops_at_the_base() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    // [feature]: its own commit, then the base it rests on.
    press(&mut workspace, &[KeyCode::Char('j'); 3]);
    let log = right_text(&mut workspace);

    assert!(log.contains("add feature"), "{log}");
    assert!(!log.contains("add greeting"), "{log}");
}

/// The URL of PR #31 in `but-branch-show-review.json`.
#[cfg(unix)]
const PR_URL: &str = "https://github.com/juanibiapina/deltoids/pull/31";

/// [`reviewing_workspace`] once the review of PR #31 is in, with URLs
/// that open with `opener`. The returned directory holds the stubbed
/// `but`; keep it alive.
#[cfg(unix)]
fn pull_request_workspace(dir: &Path, opener: &Path) -> (Workspace, tempfile::TempDir) {
    let (mut workspace, but) = reviewing_workspace(dir);
    open_urls_with(&mut workspace, opener);
    main_view_on_the_reviewed_lane(&mut workspace);
    (workspace, but)
}

/// Open URLs in `workspace` with `opener`.
#[cfg(unix)]
fn open_urls_with(workspace: &mut Workspace, opener: &Path) {
    let branches = workspace.status.branches_mut().unwrap();
    branches.open_urls_with(opener.as_os_str().to_os_string());
}

/// Select the row that holds `text`, and press `o`.
#[cfg(unix)]
fn press_o_on(workspace: &mut Workspace, text: &str) {
    select_row(workspace, text);
    press(workspace, &[KeyCode::Char('o')]);
}

#[cfg(unix)]
#[test]
fn o_on_a_lane_opens_its_pull_request_in_the_browser() {
    use crate::cli::browse::vcs::test_support::{opened, stub_opener};
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = stub_opener(stubs.path());
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");

    assert_eq!(opened(stubs.path(), 1), [format!("[{PR_URL}]")]);
    assert!(!workspace.captures_text_input());
}

#[cfg(unix)]
#[test]
fn an_opener_that_cannot_start_shows_why_in_a_popup() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let missing = stubs.path().join("no-opener");
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &missing);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");

    assert!(workspace.captures_text_input());
    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("Cannot start "), "{popup}");
    assert!(popup.contains("No such file or directory"), "{popup}");
    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!workspace.captures_text_input());
}

/// Run the background work of `workspace` until a popup opens or 5
/// seconds pass. Whether a popup opened.
#[cfg(unix)]
fn popup_opens(workspace: &mut Workspace) -> bool {
    popup_opens_within(workspace, std::time::Duration::from_secs(5))
}

/// [`popup_opens`], with `wait` in place of 5 seconds.
#[cfg(unix)]
fn popup_opens_within(workspace: &mut Workspace, wait: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < wait {
        workspace.background(true);
        if workspace.captures_text_input() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[cfg(unix)]
#[test]
fn an_opener_that_fails_shows_each_line_of_its_error_in_a_popup() {
    use crate::cli::browse::vcs::test_support::stub_opener_exiting;
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let stderr = "LSOpenURLsWithRole() failed with error -10810\n\nfor the URL\n";
    let opener = stub_opener_exiting(stubs.path(), stderr, 1);
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");

    assert!(popup_opens(&mut workspace));
    let popup = right_text(&mut workspace);
    assert!(
        popup.contains("Open the PR of fix-tui-terminal-query"),
        "{popup}"
    );
    assert!(
        popup.contains("LSOpenURLsWithRole() failed with error -10810"),
        "{popup}"
    );
    assert!(popup.contains("for the URL"), "{popup}");
}

#[cfg(unix)]
#[test]
fn an_opener_failure_shows_while_a_child_of_the_opener_still_runs() {
    use crate::cli::browse::vcs::test_support::stub_opener_leaving_a_child;
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = stub_opener_leaving_a_child(stubs.path(), "no browser found\n");
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");

    assert!(popup_opens(&mut workspace));
    let popup = right_text(&mut workspace);
    assert!(popup.contains("no browser found"), "{popup}");
}

#[cfg(unix)]
#[test]
fn an_opener_failure_waits_until_the_open_popup_closes() {
    use crate::cli::browse::vcs::test_support::stub_opener_failing_late;
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = stub_opener_failing_late(stubs.path(), "no browser found\n");
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);
    press_o_on(&mut workspace, "[fix-tui-terminal-query]");
    press(&mut workspace, &[KeyCode::Char('m')]);

    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(2500) {
        workspace.background(true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Land or move"), "{popup}");
    assert!(!popup.contains("no browser found"), "{popup}");

    press(&mut workspace, &[KeyCode::Esc]);
    assert!(popup_opens(&mut workspace));
    let popup = right_text(&mut workspace);
    assert!(popup.contains("no browser found"), "{popup}");
}

#[cfg(unix)]
#[test]
fn an_opener_that_fails_with_no_message_shows_its_exit_status() {
    use crate::cli::browse::vcs::test_support::stub_opener_exiting;
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = stub_opener_exiting(stubs.path(), "", 3);
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");

    assert!(popup_opens(&mut workspace));
    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("failed with exit status: 3"), "{popup}");
}

#[cfg(unix)]
#[test]
fn an_opener_that_succeeds_with_a_warning_shows_no_popup() {
    use crate::cli::browse::vcs::test_support::{opened, stub_opener_exiting};
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = stub_opener_exiting(stubs.path(), "a warning\n", 0);
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "[fix-tui-terminal-query]");
    assert_eq!(opened(stubs.path(), 1), ["ended"]);

    let wait = std::time::Duration::from_millis(500);
    assert!(
        !popup_opens_within(&mut workspace, wait),
        "{}",
        right_text(&mut workspace)
    );
}

/// An opener that cannot start, in `stubs`: an `o` that acts shows a
/// popup at once.
#[cfg(unix)]
fn missing_opener(stubs: &Path) -> std::path::PathBuf {
    stubs.join("no-opener")
}

#[cfg(unix)]
#[test]
fn o_on_a_commit_of_a_lane_with_a_pull_request_does_nothing() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = missing_opener(stubs.path());
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);

    press_o_on(&mut workspace, "Note the TUI color query fix");

    assert!(
        !workspace.captures_text_input(),
        "{}",
        right_text(&mut workspace)
    );
}

#[cfg(unix)]
#[test]
fn o_beats_a_custom_command_only_on_a_lane_with_the_url_of_a_pull_request() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let opener = missing_opener(stubs.path());
    let (mut workspace, _but) = pull_request_workspace(dir.path(), &opener);
    let reserved = |workspace: &mut Workspace, text: &str| {
        select_row(workspace, text);
        workspace.reserves_key(KeyCode::Char('o'))
    };

    assert!(reserved(&mut workspace, "[fix-tui-terminal-query]"));
    assert!(!reserved(&mut workspace, "Note the TUI color query fix"));
    assert!(!reserved(&mut workspace, "[feat-tui-repo-config]"));
}

#[cfg(unix)]
#[test]
fn o_does_nothing_on_a_lane_without_the_url_of_a_pull_request() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    // `but status` gives the number of the PR, and no URL.
    let status = but_fixture("but-status-review.json");
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    open_urls_with(&mut workspace, &missing_opener(stubs.path()));
    show(&mut workspace, '2');

    for lane in ["[feat-tui-repo-config]", "[fix-tui-terminal-query] #31"] {
        press_o_on(&mut workspace, lane);
        assert!(!workspace.captures_text_input(), "{lane}");
    }
}

/// The rows of the `upper` stack in the branches section, from its top
/// lane to the `├╯` that closes it.
#[cfg(unix)]
fn upper_stack(workspace: &mut Workspace) -> Vec<String> {
    let lines = panel_lines(workspace, '2');
    let top = lines.iter().position(|l| l.ends_with("[upper]"));
    let top = top.unwrap_or_else(|| panic!("{lines:#?}"));
    let end = top + lines[top..].iter().position(|l| l == "├╯").unwrap();
    lines[top..=end].to_vec()
}

#[cfg(unix)]
#[test]
fn z_lists_the_files_of_each_commit_below_it_as_but_status_f_does() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    assert_eq!(upper_stack(&mut workspace).len(), 7);

    press(&mut workspace, &[KeyCode::Char('z')]);

    assert_eq!(
        upper_stack(&mut workspace),
        [
            "┊╭┄ up [upper]",
            "┊●   u2 finish upper",
            "┊│     u2:um A upper.md",
            "┊│     u2:ur M upper.rs",
            "┊●   u1 draft upper",
            "┊│     u1:ur A upper.rs",
            "┊│",
            "┊├┄ fe [feature]",
            "┊●   f1 add feature",
            "┊│     f1:fe A feature.rs",
            "├╯",
        ]
    );
}

#[cfg(unix)]
#[test]
fn z_reads_the_files_of_every_commit_with_one_but_status_f() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    press(&mut workspace, &[KeyCode::Char('z')]);
    upper_stack(&mut workspace);

    let reads = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    let reads = reads.iter().filter(|line| *line == "status -f").count();
    assert_eq!(reads, 1);
}

#[cfg(unix)]
#[test]
fn a_second_z_hides_the_files_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    let hidden = upper_stack(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('z')]);
    assert_ne!(upper_stack(&mut workspace), hidden);

    press(&mut workspace, &[KeyCode::Char('z')]);

    assert_eq!(upper_stack(&mut workspace), hidden);
}

#[cfg(unix)]
#[test]
fn the_title_row_says_files_while_the_files_show() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    assert!(!title(&mut workspace).contains("files"));

    press(&mut workspace, &[KeyCode::Char('z')]);
    assert!(title(&mut workspace).contains(" files "));
    let commit = row_of(&mut workspace, "u2 finish upper");
    click(&mut workspace, 5, commit);
    let title = title(&mut workspace);

    assert!(title.contains(" files Ada Lovelace"), "{title}");
}

#[cfg(unix)]
#[test]
fn a_reload_keeps_the_files_shown_and_lists_those_of_a_new_commit() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Char('z')]);
    assert_eq!(upper_stack(&mut workspace).len(), 11);

    let repo = TestRepo::open(dir.path());
    let later = commit_on(&repo, "upper", &[("later.rs", "later\n")], "add later");
    let (last, draft) = (repo.rev("upper~1"), repo.rev("upper~2"));
    let later_files = &[("u3:la", "added", "later.rs")][..];
    let commits = [
        ("u3", later.as_str(), "add later", later_files),
        ("u2", &last, "finish upper", UPPER_FILES),
        ("u1", &draft, "draft upper", DRAFT_FILES),
    ];
    let upper = status_branch_with_files("up", "upper", &commits);
    let lower = feature_lane(&repo.rev("feature"));
    write_status(
        dir.path(),
        &[&[upper, lower], &[status_branch("em", "empty", &[])]],
    );
    reload(&mut workspace);

    let rows = upper_stack(&mut workspace);
    assert_eq!(
        rows[1..6],
        [
            "┊●   u3 add later",
            "┊│     u3:la A later.rs",
            "┊●   u2 finish upper",
            "┊│     u2:um A upper.md",
            "┊│     u2:ur M upper.rs",
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_reload_shows_the_file_ids_of_the_latest_but_status_f() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Char('z')]);
    upper_stack(&mut workspace);

    // New commits move a ref, and GitButler lengthens the CLI ID of
    // `finish upper`, and so the IDs of its files.
    let repo = TestRepo::open(dir.path());
    repo.git(&["branch", "newer", "feature"]);
    let (last, draft) = (repo.rev("upper"), repo.rev("upper~1"));
    let longer = &[
        ("u2x:um", "added", "upper.md"),
        ("u2x:ur", "modified", "upper.rs"),
    ][..];
    let commits = [
        ("u2x", last.as_str(), "finish upper", longer),
        ("u1", &draft, "draft upper", DRAFT_FILES),
    ];
    let upper = status_branch_with_files("up", "upper", &commits);
    let lower = feature_lane(&repo.rev("feature"));
    let empty = status_branch("em", "empty", &[]);
    write_status(dir.path(), &[&[upper, lower], &[empty]]);
    reload(&mut workspace);

    assert_eq!(
        upper_stack(&mut workspace)[1..4],
        [
            "┊●   u2x finish upper",
            "┊│     u2x:um A upper.md",
            "┊│     u2x:ur M upper.rs",
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_reload_keeps_the_files_on_screen_while_it_reads_them_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Char('z')]);
    upper_stack(&mut workspace);

    reload(&mut workspace);
    let frame = crate::cli::browse::test_screen::draw(&mut workspace);

    let text: String = frame.content().iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains("u2:um A upper.md"), "{text}");
    assert!(!text.contains("Loading"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_reload_after_a_failed_read_of_the_files_lists_them() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    stub_failing_file_reads(stubs.path());
    fs::write(stubs.path().join("fail-file-reads"), "").unwrap();
    press(&mut workspace, &[KeyCode::Char('z')]);
    upper_stack(&mut workspace);

    fs::remove_file(stubs.path().join("fail-file-reads")).unwrap();
    reload(&mut workspace);

    assert_eq!(
        upper_stack(&mut workspace)[1..4],
        [
            "┊●   u2 finish upper",
            "┊│     u2:um A upper.md",
            "┊│     u2:ur M upper.rs",
        ]
    );
}

/// [`stacked_workspace`] with the files shown and the row of `path`
/// under `finish upper` selected.
#[cfg(unix)]
fn on_file_row(dir: &Path, stubs: &Path, path: &str) -> Workspace {
    let mut workspace = stacked_workspace(dir, stubs);
    press(&mut workspace, &[KeyCode::Char('z')]);
    let row = row_of(&mut workspace, &format!(" {path}"));
    click(&mut workspace, 5, row);
    workspace
}

#[cfg(unix)]
#[test]
fn enter_on_a_file_row_reviews_its_commit() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = on_file_row(dir.path(), stubs.path(), "upper.md");

    press(&mut workspace, &[KeyCode::Enter]);

    let files = panel(&mut workspace, '1');
    assert!(files.contains("Commit "), "{files}");
    assert!(files.contains("upper.md"), "{files}");
    assert!(!files.contains("feature.rs"), "{files}");
}

#[cfg(unix)]
#[test]
fn a_file_row_previews_the_diff_of_its_commit() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = on_file_row(dir.path(), stubs.path(), "upper.md");

    let main = right_text(&mut workspace);

    assert!(main.contains("# Upper"), "{main}");
}

#[cfg(unix)]
#[test]
fn m_r_d_and_o_do_nothing_on_a_file_row() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = on_file_row(dir.path(), stubs.path(), "upper.md");

    for key in ['m', 'r', 'd', 'o'] {
        assert!(!workspace.reserves_key(KeyCode::Char(key)), "{key}");
        press(&mut workspace, &[KeyCode::Char(key)]);
        assert!(!workspace.captures_text_input(), "{key}");
    }
}

/// A struct and its impl. An edit in `increment` shows `increment`
/// alone, and `z` widens it to the whole impl, with `new`.
#[cfg(unix)]
const COUNTER: &str = "struct Counter {
    value: i32,
}

impl Counter {
    fn new() -> Self {
        Counter { value: 0 }
    }

    fn increment(&mut self) {
        self.value += 1;
    }
}
";

/// The files of `c2` and `c1` in [`counter_workspace`].
#[cfg(unix)]
const COUNT_EDIT: &[(&str, &str, &str)] = &[("c2:co", "modified", "count.rs")];
#[cfg(unix)]
const COUNT_ADD: &[(&str, &str, &str)] = &[("c1:co", "added", "count.rs")];

/// The fixture in a GitButler workspace with one lane, `count`, whose
/// newest commit `c2` edits `increment` in [`COUNTER`], and the files
/// shown.
#[cfg(unix)]
fn counter_workspace(dir: &Path, stubs: &Path) -> Workspace {
    let repo = TestRepo::open(dir);
    repo.git(&["branch", "count", &repo.rev("feature")]);
    let first = commit_on(&repo, "count", &[("count.rs", COUNTER)], "add counter");
    let edited = COUNTER.replace("+= 1", "+= 2");
    let second = commit_on(&repo, "count", &[("count.rs", &edited)], "count by two");
    let commits = [
        ("c2", second.as_str(), "count by two", COUNT_EDIT),
        ("c1", &first, "add counter", COUNT_ADD),
    ];
    let lane = status_branch_with_files("co", "count", &commits);
    let status = write_status(dir, &[&[lane]]);
    let mut workspace = gitbutler_workspace(dir, stubs, &status);
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('z')]);
    workspace
}

#[cfg(unix)]
#[test]
fn z_with_focus_on_the_diff_of_a_commit_or_its_file_still_expands_the_hunk() {
    for row in ["c2 count by two", " count.rs"] {
        let dir = fixture();
        let stubs = tempfile::tempdir().unwrap();
        let mut workspace = counter_workspace(dir.path(), stubs.path());
        let at = row_of(&mut workspace, row);
        click(&mut workspace, 5, at);
        focus_main(&mut workspace);
        press(&mut workspace, &[KeyCode::Char('j'); 20]);
        let before = right_text(&mut workspace);
        assert!(before.contains("+= 2"), "{row}:\n{before}");
        assert!(!before.contains("Counter { value: 0 }"), "{row}:\n{before}");

        press(&mut workspace, &[KeyCode::Char('z')]);

        let main = right_text(&mut workspace);
        assert!(main.contains("Counter { value: 0 }"), "{row}:\n{main}");
    }
}

#[cfg(unix)]
#[test]
fn z_in_the_changes_section_still_expands_the_hunks_and_shows_no_files() {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    commit(
        dir.path(),
        &repo,
        &[("count.rs", COUNTER)],
        "add counter",
        350,
    );
    let edited = COUNTER.replace("+= 1", "+= 2");
    fs::write(dir.path().join("count.rs"), &edited).unwrap();
    repo.blob(edited.as_bytes());
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '1');
    assert!(!right_text(&mut workspace).contains("Counter { value: 0 }"));

    press(&mut workspace, &[KeyCode::Char('z')]);

    let main = right_text(&mut workspace);
    assert!(main.contains("Counter { value: 0 }"), "{main}");
    assert!(!title(&mut workspace).contains(" files "));
}

#[test]
fn z_lists_no_files_in_git_mode() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');
    let before = panel_lines(&mut workspace, '2');

    press(&mut workspace, &[KeyCode::Char('z')]);

    assert_eq!(panel_lines(&mut workspace, '2'), before);
}

#[cfg(unix)]
#[test]
fn z_beats_a_custom_command_only_where_it_toggles_the_files() {
    let dir = fixture();
    let mut git = workspace(dir.path());
    show(&mut git, '2');
    assert!(!git.reserves_key(KeyCode::Char('z')));

    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    press(&mut workspace, &[KeyCode::Char('z')]);
    for text in ["[upper]", "u2 finish upper", " upper.md", "parked"] {
        let row = row_of(&mut workspace, text);
        click(&mut workspace, 5, row);
        assert!(workspace.reserves_key(KeyCode::Char('z')), "{text}");
    }

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(!workspace.reserves_key(KeyCode::Char('z')), "commit list");
    press(&mut workspace, &[KeyCode::Esc]);
    focus_main(&mut workspace);
    assert!(!workspace.reserves_key(KeyCode::Char('z')), "main view");
    show(&mut workspace, '1');
    assert!(!workspace.reserves_key(KeyCode::Char('z')), "changes");
}

#[cfg(unix)]
#[test]
fn a_commit_preview_reads_like_git_show() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());

    press(&mut workspace, &[KeyCode::Char('j')]);
    // The border names the file under the cursor; read the body below it.
    let screen = right_text(&mut workspace);
    let preview = screen
        .split_once('\n')
        .map_or("", |(_, body)| body)
        .to_string();

    let at = |text: &str| {
        preview.find(text).unwrap_or_else(|| {
            panic!(
                "no {text:?} in:
{preview}"
            )
        })
    };
    assert!(at("commit ") < at("Author: Ada Lovelace <ada@example.com>"));
    assert!(at("Date:   ") < at("    finish upper"));
    assert!(at("    finish upper") < at("upper.md"));
    assert!(at("upper.md") < at("upper.rs"));
}

/// [`fixture`] with `origin/main` at `main`'s first commit, so `main`
/// has one commit of its own past its base.
fn based_fixture() -> tempfile::TempDir {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    let first = repo.rev("main~1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &first]);
    dir
}

#[test]
fn a_git_branch_with_a_base_reads_like_but_status() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    let repo = TestRepo::open(dir.path());
    let shout = repo.rev("main")[..7].to_string();
    let base = repo.rev("main~1")[..7].to_string();

    let lines = panel_lines(&mut workspace, '1');

    let stack = lines.iter().position(|l| l.starts_with("┊╭┄")).unwrap();
    assert_eq!(lines[stack], "┊╭┄ [main]", "{lines:#?}");
    assert_eq!(lines[stack + 1], format!("┊●   {shout} shout greeting"));
    assert_eq!(lines[stack + 2], "├╯");
    assert!(
        lines[stack + 4].starts_with(&format!("┴ {base} (common base, origin/main)")),
        "{lines:#?}"
    );
    assert_eq!(lines[stack + 6], "branches");
    assert!(lines[stack + 7].ends_with("  feature"), "{lines:#?}");
}

#[test]
fn enter_on_a_git_branch_with_a_base_reviews_its_commits() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("shout greeting"));

    press(&mut workspace, &[KeyCode::Enter]);

    let review = panel(&mut workspace, '1');
    assert!(review.contains("Review main"), "{review}");
    assert!(review.contains("greet.rs"), "{review}");
}

#[cfg(unix)]
#[test]
fn enter_on_the_base_lists_its_commits_and_enter_reviews_one() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    let base = TestRepo::open(dir.path()).rev("main~1")[..7].to_string();

    select_row(&mut workspace, "(common base");
    let log = right_text(&mut workspace);
    assert!(log.contains("add greeting"), "{log}");
    assert!(!log.contains("shout greeting"), "{log}");

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (origin/main)"));

    press(&mut workspace, &[KeyCode::Enter]);
    let files = panel(&mut workspace, '1');
    assert!(files.contains(&format!("Commit {base}")), "{files}");
    assert!(files.contains("greet.rs"), "{files}");

    esc(&mut workspace);
    assert!(title(&mut workspace).starts_with(" Commits (origin/main)"));
    esc(&mut workspace);
    assert!(title(&mut workspace).starts_with(" Status"));
    let log = right_text(&mut workspace);
    assert!(log.contains("add greeting"), "{log}");
    assert!(!log.contains("shout greeting"), "{log}");
}

/// Put the cursor on the first left row that contains `label`.
#[cfg(unix)]
fn select_row(workspace: &mut Workspace, label: &str) {
    let row = row_of(workspace, label);
    click(workspace, 5, row);
}

/// Put the cursor on the branch row named `name`, outside the stacks.
#[cfg(unix)]
fn select_branch_row(workspace: &mut Workspace, name: &str) {
    let rows = left_rows(workspace);
    let row = rows
        .iter()
        .position(|row| row.trim_end().ends_with(&format!(" {name}")))
        .unwrap_or_else(|| panic!("no branch {name:?}:\n{}", rows.join("\n")));
    click(workspace, 5, row as u16);
}

#[cfg(unix)]
#[test]
fn the_base_and_a_branch_named_like_its_target_keep_their_own_logs() {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    repo.git(&["checkout", "-q", "-f", "feature"]);
    let mut workspace = workspace(dir.path());
    let base_log = |workspace: &mut Workspace| {
        let log = right_text(workspace);
        assert!(log.contains("add greeting"), "{log}");
        assert!(!log.contains("shout greeting"), "{log}");
    };

    select_row(&mut workspace, "(common base, main)");
    base_log(&mut workspace);
    select_branch_row(&mut workspace, "main");
    assert!(right_text(&mut workspace).contains("shout greeting"));
    select_row(&mut workspace, "(common base, main)");
    base_log(&mut workspace);

    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (main)"));
    assert!(!left_text(&mut workspace).contains("shout greeting"));
    esc(&mut workspace);
    select_branch_row(&mut workspace, "main");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (main)"));
    assert!(left_text(&mut workspace).contains("shout greeting"));

    esc(&mut workspace);
    select_row(&mut workspace, "(common base, main)");
    commit(dir.path(), &repo, &[("more.rs", "")], "more feature", 500);
    reload(&mut workspace);
    assert!(left_text(&mut workspace).contains("more feature"));
    base_log(&mut workspace);
}

#[cfg(unix)]
#[test]
fn an_open_base_list_follows_the_target_when_it_moves() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    select_row(&mut workspace, "(common base");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(!left_text(&mut workspace).contains("shout greeting"));

    let repo = TestRepo::open(dir.path());
    let main = repo.rev("main");
    repo.git(&["update-ref", "refs/remotes/origin/main", &main]);
    reload(&mut workspace);

    assert!(title(&mut workspace).starts_with(" Commits (origin/main)"));
    assert!(left_text(&mut workspace).contains("shout greeting"));
}

#[cfg(unix)]
#[test]
fn an_open_base_list_takes_the_name_of_a_new_target() {
    let dir = fixture();
    let repo = TestRepo::open(dir.path());
    repo.git(&["checkout", "-q", "-f", "feature"]);
    let mut workspace = workspace(dir.path());
    select_row(&mut workspace, "(common base, main)");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (main)"));

    let first = repo.rev("main~1");
    repo.git(&["update-ref", "refs/remotes/origin/main", &first]);
    reload(&mut workspace);

    assert!(title(&mut workspace).starts_with(" Commits (origin/main)"));
}

#[test]
fn reviewed_marks_outlive_the_commit_review_they_were_made_in() {
    let dir = clean_fixture();
    let mut workspace = workspace(dir.path());
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Char('v')]);
    assert!(
        title(&mut workspace).contains("✓ 1"),
        "{}",
        title(&mut workspace)
    );

    press(
        &mut workspace,
        &[KeyCode::Esc, KeyCode::Enter, KeyCode::Enter],
    );
    let rows = panel(&mut workspace, '1');
    assert!(rows.contains("Commit "), "{rows}");
    assert!(!rows.contains("greet.rs"), "{rows}");
    assert!(
        title(&mut workspace).contains("✓ 1"),
        "{}",
        title(&mut workspace)
    );
}

#[test]
fn a_file_reviewed_in_the_working_tree_stays_reviewed_in_its_commit() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    assert!(panel(&mut workspace, '1').contains("greet.rs"));
    press(&mut workspace, &[KeyCode::Char('v')]);
    assert!(!panel(&mut workspace, '1').contains("greet.rs"));

    TestRepo::open(dir.path()).commit_at("say hi", 400);
    reload(&mut workspace);
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    let rows = panel(&mut workspace, '1');
    assert!(rows.contains("say hi"), "{rows}");
    assert!(!rows.contains("greet.rs"), "{rows}");
}

#[cfg(unix)]
#[test]
fn the_wheel_over_a_lane_view_scrolls_it_one_line() {
    let dir = fixture();
    let (mut workspace, _stubs) = reviewing_workspace_with_a_long_pr(dir.path());
    let top = main_view_on_the_reviewed_lane(&mut workspace);
    let wheel = |workspace: &mut Workspace, kind| {
        workspace.handle_mouse(
            MouseEvent::new(kind, RIGHT, 5, KeyModifiers::NONE),
            PANE_HEIGHT,
        );
    };

    wheel(&mut workspace, MouseEventKind::ScrollDown);
    let down = main_view_body(&mut workspace);
    wheel(&mut workspace, MouseEventKind::ScrollUp);
    let back = main_view_body(&mut workspace);

    assert_eq!(down[0], top[1], "{down:#?}");
    assert_eq!(back[0], top[0], "{back:#?}");
}

#[test]
fn a_new_commit_changes_the_refresh_state_of_the_workspace() {
    let dir = fixture();
    let workspace = workspace(dir.path());
    let before = workspace.change_state(false);
    TestRepo::open(dir.path()).commit_at("say hi", 400);
    assert_ne!(workspace.change_state(false), before);
}

#[test]
fn with_the_tree_scanned_an_edit_changes_the_refresh_state_of_the_workspace() {
    let dir = fixture();
    let workspace = workspace(dir.path());
    let before = workspace.change_state(true);
    edit_unstaged(dir.path());
    assert_ne!(workspace.change_state(true), before);
}
