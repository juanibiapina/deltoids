use std::fs;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use deltoids::Theme;

use super::Workspace;
use crate::cli::browse::files::FilesMode;
use crate::cli::browse::mode::{AppCommand, Mode, Viewport};
use crate::cli::browse::test_screen::{
    LEFT, PANE_HEIGHT, RIGHT, draw, left_focused, left_text, right_focused, right_text, screen,
};
use crate::cli::browse::vcs::Backend;
#[cfg(unix)]
use crate::cli::browse::vcs::test_support::{adopt, fixture as but_fixture, stub_but};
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
/// view, then `g` to the top for the changes, or `j` past the last
/// change onto the first branch.
fn show(workspace: &mut Workspace, n: char) {
    if right_focused(workspace) {
        press(workspace, &[KeyCode::Esc]);
    }
    if current_tab(workspace) != n && n == '1' {
        press(workspace, &[KeyCode::Char('g')]);
    }
    for _ in 0..20 {
        if current_tab(workspace) == n {
            return;
        }
        press(workspace, &[KeyCode::Char('j')]);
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

fn wheel(workspace: &mut Workspace, kind: MouseEventKind, row: u16) {
    workspace.handle_mouse(
        MouseEvent::new(kind, 10, row, KeyModifiers::NONE),
        PANE_HEIGHT,
    );
}

/// How many separate scrollbar thumbs the left column draws, in the
/// divider column beside it.
fn scrollbar_thumbs(workspace: &mut Workspace) -> usize {
    let thumb: Vec<bool> = screen(workspace)
        .iter()
        .map(|row| row.chars().nth(LEFT as usize - 1) == Some('▐'))
        .collect();
    let starts = thumb.windows(2).filter(|pair| !pair[0] && pair[1]).count();
    starts + usize::from(thumb[0])
}

/// [`fixture`] with `count` more staged files, `f00.rs` on.
fn fixture_with_files(count: usize) -> tempfile::TempDir {
    let dir = fixture();
    for n in 0..count {
        fs::write(dir.path().join(format!("f{n:02}.rs")), "fn f() {}\n").unwrap();
    }
    TestRepo::open(dir.path()).stage_all();
    dir
}

#[test]
fn the_status_panel_scrolls_as_one_list() {
    let dir = fixture_with_files(30);
    let mut workspace = workspace(dir.path());
    let header = "╭┄ [uncommitted]";

    let rows = left_rows(&mut workspace);
    assert!(rows[2].contains(header), "{rows:#?}");

    press(&mut workspace, &[KeyCode::Char('G')]);
    let rows = left_rows(&mut workspace);
    assert!(!rows.iter().any(|row| row.contains(header)), "{rows:#?}");
    assert!(rows.last().unwrap().contains("feature"), "{rows:#?}");
    let last_file = row_of(&mut workspace, "greet.rs") as usize;
    assert_eq!(rows[last_file + 1].trim(), "┊", "{rows:#?}");
    assert_eq!(rows[last_file + 2].trim(), "branches", "{rows:#?}");
    assert!(rows[last_file + 3].contains("main"), "{rows:#?}");
    assert_eq!(scrollbar_thumbs(&mut workspace), 1);

    press(&mut workspace, &[KeyCode::Char('g')]);
    let rows = left_rows(&mut workspace);
    assert!(rows[2].contains(header), "{rows:#?}");
}

#[test]
fn the_wheel_crosses_into_the_branches_and_back() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    let greet = row_of(&mut workspace, "greet.rs");

    wheel(&mut workspace, MouseEventKind::ScrollDown, greet);
    assert_eq!(current_tab(&mut workspace), '2');
    wheel(&mut workspace, MouseEventKind::ScrollDown, greet);
    assert_eq!(current_tab(&mut workspace), '2');
    assert!(right_text(&mut workspace).contains("add feature"));

    wheel(&mut workspace, MouseEventKind::ScrollUp, greet);
    wheel(&mut workspace, MouseEventKind::ScrollUp, greet);
    assert_eq!(current_tab(&mut workspace), '1');
}

#[test]
fn the_wheel_moves_the_cursor_wherever_the_pointer_is() {
    let dir = fixture_with_files(1);
    let mut workspace = workspace(dir.path());
    assert!(right_text(&mut workspace).contains("fn f()"));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("Hi"));

    let feature = row_of(&mut workspace, "feature");
    wheel(&mut workspace, MouseEventKind::ScrollUp, feature);
    assert_eq!(current_tab(&mut workspace), '1');
    assert!(right_text(&mut workspace).contains("fn f()"));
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

    for key in [KeyCode::Char('g'), KeyCode::Char('k')] {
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
fn tab_and_shift_tab_switch_between_the_side_panel_and_the_main_view() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    show(&mut workspace, '2');

    press(&mut workspace, &[KeyCode::Tab]);
    assert!(right_focused(&mut workspace));
    press(&mut workspace, &[KeyCode::Tab]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
    press(&mut workspace, &[KeyCode::BackTab]);
    assert!(right_focused(&mut workspace));
    press(&mut workspace, &[KeyCode::BackTab]);
    assert_eq!(focused_panel(&mut workspace), Some('2'));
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
fn tab_in_a_file_diff_returns_to_the_file() {
    let dir = fixture();
    let mut workspace = workspace(dir.path());
    let files = left_text(&mut workspace);
    focus_main(&mut workspace);

    press(&mut workspace, &[KeyCode::Tab]);

    assert_eq!(focused_panel(&mut workspace), Some('1'));
    assert_eq!(left_text(&mut workspace), files);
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

    press(&mut workspace, &[KeyCode::Tab]);
    assert!(right_focused(&mut workspace));
    press(&mut workspace, &[KeyCode::BackTab]);
    assert_eq!(focused_panel(&mut workspace), Some('1'));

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
    let path = dir.join(".git").join("but-status.json");
    fs::write(&path, status_json(dir, stacks)).unwrap();
    path
}

/// The `but status` JSON that [`write_status`] writes.
#[cfg(unix)]
fn status_json(dir: &Path, stacks: &[&[String]]) -> String {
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
    format!(
        r#"{{
  "uncommittedChanges": [],
  "stacks": [{}],
  "mergeBase": {{"cliId": "", "commitId": "{base}",
    "createdAt": "1970-01-01T00:01:40+00:00", "message": "add greeting",
    "authorName": "Ada Lovelace", "authorEmail": "ada@example.com"}},
  "upstreamState": {{"behind": 0, "latestCommit": null, "lastFetched": null}}
}}"#,
        stacks.join(",")
    )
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

#[cfg(unix)]
#[test]
fn a_custom_command_runs_on_the_line_under_the_cursor_in_a_commit_preview() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(right_text(&mut workspace).contains("fn feature()"));
    assert_eq!(workspace.command_target(), None, "the side panel has focus");

    press(&mut workspace, &[KeyCode::Tab]);
    right_text(&mut workspace);

    let target = workspace.command_target().expect("the cursor is on a line");
    let parent = target.path.parent().unwrap().canonicalize().unwrap();
    assert_eq!(parent, dir.path().canonicalize().unwrap());
    assert_eq!(target.path.file_name().unwrap(), "feature.rs");
    assert_eq!(target.line, Some(1));
}

#[cfg(unix)]
#[test]
fn a_failed_command_shows_in_the_footer_of_the_focused_preview() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Tab]);
    right_text(&mut workspace);

    workspace.report_command(Err("boom".to_string()));

    assert!(right_text(&mut workspace).contains("Command failed: boom"));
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

/// Fails when the `but` stand-in in `stubs` logged a `discard`.
#[cfg(unix)]
fn assert_nothing_discarded(stubs: &Path) {
    let log = crate::cli::browse::vcs::test_support::but_log(stubs);
    assert!(
        !log.iter().any(|line| line.starts_with("discard")),
        "{log:#?}"
    );
}

#[cfg(unix)]
#[test]
fn d_drops_a_workspace_commit_through_but_and_esc_cancels() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');

    select_row(&mut workspace, "(common base");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(title(&mut workspace).starts_with(" Commits (common base)"));
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(!workspace.captures_text_input());
    esc(&mut workspace);

    select_row(&mut workspace, "abcd add feature");
    assert!(workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Drop"), "{popup}");
    assert!(popup.contains("add feature"), "{popup}");
    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!workspace.captures_text_input());
    assert_nothing_discarded(stubs.path());

    press(&mut workspace, &[KeyCode::Char('d'), KeyCode::Enter]);

    let feature = TestRepo::open(dir.path()).rev("feature");
    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    assert!(log.contains(&format!("discard {feature}")), "{log:#?}");
    assert!(!workspace.captures_text_input());
}

#[cfg(unix)]
#[test]
fn a_failed_drop_keeps_the_popup_and_shows_buts_error() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    fs::write(
        stubs.path().join("discard-error"),
        "\nnote: `--json` now goes after the subcommand, as in `but discard --json`.\n\
         Run `but skill install` (or `but skill check --update`) to load current command docs.\n\
         Error: Could not find source: 'x'\n\nHint: Run `but status` for applicable targets.\n",
    )
    .unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');
    select_row(&mut workspace, "abcd add feature");

    press(&mut workspace, &[KeyCode::Char('d'), KeyCode::Enter]);

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Could not find source"), "{popup}");
    assert!(!popup.contains("note:"), "{popup}");
}

#[cfg(unix)]
#[test]
fn d_on_a_commit_does_nothing_in_git_mode() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    select_row(&mut workspace, "shout greeting");
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
    let before = left_text(&mut workspace);

    press(&mut workspace, &[KeyCode::Char('d')]);

    assert!(!workspace.captures_text_input());
    assert_eq!(left_text(&mut workspace), before);
}

#[cfg(unix)]
#[test]
fn d_on_a_branch_does_nothing_in_git_mode() {
    let dir = based_fixture();
    let mut workspace = workspace(dir.path());
    for select in [
        |w: &mut Workspace| select_row(w, "[main]"),
        |w: &mut Workspace| select_branch_row(w, "feature"),
    ] {
        select(&mut workspace);
        assert!(!workspace.reserves_key(KeyCode::Char('d')));
        let before = left_text(&mut workspace);

        press(&mut workspace, &[KeyCode::Char('d')]);

        assert!(!workspace.captures_text_input());
        assert_eq!(left_text(&mut workspace), before);
    }
}

#[cfg(unix)]
#[test]
fn d_deletes_a_gitbutler_branch_through_but_and_esc_cancels() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = stacked_workspace(dir.path(), stubs.path());
    let but_log = || crate::cli::browse::vcs::test_support::but_log(stubs.path());

    select_row(&mut workspace, "(common base");
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(!workspace.captures_text_input());

    select_row(&mut workspace, "[feature]");
    assert!(workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Delete branch"), "{popup}");
    assert!(popup.contains("feature"), "{popup}");
    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!workspace.captures_text_input());
    assert!(
        !but_log()
            .iter()
            .any(|line| line.starts_with("branch delete"))
    );

    press(&mut workspace, &[KeyCode::Char('d'), KeyCode::Enter]);

    assert!(!workspace.captures_text_input());
    let log = but_log();
    let deleted = log.iter().position(|line| line == "branch delete feature");
    let deleted = deleted.unwrap_or_else(|| panic!("{log:#?}"));
    assert!(
        log[deleted..].iter().any(|line| line.starts_with("status")),
        "{log:#?}"
    );

    select_branch_row(&mut workspace, "parked");
    assert!(workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d'), KeyCode::Enter]);

    assert!(!workspace.captures_text_input());
    let log = but_log();
    assert!(
        log.iter().any(|line| line == "branch delete parked"),
        "{log:#?}"
    );
}

/// [`feature_status`]'s JSON, with `abcd` at commit `id` listing
/// `changes` as `but status -f` does.
#[cfg(unix)]
fn feature_files_json(dir: &Path, id: &str, changes: &[(&str, &str)]) -> String {
    let commit = status_commit("abcd", id, "add feature", changes);
    status_json(dir, &[&[branch_json("fe", "feature", &[commit])]])
}

/// A GitButler workspace whose `but status` lists `changes` for `abcd`,
/// with the review of `abcd add feature` open on its root row.
#[cfg(unix)]
fn reviewing_feature(dir: &Path, stubs: &Path, changes: &[(&str, &str)]) -> Workspace {
    let feature = TestRepo::open(dir).rev("feature");
    let status = dir.join(".git").join("but-status.json");
    fs::write(&status, feature_files_json(dir, &feature, changes)).unwrap();
    let mut workspace = gitbutler_workspace(dir, stubs, &status);
    show(&mut workspace, '2');
    select_row(&mut workspace, "abcd add feature");
    press(&mut workspace, &[KeyCode::Enter]);
    let review = panel(&mut workspace, '1');
    assert!(review.contains("feature.rs"), "{review}");
    workspace
}

#[cfg(unix)]
#[test]
fn d_on_a_file_in_a_commit_review_drops_it_from_the_commit() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reviewing_feature(dir.path(), stubs.path(), &[("abcd:fe", "feature.rs")]);
    assert!(!workspace.reserves_key(KeyCode::Char('d')));

    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("Drop file from"), "{popup}");
    assert!(popup.contains("feature.rs"), "{popup}");
    press(&mut workspace, &[KeyCode::Esc]);
    assert!(!workspace.captures_text_input());
    assert_nothing_discarded(stubs.path());

    let repo = TestRepo::open(dir.path());
    repo.git(&["branch", "scratch", "feature~1"]);
    let rewritten = commit_on(&repo, "scratch", &[], "add feature");
    fs::write(
        stubs.path().join("status-after-discard"),
        feature_files_json(dir.path(), &rewritten, &[]),
    )
    .unwrap();

    press(&mut workspace, &[KeyCode::Char('d'), KeyCode::Enter]);

    let log = crate::cli::browse::vcs::test_support::but_log(stubs.path());
    let status = log.iter().rposition(|line| line == "status -f");
    let discard = log.iter().position(|line| line == "discard abcd:fe");
    assert!(status.is_some() && status < discard, "{log:#?}");
    assert!(!workspace.captures_text_input());
    let title = title(&mut workspace);
    assert!(
        title.starts_with(&format!(" Commit {}", &rewritten[..7])),
        "{title}"
    );
}

#[cfg(unix)]
#[test]
fn a_file_drop_that_but_cannot_find_keeps_the_popup() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reviewing_feature(dir.path(), stubs.path(), &[]);

    press(
        &mut workspace,
        &[KeyCode::Char('j'), KeyCode::Char('d'), KeyCode::Enter],
    );

    assert!(workspace.captures_text_input());
    let popup = right_text(&mut workspace);
    assert!(popup.contains("GitButler does not list"), "{popup}");
    assert!(popup.contains("feature.rs"), "{popup}");
    assert_nothing_discarded(stubs.path());
}

#[cfg(unix)]
#[test]
fn d_in_a_commit_review_drops_nothing_it_cannot() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let mut workspace = reviewing_feature(dir.path(), stubs.path(), &[("abcd:fe", "feature.rs")]);
    press(&mut workspace, &[KeyCode::Char('j'), KeyCode::Enter]);
    assert!(right_focused(&mut workspace));
    assert!(!workspace.reserves_key(KeyCode::Char('d')));

    press(&mut workspace, &[KeyCode::Esc, KeyCode::Esc]);
    select_row(&mut workspace, "(common base");
    press(&mut workspace, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(panel(&mut workspace, '1').contains("Commit "));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(!workspace.captures_text_input());

    let dir = based_fixture();
    let mut workspace = self::workspace(dir.path());
    select_row(&mut workspace, "shout greeting");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(panel(&mut workspace, '1').contains("Commit "));
    press(&mut workspace, &[KeyCode::Char('j')]);
    assert!(!workspace.reserves_key(KeyCode::Char('d')));
    let before = left_text(&mut workspace);
    press(&mut workspace, &[KeyCode::Char('d')]);
    assert!(!workspace.captures_text_input());
    assert_eq!(left_text(&mut workspace), before);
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
    let commits: Vec<String> = commits
        .iter()
        .map(|(cli_id, id, message)| status_commit(cli_id, id, message, &[]))
        .collect();
    branch_json(cli_id, name, &commits)
}

/// One `but status` commit. `changes` lists its files as
/// `but status -f` does, as (CLI ID, path).
#[cfg(unix)]
fn status_commit(cli_id: &str, id: &str, message: &str, changes: &[(&str, &str)]) -> String {
    let changes: Vec<String> = changes
        .iter()
        .map(|(cli_id, path)| {
            format!(r#"{{"cliId": "{cli_id}", "filePath": "{path}", "changeType": "added"}}"#)
        })
        .collect();
    format!(
        r#"{{"cliId": "{cli_id}", "commitId": "{id}",
          "createdAt": "1970-01-01T00:06:40+00:00", "message": "{message}",
          "authorName": "Ada Lovelace", "authorEmail": "ada@example.com",
          "changes": [{}]}}"#,
        changes.join(",")
    )
}

/// One `but status` branch of `commits`, as [`status_commit`] writes them.
#[cfg(unix)]
fn branch_json(cli_id: &str, name: &str, commits: &[String]) -> String {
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
    let upper = status_branch(
        "up",
        "upper",
        &[("u2", &last, "finish upper"), ("u1", &draft, "draft upper")],
    );
    let lower = status_branch("fe", "feature", &[("f1", &feature, "add feature")]);
    let empty = status_branch("em", "empty", &[]);
    write_status(dir, &[&[upper, lower], &[empty]])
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

/// The remote of the target in the land tests.
#[cfg(unix)]
const REMOTE: &str = "https://example.com/deltoids.git";

/// The fixture in a GitButler workspace with the branches of `status`
/// and the cursor in them. The remote of the target is `remote`, or none
/// for a local target.
#[cfg(unix)]
fn land_workspace(dir: &Path, stubs: &Path, status: &Path, remote: Option<&str>) -> Workspace {
    let target = serde_json::json!({
        "branch": "origin/main",
        "remote_url": remote,
        "sha": "0000000000000000000000000000000000000000",
    });
    fs::write(stubs.join("target.json"), target.to_string()).unwrap();
    let mut workspace = gitbutler_workspace(dir, stubs, status);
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
    fs::write(stubs.join("status-after-run"), status_json(dir, stacks)).unwrap();
}

/// Select the row of the open popup that holds `label`: go to the top
/// row, then down until the selected row holds it.
#[cfg(unix)]
fn choose(workspace: &mut Workspace, label: &str) {
    press(workspace, &[KeyCode::Char('k'); 20]);
    for _ in 0..20 {
        let popup = right_text(workspace);
        let selected = popup.lines().find(|line| line.contains('›'));
        if selected.is_some_and(|line| line.contains(label)) {
            return;
        }
        press(workspace, &[KeyCode::Char('j')]);
    }
    panic!("no row {label:?} in:\n{}", right_text(workspace));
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

    choose(&mut workspace, "but merge feature --yes");
    press(&mut workspace, &[KeyCode::Enter]);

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
    select_row(&mut workspace, "[feature]");

    press(&mut workspace, &[KeyCode::Char('m'), KeyCode::Esc]);
    assert!(!workspace.captures_text_input());
    press(&mut workspace, &[KeyCode::Char('m')]);
    choose(&mut workspace, "Cancel");
    press(&mut workspace, &[KeyCode::Enter]);
    assert!(!workspace.captures_text_input());

    assert_eq!(merges(stubs.path()), Vec::<String>::new());
}

/// The `but merge` and `but move` rows of the open popup, in order.
#[cfg(unix)]
fn popup_commands(workspace: &mut Workspace) -> Vec<String> {
    right_text(workspace)
        .lines()
        .filter_map(|line| {
            let inside = line.split_once('│')?.1.rsplit_once('│')?.0;
            let row = words(inside);
            let command = row.starts_with("but merge") || row.starts_with("but move");
            command.then_some(row)
        })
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
    let commands = popup_commands(&mut workspace);
    let lands: Vec<&String> = commands
        .iter()
        .filter(|command| command.starts_with("but merge"))
        .collect();
    assert_eq!(
        lands,
        [
            "but merge upper --yes",
            "but merge upper --yes --whole-stack"
        ]
    );
    choose(&mut workspace, "--whole-stack");
    press(&mut workspace, &[KeyCode::Enter]);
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

    choose(&mut workspace, "but merge feature --yes");
    press(&mut workspace, &[KeyCode::Enter]);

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

    choose(&mut workspace, "but merge feature --yes");
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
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
fn m_does_nothing_in_git_mode_on_an_unapplied_branch_or_on_the_common_base() {
    let based = based_fixture();
    let mut git = workspace(based.path());
    show(&mut git, '2');
    for text in ["[main]", "shout greeting", "(common base"] {
        press_m_on(&mut git, text);
        assert!(!git.captures_text_input(), "{text}");
    }

    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    for text in ["parked", "(common base"] {
        press_m_on(&mut workspace, text);
        assert!(!workspace.captures_text_input(), "{text}");
    }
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
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    for (text, reserved) in [
        ("[feature]", true),
        ("abcd add feature", true),
        ("parked", false),
        ("(common base", false),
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

#[cfg(unix)]
#[test]
fn a_land_runs_on_a_worker_thread_and_reads_the_workspace_once_it_ends() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let before = fs::read_to_string(&status).unwrap();
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[feature]");
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "landed"]);
    let hold = stubs.path().join("merge-hold");
    fs::write(&hold, "").unwrap();

    choose(&mut workspace, "but merge feature --yes");
    press(&mut workspace, &[KeyCode::Enter]);

    assert_eq!(fs::read_to_string(&status).unwrap(), before);
    assert!(workspace.captures_text_input());
    fs::remove_file(&hold).unwrap();
    let branches = left_text(&mut workspace);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[feature]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn the_merge_popup_takes_no_key_while_a_land_runs() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[feature]");
    let hold = stubs.path().join("merge-hold");
    fs::write(&hold, "").unwrap();
    choose(&mut workspace, "but merge feature --yes");
    press(&mut workspace, &[KeyCode::Enter]);

    press(&mut workspace, &[KeyCode::Esc]);

    assert!(workspace.captures_text_input());
    fs::remove_file(&hold).unwrap();
    right_text(&mut workspace);
    assert_eq!(merges(stubs.path()), ["merge feature --yes"]);
}

#[cfg(unix)]
#[test]
fn the_merge_popup_starts_on_cancel_because_a_land_can_push() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));

    press_m_on(&mut workspace, "[feature]");
    press(&mut workspace, &[KeyCode::Enter]);
    right_text(&mut workspace);

    assert!(!workspace.captures_text_input());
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

    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains(&format!("Move {}", &commit[..7])), "{popup}");
    assert!(popup.contains("feature empty Cancel"), "{popup}");
    assert!(
        popup.contains(&format!("but move {commit} -b feature")),
        "{popup}"
    );
}

/// The `move` command lines that the stand-in in `stubs` ran.
#[cfg(unix)]
fn moves(stubs: &Path) -> Vec<String> {
    crate::cli::browse::vcs::test_support::but_log(stubs)
        .into_iter()
        .filter(|line| line.starts_with("move"))
        .collect()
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

    choose(&mut workspace, "empty");
    press(&mut workspace, &[KeyCode::Enter]);

    let branches = left_text(&mut workspace);
    assert_eq!(moves(stubs.path()), [format!("move {commit} -b empty")]);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[upper]"), "{branches}");
}

#[cfg(unix)]
#[test]
fn with_no_other_lane_the_move_popup_says_so_and_enter_closes_it() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "abcd add feature");

    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains("No other lane to move it to"), "{popup}");
    assert!(popup.contains("Enter close · Esc cancel"), "{popup}");

    press(&mut workspace, &[KeyCode::Enter]);
    right_text(&mut workspace);
    assert!(!workspace.captures_text_input());
    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_refused_move_keeps_the_popup_open_with_the_error_of_but() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Error: Cannot move this commit\n\nHint: Move the commit above it first\n";
    fs::write(stubs.path().join("move-error"), error).unwrap();
    press_m_on(&mut workspace, "u2 finish upper");

    press(&mut workspace, &[KeyCode::Enter]);

    let popup = right_text(&mut workspace);
    assert_eq!(moves(stubs.path()).len(), 1);
    assert!(workspace.captures_text_input());
    assert!(popup.contains("Cannot move this commit"), "{popup}");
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
fn enter_on_a_stack_row_moves_the_lane_above_the_other_and_reads_the_workspace_again() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    press_m_on(&mut workspace, "[upper]");
    // What `but status` shows after the move.
    after_the_run(dir.path(), stubs.path(), &[]);
    TestRepo::open(dir.path()).git(&["branch", "moved"]);

    choose(&mut workspace, "--above feature");
    press(&mut workspace, &[KeyCode::Enter]);

    let branches = left_text(&mut workspace);
    assert_eq!(moves(stubs.path()), ["move upper --above feature"]);
    assert!(!workspace.captures_text_input());
    assert!(!branches.contains("[upper]"), "{branches}");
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
    fs::write(stubs.path().join("warning"), stderr).unwrap();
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

    choose(&mut workspace, "--unstack");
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
fn a_refused_lane_move_keeps_the_popup_open_with_the_error_of_but() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let error = "Error: Cannot stack upper on empty\n\nHint: Unstack it first\n";
    fs::write(stubs.path().join("move-error"), error).unwrap();
    press_m_on(&mut workspace, "[upper]");

    choose(&mut workspace, "--above empty");
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = right_text(&mut workspace);
    assert_eq!(moves(stubs.path()), ["move upper --above empty"]);
    assert!(workspace.captures_text_input());
    assert!(popup.contains("Cannot stack upper on empty"), "{popup}");
}

#[cfg(unix)]
#[test]
fn a_lane_row_runs_nothing_when_the_lane_changed_since_m() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let before = fs::read_to_string(&status).unwrap();
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let draft = TestRepo::open(dir.path()).rev("upper~1");
    let upper = status_branch("up", "upper", &[("u1", &draft, "draft upper")]);
    let changed = "The lane upper changed since the popup opened. Nothing ran. Press m again.";
    let gone = "but status no longer lists the lane upper.";
    let cases = [
        ("but merge upper --yes", None, gone),
        ("--whole-stack", Some(&upper), changed),
        ("--above feature", Some(&upper), changed),
        ("--unstack", None, gone),
    ];
    select_row(&mut workspace, "[upper]");

    for (row, after, message) in cases {
        fs::write(&status, &before).unwrap();
        press(&mut workspace, &[KeyCode::Char('m')]);
        let stacks: Vec<&[String]> = after.map(std::slice::from_ref).into_iter().collect();
        write_status(dir.path(), &stacks);
        choose(&mut workspace, row);
        press(&mut workspace, &[KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        assert!(workspace.captures_text_input(), "{row}");
        assert!(popup.contains(message), "{message}\n{popup}");
        press(&mut workspace, &[KeyCode::Esc]);
    }

    assert_eq!(merges(stubs.path()), Vec::<String>::new());
    assert_eq!(moves(stubs.path()), Vec::<String>::new());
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
        choose(&mut workspace, "feature");
        press(&mut workspace, &[KeyCode::Enter]);

        let popup = words(&right_text(&mut workspace));
        assert!(workspace.captures_text_input(), "{message}");
        assert!(popup.contains(&message), "{message}\n{popup}");
        press(&mut workspace, &[KeyCode::Esc]);
    }

    assert_eq!(moves(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_target_that_cannot_be_read_says_why_and_the_popup_still_starts_on_cancel() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = feature_status(dir.path());
    let mut workspace = gitbutler_workspace(dir.path(), stubs.path(), &status);
    show(&mut workspace, '2');

    press_m_on(&mut workspace, "[feature]");

    let popup = right_text(&mut workspace);
    assert!(popup.contains("Cannot read the target:"), "{popup}");
    press(&mut workspace, &[KeyCode::Enter]);
    right_text(&mut workspace);
    assert!(!workspace.captures_text_input());
    assert_eq!(merges(stubs.path()), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn the_warning_of_a_lane_move_stays_in_its_own_popup_when_the_selection_moves_to_another_lane() {
    let dir = fixture();
    let stubs = tempfile::tempdir().unwrap();
    let status = stacked_status(dir.path());
    let mut workspace = land_workspace(dir.path(), stubs.path(), &status, Some(REMOTE));
    let warning = "warning: this operation left 1 commit(s) conflicted: 1c3cfab.";
    fs::write(stubs.path().join("warning"), warning).unwrap();
    press_m_on(&mut workspace, "[upper]");
    // What `but status` shows after the move: only `empty`.
    let empty = status_branch("em", "empty", &[]);
    after_the_run(dir.path(), stubs.path(), &[&[empty]]);
    TestRepo::open(dir.path()).git(&["branch", "moved"]);

    choose(&mut workspace, "--unstack");
    press(&mut workspace, &[KeyCode::Enter]);

    let popup = words(&right_text(&mut workspace));
    assert!(popup.contains(warning), "{popup}");
    assert!(popup.contains("Land or move upper"), "{popup}");
}
