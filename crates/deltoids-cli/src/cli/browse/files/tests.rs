use super::*;
use crate::cli::browse::comments::LineSide;
use crate::cli::browse::files::diff_pane::CacheEpoch;
use crate::cli::browse::files::test_support::*;
use model::ResolvedFile;

fn large_file(path: &str) -> ResolvedFile {
    ResolvedFile {
        file: file_diff(path),
        before: String::new(),
        after: (0..10_000).map(|line| format!("line {line}\n")).collect(),
    }
}

#[test]
fn navigation_away_from_pending_large_render_shows_the_latest_file() {
    let mut state = make_state(&[large_file("a.txt"), edited("b.txt")]);
    let initial = state.visible_diff_window(DrawBudget::Fast);
    assert!(
        initial
            .iter()
            .any(|line| line_text(line).contains("Rendering"))
    );
    handle_key(&mut state, KeyCode::Char('j'), 18);
    state.visible_diff_window(DrawBudget::Fast);
    let area = Rect::new(0, 0, 80, 20);
    let shown = state.unstaged.current_file(&state.model, area);
    assert_eq!(shown, state.model.index_of("b.txt"));
    wait_for_render(&mut state.unstaged);
    let ready = state.visible_diff_window(DrawBudget::Fast);
    assert!(
        ready
            .iter()
            .any(|line| line_text(line).contains("const x = 2"))
    );
    assert!(
        !ready
            .iter()
            .any(|line| line_text(line).contains("line 9999"))
    );
}

#[test]
fn reload_discards_pending_content_even_when_file_indices_are_reused() {
    let mut state = make_state(&[large_file("a.txt")]);
    state.visible_diff_window(DrawBudget::Fast);
    state.unstaged.cache.clear();
    state.unstaged.reset_window();
    state.model = model_from(&[edited("a.txt")]);
    let ready = state.visible_diff_window(DrawBudget::Full);
    assert!(
        ready
            .iter()
            .any(|line| line_text(line).contains("const x = 2"))
    );
    assert!(
        !ready
            .iter()
            .any(|line| line_text(line).contains("line 9999"))
    );
}

#[test]
fn hidden_pending_render_resumes_without_another_navigation_key() {
    let mut state = make_state(&[large_file("a.txt")]);
    state.visible_diff_window(DrawBudget::Fast);
    assert!(state.background(true).pending);
    let paused = state.background(false);
    assert!(!paused.pending && !paused.changed);
    state.visible_diff_window(DrawBudget::Fast);
    wait_for_render(&mut state.unstaged);
    let ready = state.visible_diff_window(DrawBudget::Fast);
    assert!(
        ready
            .iter()
            .any(|line| line_text(line).contains("line 9999"))
    );
    assert!(!state.background(true).pending);
}

#[test]
fn render_settings_preserve_the_selected_line_while_replacement_rows_are_pending() {
    let mut state = diff_state(&[edited("app.rs")]);
    handle_key(&mut state, KeyCode::Char('j'), 18);
    handle_key(&mut state, KeyCode::Char('j'), 18);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    let mut next_theme = theme();
    next_theme.syntax_theme_name = "TokyoNight".into();
    state.assemble(Column::Unstaged, 8, &next_theme, DrawBudget::Fast);
    assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
    wait_for_render(&mut state.unstaged);
    state.assemble(Column::Unstaged, 8, &next_theme, DrawBudget::Fast);
    assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
}

#[test]
fn a_reload_of_several_files_keeps_the_cursor_when_another_file_finishes_first() {
    let mut state = make_state(&[edited("src/a.rs"), large_file("src/b.rs")]);
    state.show_whole(true);
    state.visible_diff_window(DrawBudget::Full);
    let last = state
        .unstaged
        .rows()
        .iter()
        .rposition(|row| row.is_selectable())
        .unwrap();
    state.unstaged.select_row(last);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    state.unstaged.carry_over(&Default::default());
    state.visible_diff_window(DrawBudget::Fast);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !state.unstaged.cache.contains(cache_epoch(80), 0) {
        state.background(true);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    state.visible_diff_window(DrawBudget::Fast);
    assert_eq!(state.unstaged.cursor.file(), Some("src/b.rs"));
    state.visible_diff_window(DrawBudget::Full);
    assert_eq!(state.unstaged.cursor_anchor(), Some(&anchor));
}

#[test]
#[ignore = "release performance probe; run with --release --ignored --nocapture"]
fn navigation_frame_costs() {
    let files: Vec<_> = (0..100)
        .map(|index| ResolvedFile {
            file: file_diff(&format!("src/f{index:03}.rs")),
            before: String::new(),
            after: (0..300)
                .map(|line| format!("fn item_{line}() {{ let value = \"syntax\"; }}\n"))
                .collect(),
        })
        .collect();
    let mut state = make_state(&files);
    state.show_whole(true);
    let start = Instant::now();
    state.visible_diff_window(DrawBudget::Fast);
    let pending = start.elapsed();
    let render_start = Instant::now();
    state.visible_diff_window(DrawBudget::Full);
    let ready = render_start.elapsed();
    let assemble = |state: &mut FilesMode| {
        state.assemble(Column::Unstaged, 80, &Theme::default(), DrawBudget::Fast);
    };
    state.unstaged.snap_to_top();
    let assemble_start = Instant::now();
    assemble(&mut state);
    let assembly = assemble_start.elapsed();
    let retained_start = Instant::now();
    assemble(&mut state);
    println!(
        "every file: pending={pending:?}, complete={ready:?}, assembly={assembly:?}, retained={:?}, rows={}",
        retained_start.elapsed(),
        state.unstaged.window_rows()
    );
    assert!(
        assembly < Duration::from_millis(33),
        "assembly of every file exceeded frame target: {assembly:?}"
    );

    state.show_whole(false);
    state.sidebar.set_selected(0, 18);
    state.unstaged.snap_to_top();
    let overview_start = Instant::now();
    assemble(&mut state);
    let overview = overview_start.elapsed();
    println!("directory overview: assembly={overview:?}");
    assert!(
        overview < Duration::from_millis(33),
        "directory overview exceeded frame target: {overview:?}"
    );
}

fn cache_epoch(width: usize) -> CacheEpoch {
    CacheEpoch {
        width,
        // Match the theme the render path keys on (test_support `theme()`).
        syntax_theme: deltoids::theme_name_key(&theme().syntax_theme_name),
    }
}

/// A file whose diff has context, a removed line, and an added line at
/// known numbers: `line one`, `line two`, `const x = 1;` → `2;`.
fn edited(path: &str) -> ResolvedFile {
    ResolvedFile {
        file: file_diff(path),
        before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
        after: "line one\nline two\nconst x = 2;\nline four\n".to_string(),
    }
}

/// A Files mode focused on the diff pane with its window assembled,
/// as the first draw would leave it.
#[test]
fn a_whole_commit_shows_its_header_above_every_file() {
    let mut state = make_state_with_rects(&[edited("a.rs"), edited("b.rs")]);
    state.commits = vec![test_commit("c4b48c0", "fit the help row")];
    let rows = assembled_text;
    let at = |rows: &[String], text: &str| rows.iter().position(|row| row.contains(text));

    state.show_whole(true);
    let whole = rows(&mut state);
    assert_eq!(at(&whole, "commit c4b48c0"), Some(0), "{whole:#?}");
    assert!(
        at(&whole, "fit the help row") < at(&whole, "a.rs"),
        "{whole:#?}"
    );
    assert!(at(&whole, "a.rs") < at(&whole, "b.rs"), "{whole:#?}");

    state.show_whole(false);
    let one = rows(&mut state);
    assert_eq!(at(&one, "commit c4b48c0"), None, "{one:#?}");
    let shown = state.unstaged.current_file(&state.model, state.diff_rect);
    assert_eq!(shown, state.model.index_of("a.rs"), "{one:#?}");
    assert_eq!(at(&one, "── "), None, "one file needs no divider: {one:#?}");
}

fn test_commit(short_id: &str, message: &str) -> git::Commit {
    git::Commit {
        id: format!("{short_id}d58e6c879f3e5287150a98f32e4a81f76"),
        short_id: short_id.into(),
        summary: message.lines().next().unwrap_or_default().into(),
        message: message.into(),
        author: "Ada".into(),
        email: "ada@example.com".into(),
        time: 0,
    }
}

/// The unstaged window's rows as text, re-assembled as a draw does.
fn assembled_text(state: &mut FilesMode) -> Vec<String> {
    rebuild_window(state);
    state
        .unstaged
        .rows()
        .iter()
        .map(|row| line_text(&row.line))
        .collect()
}

/// A commit snapshot of `a.rs` and `b.rs`, whose message is `message`.
fn commit_snapshot(message: &str) -> FilesMode {
    let mut state = make_state_with_rects(&[edited("a.rs"), edited("b.rs")]);
    let commit = test_commit("c4b48c0", message);
    let root = Root::Commit {
        subject: commit.summary.clone(),
    };
    state.show_snapshot(root, vec![commit]);
    state
}

#[test]
fn the_root_row_shows_the_commit_header_and_a_summary_of_its_files() {
    let mut state = commit_snapshot("fit the help row\n\nIt wrapped.\n");

    let header = assembled_text(&mut state);
    assert_eq!(header[0], "commit c4b48c0d58e6c879f3e5287150a98f32e4a81f76");
    assert!(
        header.iter().any(|row| row.contains("It wrapped.")),
        "{header:#?}"
    );
    assert!(
        header.iter().any(|row| row.contains("M a.rs")),
        "{header:#?}"
    );
    assert!(
        !header.iter().any(|row| row.contains("const x = 2;")),
        "no diff lines: {header:#?}"
    );

    handle_key(&mut state, KeyCode::Char('j'), 18);
    let file = assembled_text(&mut state);
    assert!(
        !file.iter().any(|row| row.starts_with("commit ")),
        "{file:#?}"
    );
    assert!(file.iter().any(|row| row.contains("const x")), "{file:#?}");

    handle_key(&mut state, KeyCode::Char('k'), 18);
    assert_eq!(assembled_text(&mut state), header);
}

#[test]
fn a_branch_root_row_shows_every_commit_header_newest_first() {
    let mut state = make_state_with_rects(&[edited("a.rs")]);
    let root = Root::Branch {
        name: "upper".into(),
        commits: 2,
    };
    state.show_snapshot(
        root,
        vec![
            test_commit("2222222", "finish upper"),
            test_commit("1111111", "draft upper"),
        ],
    );

    let rows = assembled_text(&mut state);
    let at = |text: &str| rows.iter().position(|row| row.contains(text));
    assert!(at("finish upper") < at("draft upper"), "{rows:#?}");
    assert!(at("draft upper").is_some(), "{rows:#?}");
    assert_eq!(at("const x"), None, "{rows:#?}");
}

#[test]
fn a_pull_request_root_row_shows_its_description_above_its_commits() {
    let mut state = make_state_with_rects(&[edited("a.rs")]);
    let root = Root::PullRequest {
        number: 7,
        title: "Make a better".into(),
    };
    state.show_snapshot(root, vec![test_commit("2222222", "finish a")]);
    state.show_pull_request(crate::pull_request::PullRequestInfo {
        number: 7,
        title: "Make a better".into(),
        author: "ada".into(),
        url: "https://github.com/acme/widgets/pull/7".into(),
        base: "main".into(),
        head: "ada:better-a".into(),
        body: "Why **a** changes.".into(),
    });

    let rows = assembled_text(&mut state);
    let at = |text: &str| rows.iter().position(|row| row.contains(text));
    assert!(at("pull request #7") < at("Why a changes."), "{rows:#?}");
    assert!(at("Why a changes.") < at("finish a"), "{rows:#?}");
    assert!(at("finish a").is_some(), "{rows:#?}");
}

#[test]
fn enter_on_the_root_row_focuses_a_summary_whose_files_enter_opens() {
    let mut state = commit_snapshot("subject\n");
    assembled_text(&mut state);

    handle_key(&mut state, KeyCode::Enter, 18);
    assert_eq!(state.focus, Focus::Diff);
    handle_key(&mut state, KeyCode::Char('j'), 18);
    let opens = state.unstaged.cursor_opens().cloned();
    assert_eq!(opens.map(|opens| opens.path).as_deref(), Some("a.rs"));

    handle_key(&mut state, KeyCode::Enter, 18);
    assert_eq!(state.sidebar.selected_file_index(), Some(0));
    let file = assembled_text(&mut state);
    assert!(file.iter().any(|row| row.contains("const x")), "{file:#?}");
}

#[test]
fn filtering_files_keeps_the_root_row_selected() {
    let mut state = commit_snapshot("fit the help row");

    handle_key(&mut state, KeyCode::Char('f'), 18);

    assert!(state.sidebar.root_selected());
    assert!(assembled_text(&mut state)[0].starts_with("commit "));
}

fn diff_state(files: &[ResolvedFile]) -> FilesMode {
    let mut state = make_state_with_rects(files);
    state.focus = Focus::Diff;
    rebuild_window(&mut state);
    state
}

/// Re-assemble the diff window, as a draw does.
fn rebuild_window(state: &mut FilesMode) {
    let width = state.unstaged.cached_width;
    state.assemble(Column::Unstaged, width, &Theme::default(), DrawBudget::Full);
    wait_for_render(&mut state.unstaged);
    state.assemble(Column::Unstaged, width, &Theme::default(), DrawBudget::Full);
}

/// Save `text` at `anchor` through the same path the editor uses,
/// then re-assemble as the following draw would.
fn note(state: &mut FilesMode, anchor: &CommentAnchor, text: &str) {
    save_comment(state, anchor.clone(), text.to_string());
    rebuild_window(state);
}

fn cursor_line(state: &FilesMode) -> Option<(String, LineSide, usize)> {
    state
        .unstaged
        .cursor_anchor()
        .map(|anchor| (anchor.path.clone(), anchor.side, anchor.line))
}

fn window_text(state: &FilesMode) -> Vec<String> {
    state
        .unstaged
        .rows()
        .iter()
        .map(|row| line_text(&row.line))
        .collect()
}

/// Type `text` into an open comment editor.
fn type_text(state: &mut FilesMode, text: &str) {
    for ch in text.chars() {
        handle_key(state, KeyCode::Char(ch), 18);
    }
}

#[test]
fn diff_rows_anchor_each_line_to_its_file_and_number() {
    let state = diff_state(&[edited("src/app.rs")]);
    let anchors: Vec<(String, LineSide, usize)> = state
        .unstaged
        .rows()
        .iter()
        .filter_map(|row| row.anchor.as_ref())
        .map(|a| (a.path.clone(), a.side, a.line))
        .collect();

    // Context lines 1-2 (new-file numbering), the removed line at old
    // line 3, and the added line that replaces it at new line 3.
    assert_eq!(
        anchors,
        vec![
            ("src/app.rs".to_string(), LineSide::New, 1),
            ("src/app.rs".to_string(), LineSide::New, 2),
            ("src/app.rs".to_string(), LineSide::Old, 3),
            ("src/app.rs".to_string(), LineSide::New, 3),
        ]
    );
}

#[test]
fn the_cursor_walks_diff_lines_across_the_files_in_the_window() {
    let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
    state.show_whole(true);
    rebuild_window(&mut state);

    let mut visited = Vec::new();
    for _ in 0..12 {
        if let Some(line) = cursor_line(&state) {
            visited.push(line);
        }
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }

    assert!(
        visited.iter().any(|(path, _, _)| path == "src/a.txt"),
        "the cursor starts in the first file: {visited:?}"
    );
    assert!(
        visited.iter().any(|(path, _, _)| path == "src/b.txt"),
        "and walks on into the second: {visited:?}"
    );
}

#[test]
fn c_opens_the_editor_and_enter_saves_the_comment() {
    let mut state = diff_state(&[edited("app.rs")]);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

    handle_key(&mut state, KeyCode::Char('c'), 18);
    assert!(matches!(state.input, InputState::Commenting { .. }));
    type_text(&mut state, "needs review");
    handle_key(&mut state, KeyCode::Enter, 18);

    assert!(matches!(state.input, InputState::Normal));
    assert_eq!(state.comments.note(&anchor), Some("needs review"));
    // The line it annotates is snapshotted with it.
    assert_eq!(
        state.comments.get(&anchor).map(|c| c.code.as_str()),
        Some("line one")
    );
}

#[test]
fn c_does_nothing_off_a_diff_line() {
    let mut state = diff_state(&[edited("app.rs")]);
    state.focus = Focus::Sidebar;
    handle_key(&mut state, KeyCode::Char('c'), 18);
    assert!(matches!(state.input, InputState::Normal));

    // Focused on the diff but parked on the file header.
    state.focus = Focus::Diff;
    state.unstaged.cursor.row = 0;
    handle_key(&mut state, KeyCode::Char('c'), 18);
    assert!(matches!(state.input, InputState::Normal));
}

#[test]
fn esc_cancels_without_changing_the_saved_comment() {
    let mut state = diff_state(&[edited("app.rs")]);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    note(&mut state, &anchor, "keep me");

    handle_key(&mut state, KeyCode::Char('c'), 18);
    type_text(&mut state, "x");
    handle_key(&mut state, KeyCode::Esc, 18);

    assert!(matches!(state.input, InputState::Normal));
    assert_eq!(state.comments.note(&anchor), Some("keep me"));
}

#[test]
fn saving_empty_text_and_d_both_delete_the_comment() {
    let mut state = diff_state(&[edited("app.rs")]);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

    note(&mut state, &anchor, "first pass");
    handle_key(&mut state, KeyCode::Char('c'), 18);
    for _ in 0.."first pass".len() {
        handle_key(&mut state, KeyCode::Backspace, 18);
    }
    handle_key(&mut state, KeyCode::Enter, 18);
    assert_eq!(state.comments.note(&anchor), None);

    note(&mut state, &anchor, "second pass");
    handle_key(&mut state, KeyCode::Char('d'), 18);
    assert_eq!(state.comments.note(&anchor), None);
}

#[test]
fn saved_comments_render_under_their_diff_line() {
    let mut state = diff_state(&[edited("app.rs")]);
    // Comment on the added line (new line 3).
    for _ in 0..3 {
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    assert_eq!((anchor.side, anchor.line), (LineSide::New, 3));
    note(&mut state, &anchor, "explain this");

    let rows = state.unstaged.rows();
    let line_row = rows
        .iter()
        .position(|row| row.anchor.as_ref() == Some(&anchor))
        .expect("the commented line is still rendered");
    assert!(
        line_text(&rows[line_row + 1].line).contains("explain this"),
        "the comment renders directly under its line: {:#?}",
        window_text(&state)
    );
    assert!(
        !rows[line_row + 1].is_selectable(),
        "comment rows are not cursor stops"
    );
}

#[test]
fn a_comment_never_drops_the_retained_render() {
    // A comment is drawn over the retained render, not into it.
    // Rebuilding for a comment would re-run syntax highlighting and
    // flash the "Rendering…" placeholder on the next frame.
    let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
    // Showing every file warms both files' blocks.
    state.show_whole(true);
    rebuild_window(&mut state);
    assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
    assert!(state.unstaged.cache.contains(cache_epoch(80), 1));

    let anchor = CommentAnchor {
        path: "src/b.txt".to_string(),
        side: LineSide::New,
        line: 1,
    };
    note(&mut state, &anchor, "look here");

    assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
    assert!(
        state.unstaged.cache.contains(cache_epoch(80), 1),
        "the commented file's render survives"
    );
    assert!(
        window_text(&state)
            .iter()
            .any(|row| row.contains("look here")),
        "and the comment is on screen"
    );
}

#[test]
fn y_copies_every_comment_in_sidebar_order() {
    let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
    state.sidebar.set_selected(0, 18);
    rebuild_window(&mut state);

    // Nothing to copy yet.
    let command = handle_key(&mut state, KeyCode::Char('y'), 18);
    assert_eq!(command, AppCommand::Continue);
    assert_eq!(state.status.as_deref(), Some("No comments to copy"));

    let in_b = CommentAnchor {
        path: "src/b.txt".to_string(),
        side: LineSide::New,
        line: 3,
    };
    let in_a = CommentAnchor {
        path: "src/a.txt".to_string(),
        side: LineSide::Old,
        line: 3,
    };
    note(&mut state, &in_b, "second");
    note(&mut state, &in_a, "first");

    let command = handle_key(&mut state, KeyCode::Char('y'), 18);
    let text = match command {
        AppCommand::CopyToClipboard(text) => text,
        other => panic!("expected a clipboard copy, got {other:?}"),
    };
    assert_eq!(state.status.as_deref(), Some("Copied 2 comments"));
    // Repo-relative paths, correct sides, sidebar order.
    assert!(
        text.contains("src/a.txt:3\n- const x = 1;\nfirst\n"),
        "text was:\n{text}"
    );
    assert!(
        text.contains("src/b.txt:3\n+ const x = 2;\nsecond\n"),
        "text was:\n{text}"
    );
    assert!(text.find("\nfirst\n").unwrap() < text.find("\nsecond\n").unwrap());
}

#[test]
fn shift_d_clears_every_comment_and_leaves_the_cache_untouched() {
    let mut state = diff_state(&[edited("src/a.txt"), edited("src/b.txt")]);
    state.show_whole(true);
    rebuild_window(&mut state);

    // Nothing to clear yet.
    let command = handle_key(&mut state, KeyCode::Char('D'), 18);
    assert_eq!(command, AppCommand::Continue);
    assert_eq!(state.status.as_deref(), Some("No comments to clear"));

    let anchor = CommentAnchor {
        path: "src/b.txt".to_string(),
        side: LineSide::New,
        line: 1,
    };
    note(&mut state, &anchor, "look here");
    assert!(
        window_text(&state)
            .iter()
            .any(|row| row.contains("look here"))
    );

    let command = handle_key(&mut state, KeyCode::Char('D'), 18);
    assert_eq!(command, AppCommand::Continue);
    assert_eq!(state.status.as_deref(), Some("Cleared 1 comment"));
    assert!(state.comments.is_empty());
    // Comments are an overlay: clearing must not evict the diff cache.
    assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
    assert!(state.unstaged.cache.contains(cache_epoch(80), 1));
    // The note is gone from screen after the overlay re-renders.
    rebuild_window(&mut state);
    assert!(
        !window_text(&state)
            .iter()
            .any(|row| row.contains("look here")),
        "the cleared note must be off screen"
    );

    // A following copy has nothing to emit.
    let command = handle_key(&mut state, KeyCode::Char('y'), 18);
    assert_eq!(command, AppCommand::Continue);
    assert_eq!(state.status.as_deref(), Some("No comments to copy"));
}

#[test]
fn a_failed_copy_is_reported_instead_of_success() {
    let mut state = diff_state(&[edited("app.rs")]);
    state.status = Some("Copied 1 comment".to_string());

    Mode::report_copy(&mut state, Err("no clipboard".to_string()));
    assert_eq!(state.status.as_deref(), Some("Copy failed: no clipboard"));

    Mode::report_copy(&mut state, Ok(()));
    assert_eq!(
        state.status.as_deref(),
        Some("Copy failed: no clipboard"),
        "a successful copy leaves the mode's own message in place"
    );
}

#[test]
fn the_open_editor_captures_keys_that_are_normally_bindings() {
    let mut state = diff_state(&[edited("app.rs")]);
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();

    assert!(!Mode::captures_text_input(&state));
    Mode::handle_key(&mut state, KeyCode::Char('c'), 18);
    assert!(
        Mode::captures_text_input(&state),
        "the shell must hand every key to the open editor"
    );

    for ch in "q?[]<>d".chars() {
        Mode::handle_key(&mut state, KeyCode::Char(ch), 18);
    }
    Mode::handle_key(&mut state, KeyCode::Enter, 18);

    assert!(!Mode::captures_text_input(&state));
    assert_eq!(state.comments.note(&anchor), Some("q?[]<>d"));
}

#[test]
fn clicking_a_diff_line_moves_the_cursor_there() {
    let mut state = diff_state(&[edited("app.rs")]);
    let last_line_row = state
        .unstaged
        .rows()
        .iter()
        .rposition(|row| row.is_selectable())
        .unwrap();

    // The pane body starts below its title row and rule.
    let mouse = make_mouse(
        MouseEventKind::Down(MouseButton::Left),
        50,
        (last_line_row + 2) as u16,
    );
    handle_mouse(&mut state, mouse, 18);
    assert_eq!(state.unstaged.cursor.row, last_line_row);

    // A click on the file header only focuses the pane.
    let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 50, 1);
    handle_mouse(&mut state, mouse, 18);
    assert_eq!(state.unstaged.cursor.row, last_line_row);
}

#[test]
fn a_wrapped_diff_line_still_takes_one_cursor_stop() {
    let mut state = diff_state(&[edited("app.rs")]);
    // A pane far narrower than the content wraps every diff line.
    state.unstaged.cached_width = 8;
    state.unstaged.cache.clear();
    rebuild_window(&mut state);

    let rows = state.unstaged.rows();
    let selectable = rows.iter().filter(|row| row.is_selectable()).count();
    assert_eq!(selectable, 4, "one stop per diff line, not per row");
    assert!(
        rows.len() > selectable + 3,
        "the narrow pane should have produced wrapped rows"
    );
}

#[test]
fn comments_follow_their_line_when_the_working_tree_shifts() {
    let mut state = diff_state(&[edited("app.rs")]);
    // Comment on the added line, `const x = 2;` at new line 3.
    for _ in 0..3 {
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    note(&mut state, &anchor, "look here");

    // Two lines are inserted above it, so the same text is now line 5.
    let shifted = ResolvedFile {
        file: file_diff("app.rs"),
        before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
        after: "line zero\nline half\nline one\nline two\nconst x = 2;\nline four\n".to_string(),
    };
    let model = model_from(&[shifted]);
    let sections = model.sections(&state.display_order);
    reanchor(&mut state.comments, &sections);
    state.model = model;
    state.unstaged.cache.clear();
    rebuild_window(&mut state);

    let moved = CommentAnchor {
        line: 5,
        ..anchor.clone()
    };
    assert_eq!(state.comments.note(&anchor), None);
    assert_eq!(state.comments.note(&moved), Some("look here"));
    // It still renders under its line, and is not outdated.
    let text = window_text(&state).join("\n");
    assert!(text.contains("look here"), "rendered as:\n{text}");
    assert!(!text.contains("outdated"), "rendered as:\n{text}");
}

#[test]
fn a_comment_whose_line_changed_under_it_renders_outdated() {
    let mut state = diff_state(&[edited("app.rs")]);
    for _ in 0..3 {
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }
    let anchor = state.unstaged.cursor_anchor().cloned().unwrap();
    note(&mut state, &anchor, "look here");

    // The commented line is rewritten in place: same number, new text,
    // and nothing else matches the snapshot, so it cannot be followed.
    state.model = model_from(&[ResolvedFile {
        file: file_diff("app.rs"),
        before: "line one\nline two\nconst x = 1;\nline four\n".to_string(),
        after: "line one\nline two\nconst x = 99;\nline four\n".to_string(),
    }]);
    let sections = state.model.sections(&state.display_order);
    reanchor(&mut state.comments, &sections);
    state.unstaged.cache.clear();
    rebuild_window(&mut state);

    let text = window_text(&state).join("\n");
    assert!(text.contains("look here"), "the note is kept:\n{text}");
    assert!(text.contains("outdated"), "and marked outdated:\n{text}");
}

#[test]
fn a_reload_keeps_the_cursor_on_its_diff_line() {
    let mut state = diff_state(&[edited("app.rs")]);
    for _ in 0..2 {
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }
    let before = state.unstaged.cursor_anchor().cloned().unwrap();

    // A reload rebuilds every row from scratch.
    state.unstaged.carry_over(&Default::default());
    rebuild_window(&mut state);

    assert_eq!(state.unstaged.cursor_anchor(), Some(&before));
}

#[test]
fn the_open_editor_shows_the_target_line_and_typed_text() {
    let mut state = diff_state(&[edited("src/app.rs")]);
    for _ in 0..2 {
        handle_key(&mut state, KeyCode::Char('j'), 18);
    }
    handle_key(&mut state, KeyCode::Char('c'), 18);
    type_text(&mut state, "look here");

    let screen = drawn_screen(&mut state);
    assert!(screen.contains("src/app.rs:3"), "screen was:\n{screen}");
    assert!(screen.contains("look here"));
    assert!(screen.contains("Enter save"));
}

#[test]
fn the_diff_pane_footer_shows_the_copy_status() {
    let mut state = diff_state(&[edited("app.rs")]);
    handle_key(&mut state, KeyCode::Char('y'), 18);
    assert!(drawn_screen(&mut state).contains("No comments to copy"));
}

/// Build a model from resolved files, as `make_state` does.
/// Draw one frame of Files mode and return the flattened screen text.
fn drawn_screen(mode: &mut FilesMode) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::{Constraint, Direction, Layout};

    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
    mode.assemble(Column::Unstaged, 67, &theme, DrawBudget::Fast);
    wait_for_render(&mut mode.unstaged);
    term.draw(|frame| {
        let area = frame.area();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(30), Constraint::Min(10)])
            .split(area);
        mode.draw(frame, cols[0], cols[1], &theme, DrawBudget::Full);
    })
    .unwrap();
    term.backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn error_mode_draws_message_not_no_changes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::{Constraint, Direction, Layout};

    let theme = Theme::default();
    let mut mode = FilesMode::error(
        &theme,
        80,
        "missing index blob deadbeef\nhint: try again".to_string(),
    );
    let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
    term.draw(|f| {
        let area = f.area();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(28), Constraint::Min(10)])
            .split(area);
        mode.draw(f, cols[0], cols[1], &theme, DrawBudget::Full);
    })
    .unwrap();
    let text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        text.contains("missing index blob"),
        "error message missing: {text:?}"
    );
    assert!(
        text.contains("hint: try again"),
        "hint line missing: {text:?}"
    );
    assert!(
        !text.contains("No local changes."),
        "error state must not show the clean message: {text:?}"
    );
}

#[test]
fn pane_at_returns_correct_focus() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "a\n".to_string(),
        after: "b\n".to_string(),
    }];
    let state = make_state_with_rects(&resolved);
    assert_eq!(pane_at(&state, 5, 5), Some(Focus::Sidebar));
    assert_eq!(pane_at(&state, 50, 5), Some(Focus::Diff));
    assert_eq!(pane_at(&state, 200, 200), None);
}

#[test]
fn click_focuses_pane() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "a\n".to_string(),
        after: "b\n".to_string(),
    }];
    let mut state = make_state_with_rects(&resolved);
    assert_eq!(state.focus, Focus::Sidebar);

    let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 50, 5);
    handle_mouse(&mut state, mouse, 18);
    assert_eq!(state.focus, Focus::Diff);

    let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 5, 5);
    handle_mouse(&mut state, mouse, 18);
    assert_eq!(state.focus, Focus::Sidebar);
}

#[test]
fn click_outside_panes_is_noop() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "a\n".to_string(),
        after: "b\n".to_string(),
    }];
    let mut state = make_state_with_rects(&resolved);
    state.focus = Focus::Sidebar;
    let mouse = make_mouse(MouseEventKind::Down(MouseButton::Left), 200, 200);
    handle_mouse(&mut state, mouse, 18);
    assert_eq!(state.focus, Focus::Sidebar);
}

#[test]
fn selected_path_none_without_repo() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "a\n".to_string(),
        after: "b\n".to_string(),
    }];
    let state = make_state(&resolved);
    // Without a repo there is no on-disk path.
    assert_eq!(Mode::selected_path(&state), None);
}

#[test]
fn a_new_watcher_restarts_the_language_servers_that_watch_files() {
    let dir = tempfile::tempdir().unwrap();
    let _repo = init_repo(dir.path());
    let mut state = FilesMode::discover_at(dir.path(), &Theme::default(), 80, Backend::Git);
    let (lsp, record) = crate::lsp::fake::lsp(
        dir.path(),
        serde_json::json!({}),
        crate::lsp::fake::watching(serde_json::json!([{ "globPattern": "**/*.rs" }])),
    );
    state.attach_servers(Some((lsp.clone(), dir.path().to_path_buf())));
    lsp.warm(deltoids::Language::Rust);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !record.replied("register") {
        assert!(std::time::Instant::now() < deadline, "never registered");
        std::thread::sleep(std::time::Duration::from_millis(5));
        lsp.poll();
    }

    // No healthy watcher: what changed until a new one runs is unknown.
    state._watcher = None;
    Mode::watch(&mut state).unwrap();
    lsp.poll();
    assert_eq!(record.launches(), 2);
}

#[test]
fn selected_path_joins_workdir_for_selected_file() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "init");
    std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
    stage_all(&repo);

    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let input = wrapper.repo().working_tree_diff().unwrap();
    let model = build_model(
        &input,
        Some(wrapper.repo()),
        std::collections::HashMap::new(),
    );
    let expected = wrapper.repo().workdir().unwrap().join("a.txt");
    let state = FilesMode::new(
        model,
        Patches::net(&input),
        Some(wrapper),
        &Theme::default(),
        80,
    );

    assert_eq!(Mode::selected_path(&state), Some(expected));
}

/// The reload viewport used by the startup self-heal tests.
fn reload_vp() -> Viewport {
    Viewport {
        height: 20,
        diff_width: 80,
    }
}

#[test]
fn staging_only_reload_updates_the_view_once() {
    let dir = tempfile::tempdir().unwrap();
    let raw = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
    stage_all(&raw);
    commit_index(&raw, "initial");
    std::fs::write(dir.path().join("a.txt"), "after\n").unwrap();
    raw.blob(b"after\n");
    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let (input, model) = FilesMode::try_model(&wrapper).unwrap();
    let theme = theme();
    let mut mode = FilesMode::new(model, input.clone(), Some(wrapper), &theme, 80);
    let selected = mode.selected_path();
    assert!(!mode.reload(reload_vp(), &theme).unwrap());
    stage_all(&raw);
    assert!(mode.reload(reload_vp(), &theme).unwrap());
    assert_eq!(mode.last_input, input);
    assert_eq!(mode.selected_path(), selected);
    let status = mode.model.stages.get("a.txt").unwrap();
    assert_eq!(status.staged, Some(crate::sidebar::ChangeKind::Modified));
    assert_eq!(status.unstaged, None);
    assert!(!mode.reload(reload_vp(), &theme).unwrap());
}

#[test]
fn failed_snapshot_retains_live_view_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let raw = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
    stage_all(&raw);
    commit_index(&raw, "initial");
    std::fs::write(dir.path().join("a.txt"), "after\n").unwrap();
    raw.blob(b"after\n");
    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let (input, model) = FilesMode::try_model(&wrapper).unwrap();
    let stages = model.stages.clone();
    let theme = theme();
    let mut mode = FilesMode::new(model, input.clone(), Some(wrapper), &theme, 80);
    let reference = raw.git(&["symbolic-ref", "HEAD"]);
    let path = raw.git_dir().join(reference);
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, "not-an-object-id\n").unwrap();
    assert!(!mode.reload(reload_vp(), &theme).unwrap());
    assert_eq!(mode.last_input, input);
    assert_eq!(mode.model.stages, stages);
    assert!(mode.retry_reload());
    std::fs::write(path, original).unwrap();
    assert!(!mode.reload(reload_vp(), &theme).unwrap());
    assert!(!mode.retry_reload());
}

#[test]
fn snapshot_failure_at_startup_recovers_from_loading() {
    let dir = tempfile::tempdir().unwrap();
    let raw = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "before\n").unwrap();
    stage_all(&raw);
    commit_index(&raw, "initial");
    let path = raw.git_dir().join(raw.git(&["symbolic-ref", "HEAD"]));
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, "not-an-object-id\n").unwrap();
    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    assert!(FilesMode::try_model(&wrapper).is_err());
    let theme = theme();
    let mut mode = FilesMode::loading(wrapper, &theme, 80);
    assert!(!mode.reload(reload_vp(), &theme).unwrap());
    assert!(mode.startup_pending);
    std::fs::write(path, original).unwrap();
    assert!(mode.reload(reload_vp(), &theme).unwrap());
    assert!(!mode.startup_pending);
    assert!(!mode.retry_reload());
}

#[test]
fn loading_and_build_errors_are_never_clean() {
    let theme = Theme::default();
    assert!(FilesMode::empty(&theme, 80).is_clean());
    assert!(!FilesMode::error(&theme, 80, "boom".into()).is_clean());
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let vcs = Vcs::discover_at(dir.path()).unwrap();
    assert!(!FilesMode::loading(vcs, &theme, 80).is_clean());
}

#[test]
fn loading_mode_is_reloadable_and_self_heals_to_live_diff() {
    // A repo-backed startup that opened in Loading is non-static and
    // reloadable; the first successful reload promotes it to a live
    // diff and clears the loading banner. This is the deterministic
    // proof of the startup self-heal.
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "init");
    std::fs::write(dir.path().join("a.txt"), "world\n").unwrap();
    stage_all(&repo);

    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let theme = Theme::default();
    let mut mode = FilesMode::loading(wrapper, &theme, 80);

    assert!(mode.vcs.is_some(), "loading mode must be reloadable");
    assert!(mode.startup_pending, "loading mode is pending");
    assert!(mode.model.files.is_empty(), "loading mode has no files yet");

    let changed = mode.reload(reload_vp(), &theme).unwrap();
    assert!(changed, "first successful reload must rebuild");
    assert!(
        !mode.startup_pending,
        "a live diff clears the loading state"
    );
    assert_eq!(mode.model.files.len(), 1, "the diff is now live");
    assert_eq!(
        crate::sidebar::display_path(&mode.model.files[0].file),
        "a.txt"
    );
}

#[test]
fn loading_mode_resolves_clean_tree_to_no_changes() {
    // A startup that opened Loading but whose tree is actually clean
    // resolves out of Loading on the first tick (an Unchanged outcome
    // at the empty sentinel confirms a clean tree).
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "init");

    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let theme = Theme::default();
    let mut mode = FilesMode::loading(wrapper, &theme, 80);

    let changed = mode.reload(reload_vp(), &theme).unwrap();
    assert!(changed, "leaving Loading changes the visible state");
    assert!(
        !mode.startup_pending,
        "a confirmed clean tree leaves Loading"
    );
    assert!(mode.vcs.is_some(), "a clean tree is still watchable");
}

#[test]
fn loading_mode_keeps_loading_on_failure_within_window() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let theme = Theme::default();
    let mut mode = FilesMode::loading(wrapper, &theme, 80);

    // A fresh failure (loading_since is now) must not degrade.
    let changed = mode.resolve_reload(
        ReloadOutcome::Failed("transient race".to_string()),
        &theme,
        80,
    );
    assert!(!changed);
    assert!(mode.startup_pending, "a fresh failure keeps Loading");
    assert!(mode.vcs.is_some(), "a fresh failure stays reloadable");
}

#[test]
fn loading_mode_degrades_to_error_after_window() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let wrapper = Vcs::discover_at(dir.path()).unwrap();
    let theme = Theme::default();
    let mut mode = FilesMode::loading(wrapper, &theme, 80);

    // Pretend the loading window has already elapsed (the machine has
    // been up far longer than the timeout, so this never underflows).
    mode.loading_since = Some(Instant::now() - STARTUP_LOADING_TIMEOUT * 2);

    let changed = mode.resolve_reload(
        ReloadOutcome::Failed("failed to read working-tree snapshot".to_string()),
        &theme,
        80,
    );
    assert!(changed, "the error state requires a repaint");
    assert!(
        mode.vcs.is_none(),
        "a failure that persists past the window degrades to a static error"
    );
    assert!(
        !mode.startup_pending,
        "the degraded state is no longer loading"
    );
}
