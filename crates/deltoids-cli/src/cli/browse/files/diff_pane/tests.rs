use super::*;
use crate::cli::browse::files::model::ResolvedFile;
use crate::cli::browse::files::test_support::*;

fn cache_epoch(width: usize) -> CacheEpoch {
    CacheEpoch {
        width,
        // Match the theme the render path keys on (test_support `theme()`),
        // so a render-produced epoch compares equal to this helper's.
        syntax_theme: deltoids::theme_name_key(&theme().syntax_theme_name),
    }
}
use crate::cli::browse::files::{Focus, handle_key};
use crate::cli::browse::scroll::SCROLL_STEP_LARGE;

fn commit(message: &str) -> git::Commit {
    git::Commit {
        id: "c4b48c0d58e6c879f3e5287150a98f32e4a81f76".into(),
        short_id: "c4b48c0".into(),
        summary: message.lines().next().unwrap_or_default().into(),
        message: message.into(),
        author: "Juan Ibiapina".into(),
        email: "juanibiapina@gmail.com".into(),
        time: 1_791_896_835,
    }
}

fn header_text(commit: &git::Commit, width: usize) -> Vec<String> {
    commit_header(commit, width, &Theme::default())
        .iter()
        .map(Line::to_string)
        .collect()
}

#[test]
fn the_commit_header_reads_like_git_show() {
    let commit = commit("style(tui): fit the help row\n\nIt wrapped.\n");

    assert_eq!(
        header_text(&commit, 80),
        [
            "commit c4b48c0d58e6c879f3e5287150a98f32e4a81f76",
            "Author: Juan Ibiapina <juanibiapina@gmail.com>",
            format!("Date:   {}", git_date(1_791_896_835, &TimeZone::system())).as_str(),
            "",
            "    style(tui): fit the help row",
            "",
            "    It wrapped.",
            "",
        ]
    );
}

#[test]
fn dates_read_like_git_in_the_given_zone() {
    let berlin = TimeZone::fixed(jiff::tz::offset(2));

    assert_eq!(
        git_date(1_791_896_835, &berlin),
        "Tue Oct 13 15:07:15 2026 +0200"
    );
    assert_eq!(git_date(0, &TimeZone::UTC), "Thu Jan 1 00:00:00 1970 +0000");
}

#[test]
fn long_message_lines_wrap_under_the_indent() {
    let commit = commit("one two three four");

    assert_eq!(
        header_text(&commit, 14)[4..],
        ["    one two", "    three four", ""]
    );
}

/// Concatenate every cell symbol of a rendered `TestBackend` buffer.
fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
    buffer.content().iter().map(|c| c.symbol()).collect()
}

#[test]
fn empty_model_state_has_empty_display_order() {
    // Guards the startup empty-state render path: a clean repo opens
    // the TUI with no files, and the diff render keys the "No local
    // changes." message off `display_order.is_empty()`.
    let state = make_state(&[]);
    assert!(
        state.display_order.is_empty(),
        "expected empty display order for a zero-file model"
    );
}

#[test]
fn empty_error_state_renders_message_not_no_changes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut pane = DiffPane::new(Column::Unstaged, 80);
    pane.set_empty_error("missing index blob deadbeef\nhint: try again".to_string());

    let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
    term.draw(|f| {
        let area = f.area();
        pane.render(f, area, false, &theme(), None);
    })
    .unwrap();
    let text = buffer_text(term.backend().buffer());
    assert!(
        text.contains("missing index blob"),
        "expected error message in: {text:?}"
    );
    assert!(
        text.contains("hint: try again"),
        "expected the hint line in: {text:?}"
    );
    assert!(
        !text.contains("No local changes."),
        "error state must not show the clean message: {text:?}"
    );
}

#[test]
fn empty_loading_state_renders_loading_not_no_changes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut pane = DiffPane::new(Column::Unstaged, 80);
    pane.set_empty_loading();

    let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
    term.draw(|f| {
        let area = f.area();
        pane.render(f, area, false, &theme(), None);
    })
    .unwrap();
    let text = buffer_text(term.backend().buffer());
    assert!(
        text.contains("Loading"),
        "loading state shows the loading line: {text:?}"
    );
    assert!(
        !text.contains("No local changes."),
        "loading state must not show the clean message: {text:?}"
    );
}

#[test]
fn file_overview_marks_wrapped_changes_in_both_layouts_and_palettes() {
    use crate::cli::browse::mode::Mode;
    use deltoids::ColorMode;
    use ratatui::{Terminal, backend::TestBackend};

    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: format!("context\n{}\n", "old ".repeat(20)),
        after: format!("context\n{}\n", "new ".repeat(20)),
    }];
    let mut state = make_state(&resolved);
    for mode in [ColorMode::Dark, ColorMode::Light] {
        let theme = Theme::for_mode(mode);
        let mut terminal = Terminal::new(TestBackend::new(60, 40)).unwrap();
        assemble_unstaged(
            &mut state.unstaged,
            &state.model,
            &state.sidebar,
            27,
            &theme,
        );
        wait_for_render(&mut state.unstaged);
        terminal
            .draw(|frame| {
                state.draw(
                    frame,
                    Rect::new(0, 0, 30, 40),
                    Rect::new(30, 0, 30, 40),
                    &theme,
                    DrawBudget::Full,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let added_count = (1..39)
            .filter(|&y| {
                buffer[(58, y)].symbol() == "█"
                    && buffer[(58, y)].fg == rgb_to_color(theme.status_added)
            })
            .count();
        let removed_count = (1..39)
            .filter(|&y| {
                buffer[(58, y)].symbol() == "█"
                    && buffer[(58, y)].fg == rgb_to_color(theme.status_deleted)
            })
            .count();
        assert!(added_count > 1);
        assert!(removed_count > 1);
        assert_eq!(state.unstaged.cached_width, 27);
    }
}

#[test]
fn the_focused_pane_paints_the_cursor_row() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "one\ntwo\n".to_string(),
        after: "one\nTWO\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    let _ = state.visible_diff_window(DrawBudget::Full);
    let draw = |focused: bool, pane: &mut DiffPane| {
        let mut term = Terminal::new(TestBackend::new(60, 20)).unwrap();
        term.draw(|f| {
            let area = f.area();
            pane.render(f, area, focused, &theme(), None);
        })
        .unwrap();
        term
    };
    draw(false, &mut state.unstaged);
    let cursor_row = state.unstaged.cursor.row;

    let selection_bg = rgb_to_color(theme().selection_bg);
    let bg_of_row = |focused: bool, pane: &mut DiffPane| {
        let term = draw(focused, pane);
        // The body starts below the title row and its rule.
        let y = (cursor_row + 2) as u16;
        term.backend().buffer()[(1, y)].style().bg
    };

    assert_eq!(
        bg_of_row(true, &mut state.unstaged),
        Some(selection_bg),
        "the focused pane highlights the line the cursor is on"
    );
    assert_ne!(
        bg_of_row(false, &mut state.unstaged),
        Some(selection_bg),
        "an unfocused pane draws no cursor"
    );
}

#[test]
fn empty_default_state_renders_no_changes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut pane = DiffPane::new(Column::Unstaged, 80);
    let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
    term.draw(|f| {
        let area = f.area();
        pane.render(f, area, false, &theme(), None);
    })
    .unwrap();
    let text = buffer_text(term.backend().buffer());
    assert!(
        text.contains("No local changes."),
        "default empty state shows the clean message: {text:?}"
    );
}

#[test]
fn new_state_defers_highlighting_but_populates_sidebar() {
    // First paint: the diff cache is empty (highlighting deferred) but
    // the sidebar already has every file's row (counts present).
    let resolved = vec![resolved("a.txt"), resolved("b.txt")];
    let state = make_state(&resolved);
    assert!(
        state.unstaged.cache.is_empty(),
        "diff cache should start empty (highlighting deferred)"
    );
    assert_eq!(state.sidebar.display_order().len(), 2);
}

#[test]
fn diff_cache_retains_blocks_across_selection_changes() {
    let mut cache = DiffCache::default();
    let e = cache_epoch(80);
    cache.insert(e, 0, vec![DiffRow::plain(Line::from("a"))]);
    cache.insert(
        e,
        1,
        vec![
            DiffRow::plain(Line::from("b")),
            DiffRow::plain(Line::from("b2")),
        ],
    );

    // Both files stay retained: revisiting the first is a cache hit.
    assert!(cache.contains(e, 0));
    assert!(cache.contains(e, 1));
    assert_eq!(cache.get(e, 0).map(|l| l.len()), Some(1));
    assert_eq!(cache.get(e, 1).map(|l| l.len()), Some(2));
}

#[test]
fn diff_cache_width_change_clears_store() {
    let mut cache = DiffCache::default();
    cache.insert(cache_epoch(80), 0, vec![DiffRow::plain(Line::from("a"))]);
    assert!(cache.contains(cache_epoch(80), 0));

    // A different width drops the stale block and rebuilds at the new width.
    assert!(!cache.contains(cache_epoch(79), 0));
    assert!(cache.get(cache_epoch(79), 0).is_none());
    cache.insert(cache_epoch(79), 1, vec![DiffRow::plain(Line::from("b"))]);
    assert!(!cache.contains(cache_epoch(79), 0));
    assert!(cache.contains(cache_epoch(79), 1));
}

#[test]
fn diff_cache_syntax_theme_change_clears_store() {
    let mut cache = DiffCache::default();
    let mono = CacheEpoch {
        width: 80,
        syntax_theme: "Monokai Extended",
    };
    let tokyo = CacheEpoch {
        syntax_theme: "TokyoNight",
        ..mono
    };
    cache.insert(mono, 0, vec![DiffRow::plain(Line::from("a"))]);
    assert!(cache.contains(mono, 0));
    // A live theme switch changes the epoch, so the store is dropped and
    // every block re-highlights under the new theme.
    assert!(!cache.contains(tokyo, 0));
}

#[test]
fn a_single_file_window_shows_its_hunks_without_a_header() {
    let resolved = vec![ResolvedFile {
        file: file_diff("foo.txt"),
        before: "hello\n".to_string(),
        after: "world\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    let window = state.visible_diff_window(DrawBudget::Full);
    let texts: Vec<String> = window.iter().map(line_text).collect();

    assert!(
        !texts.iter().any(|t| t.contains("foo.txt")),
        "the name is on the border, not in the body: {texts:#?}"
    );
    assert!(texts.iter().any(|t| t.contains("hello")), "{texts:#?}");
    assert!(texts.iter().any(|t| t.contains("world")), "{texts:#?}");
    assert_eq!(window_files(&state), ["foo.txt"]);
}

#[test]
fn assemble_window_renders_symlink_view_for_symlink_file() {
    use deltoids::parse::{FileDiff, RawHunk, RawLine, RawLineKind};

    let file = FileDiff {
        preamble: Vec::new(),
        old_path: "link.txt".to_string(),
        new_path: "link.txt".to_string(),
        rename_from: None,
        old_hash: None,
        new_hash: None,
        old_mode: None,
        new_mode: Some("120000".to_string()),
        hunks: vec![RawHunk {
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
            lines: vec![RawLine {
                kind: RawLineKind::Added,
                content: "a.txt".to_string(),
            }],
        }],
    };
    let resolved = vec![ResolvedFile {
        file,
        before: String::new(),
        after: String::new(),
    }];
    let mut state = make_state(&resolved);
    let window = state.visible_diff_window(DrawBudget::Full);
    let texts: Vec<String> = window.iter().map(line_text).collect();
    assert!(
        texts.iter().any(|t| t.contains("symlink created")),
        "expected the symlink view, got: {texts:#?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("\u{2192} a.txt")),
        "expected the symlink body, got: {texts:#?}"
    );
}

#[test]
fn assemble_window_renders_typechange_note_for_type_change() {
    // A regular file → symlink type change renders as a content diff
    // plus a note clarifying the file became a symlink.
    let mut file = file_diff("f.txt");
    file.preamble = vec!["old mode 100644".to_string(), "new mode 120000".to_string()];
    let resolved = vec![ResolvedFile {
        file,
        before: "hello\nworld\n".to_string(),
        after: "target.txt\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    let texts: Vec<String> = state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("type change: regular file \u{2192} symlink")),
        "expected the type-change note, got: {texts:#?}"
    );
    // The content diff still renders alongside the note.
    assert!(
        texts.iter().any(|t| t.contains("hello")),
        "expected the removed content, got: {texts:#?}"
    );
    // Only the note box is drawn: no redundant per-hunk line-number
    // box (which would add a second box-top line ending in `╮`).
    let box_tops = texts.iter().filter(|t| t.ends_with('╮')).count();
    assert_eq!(box_tops, 1, "expected exactly one box, got: {texts:#?}");
}

#[test]
fn assemble_window_renders_binary_placeholder() {
    let resolved = vec![binary_resolved("bin")];
    let mut state = make_state(&resolved);
    let window = state.visible_diff_window(DrawBudget::Full);
    let texts: Vec<String> = window.iter().map(line_text).collect();
    assert!(
        texts.iter().any(|t| t.contains("Binary file")),
        "expected the binary placeholder, got: {texts:#?}"
    );
    assert!(
        !texts.iter().any(|t| t.starts_with("@@")),
        "binary body must render no hunk lines, got: {texts:#?}"
    );
}

#[test]
fn assemble_window_renders_submodule_placeholder() {
    let resolved = vec![submodule_resolved("sub", "399c80dabc", "099e72cdef")];
    let mut state = make_state(&resolved);
    let window = state.visible_diff_window(DrawBudget::Full);
    let texts: Vec<String> = window.iter().map(line_text).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Submodule") && t.contains("399c80d") && t.contains("099e72c")),
        "expected the submodule placeholder with short commits, got: {texts:#?}"
    );
    assert!(
        !texts.iter().any(|t| t.starts_with("@@")),
        "submodule body must render no hunk lines, got: {texts:#?}"
    );
}

#[test]
fn assemble_window_renders_typechange_note_and_submodule_placeholder() {
    let resolved = vec![submodule_typechange_resolved("sub", "099e72cdef")];
    let mut state = make_state(&resolved);
    let texts: Vec<String> = state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("type change: regular file \u{2192} submodule")),
        "expected the type-change note, got: {texts:#?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Submodule") && t.contains("099e72c")),
        "expected the submodule placeholder below the note, got: {texts:#?}"
    );
}

#[test]
fn completed_render_is_retained() {
    let resolved = vec![resolved("a.txt")];
    let mut state = make_state(&resolved);
    assert!(state.unstaged.cache.is_empty());

    // The test helper waits for completion before reading retained rows.
    let _ = state.visible_diff_window(DrawBudget::Full);
    assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
}

#[test]
fn fast_frame_starts_rendering_and_completion_is_usable_without_settling() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "hello\n".to_string(),
        after: "world\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    assert!(state.unstaged.cache.is_empty());

    // An uncached file submits work and immediately shows a placeholder.
    let window = state.visible_diff_window(DrawBudget::Fast);
    let texts: Vec<String> = window.iter().map(line_text).collect();
    assert!(
        texts.iter().any(|t| t.contains("Rendering")),
        "placeholder should show a Rendering line, got: {texts:#?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("hello")),
        "placeholder must not highlight the diff body, got: {texts:#?}"
    );
    assert!(
        state.unstaged.cache.is_empty(),
        "Fast frame must not cache the file"
    );

    wait_for_render(&mut state.unstaged);
    let ready = state.visible_diff_window(DrawBudget::Fast);
    assert!(ready.iter().any(|line| line_text(line).contains("world")));
    assert!(state.unstaged.cache.contains(cache_epoch(80), 0));
}

#[test]
fn the_title_shows_the_files_syntax_support() {
    let border = |path: &str| -> String {
        let resolved = vec![ResolvedFile {
            file: file_diff(path),
            before: "val x = 1\n".to_string(),
            after: "val x = 2\n".to_string(),
        }];
        let mut state = make_state(&resolved);
        crate::cli::browse::test_screen::screen(&mut state).remove(0)
    };
    let kotlin = border("Main.kt");
    assert!(kotlin.contains("Kotlin"), "{kotlin}");
    let docker = border("Dockerfile");
    assert!(docker.contains("Dockerfile · no scope context"), "{docker}");
    let plain = border("notes.txt");
    let after_name = plain.split("notes.txt").nth(1).unwrap_or_default();
    assert_eq!(after_name.trim(), "", "plain text has no badge: {plain}");
}

#[test]
fn a_window_of_several_files_divides_them_in_display_order() {
    let resolved = vec![resolved("b.txt"), resolved("a.txt")];
    let mut state = make_state(&resolved);
    state.show_whole(true);
    let texts: Vec<String> = state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    let divider = |path: &str| {
        texts
            .iter()
            .position(|t| t.starts_with(&format!("── {path} ─")))
            .unwrap_or_else(|| panic!("no divider for {path}: {texts:#?}"))
    };
    assert!(divider("a.txt") < divider("b.txt"));
}

#[test]
fn a_rename_is_named_old_to_new_in_the_title() {
    let mut f = file_diff("new.txt");
    f.old_path = "old.txt".to_string();
    f.rename_from = Some("old.txt".to_string());
    let resolved = vec![ResolvedFile {
        file: f,
        before: "x\n".to_string(),
        after: "y\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    let border = crate::cli::browse::test_screen::screen(&mut state).remove(0);
    assert!(border.contains("│ old.txt → new.txt "), "{border}");
}

#[test]
fn handle_key_j_in_diff_focus_walks_diff_lines_and_follows_them() {
    // Build a diff with enough lines to scroll.
    let f = file_diff("a.txt");
    let resolved = vec![ResolvedFile {
        file: f,
        before: (0..50).map(|i| format!("line {i}\n")).collect::<String>(),
        after: (0..50).map(|i| format!("line {i}!\n")).collect::<String>(),
    }];
    let mut state = make_state(&resolved);
    // Prime the window so the cursor has rows to walk.
    let _ = state.visible_diff_window(DrawBudget::Full);
    state.focus = Focus::Diff;

    let first = state
        .unstaged
        .cursor_anchor()
        .cloned()
        .expect("a diff line");
    handle_key(&mut state, KeyCode::Char('j'), 4);
    let second = state
        .unstaged
        .cursor_anchor()
        .cloned()
        .expect("a diff line");
    assert_ne!(first, second, "j moves to the next diff line");
    // The pane scrolls only as much as it takes to keep it visible.
    assert!(state.unstaged.cursor.row >= state.unstaged.cursor.scroll);
    assert!(state.unstaged.cursor.row < state.unstaged.cursor.scroll + 4);
}

#[test]
fn handle_key_capital_j_scrolls_diff_in_sidebar_focus() {
    let f = file_diff("a.txt");
    let resolved = vec![ResolvedFile {
        file: f,
        before: (0..50).map(|i| format!("line {i}\n")).collect::<String>(),
        after: (0..50).map(|i| format!("line {i}!\n")).collect::<String>(),
    }];
    let mut state = make_state(&resolved);
    let _ = state.visible_diff_window(DrawBudget::Full);
    // Stay in Sidebar focus; Shift+J should still scroll the diff.
    assert_eq!(state.focus, Focus::Sidebar);
    handle_key(&mut state, KeyCode::Char('J'), 4);
    assert_eq!(state.unstaged.cursor.scroll, SCROLL_STEP_LARGE);
}

/// The files whose lines the unstaged window draws, in order.
fn window_files(state: &super::super::FilesMode) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for anchor in state
        .unstaged
        .rows()
        .iter()
        .filter_map(|row| row.anchor.as_ref())
    {
        if !files.contains(&anchor.path) {
            files.push(anchor.path.clone());
        }
    }
    files
}

#[test]
fn a_drawn_diff_has_no_footer() {
    let resolved = vec![ResolvedFile {
        file: file_diff("a.txt"),
        before: "a\n".to_string(),
        after: "b\n".to_string(),
    }];
    let mut state = make_state(&resolved);
    let _ = state.visible_diff_window(DrawBudget::Full);
    assert_eq!(state.unstaged.footer(), None);
}

#[test]
fn scroll_on_diff_scrolls_content() {
    let f = file_diff("a.txt");
    let resolved = vec![ResolvedFile {
        file: f,
        before: (0..50).map(|i| format!("line {i}\n")).collect::<String>(),
        after: (0..50).map(|i| format!("line {i}!\n")).collect::<String>(),
    }];
    let mut state = make_state_with_rects(&resolved);
    let _ = state.visible_diff_window(DrawBudget::Full);
    state.focus = Focus::Diff;
    let before = state.unstaged.cursor.scroll;

    let mouse = make_mouse(crossterm::event::MouseEventKind::ScrollDown, 50, 5);
    crate::cli::browse::files::handle_mouse(&mut state, mouse, 18);
    assert!(state.unstaged.cursor.scroll > before);

    let after_down = state.unstaged.cursor.scroll;
    let mouse = make_mouse(crossterm::event::MouseEventKind::ScrollUp, 50, 5);
    crate::cli::browse::files::handle_mouse(&mut state, mouse, 18);
    assert!(state.unstaged.cursor.scroll < after_down);
}

#[test]
fn shift_horizontal_wheel_steps_files_over_diff() {
    let resolved: Vec<_> = ["a.txt", "b.txt", "c.txt"]
        .into_iter()
        .map(|path| ResolvedFile {
            file: file_diff(path),
            before: "old\n".to_string(),
            after: "new\n".to_string(),
        })
        .collect();
    let mut state = make_state_with_rects(&resolved);
    state.focus = Focus::Diff;
    state.unstaged.cursor.scroll = 4;

    let right = make_mouse_mods(
        crossterm::event::MouseEventKind::ScrollRight,
        50,
        5,
        crossterm::event::KeyModifiers::SHIFT,
    );
    crate::cli::browse::files::handle_mouse(&mut state, right, 18);
    assert_eq!(state.sidebar.selected_file_index(), Some(1));
    assert_eq!(state.unstaged.cursor.scroll, 0);
    assert_eq!(state.focus, Focus::Diff);

    crate::cli::browse::files::handle_mouse(&mut state, right, 18);
    assert_eq!(state.sidebar.selected_file_index(), Some(2));
    crate::cli::browse::files::handle_mouse(&mut state, right, 18);
    assert_eq!(state.sidebar.selected_file_index(), Some(2));

    let left = make_mouse_mods(
        crossterm::event::MouseEventKind::ScrollLeft,
        50,
        5,
        crossterm::event::KeyModifiers::SHIFT,
    );
    crate::cli::browse::files::handle_mouse(&mut state, left, 18);
    assert_eq!(state.sidebar.selected_file_index(), Some(1));
    crate::cli::browse::files::handle_mouse(
        &mut state,
        make_mouse(crossterm::event::MouseEventKind::ScrollRight, 50, 5),
        18,
    );
    assert_eq!(state.sidebar.selected_file_index(), Some(1));
}

#[test]
fn ctrl_scroll_on_diff_moves_sidebar() {
    // Hovering the diff with Ctrl held redirects the wheel to the
    // sidebar list instead of scrolling the diff.
    let resolved = vec![
        ResolvedFile {
            file: file_diff("a.txt"),
            before: "a1\n".to_string(),
            after: "a2\n".to_string(),
        },
        ResolvedFile {
            file: file_diff("b.txt"),
            before: "b1\n".to_string(),
            after: "b2\n".to_string(),
        },
    ];
    let mut state = make_state_with_rects(&resolved);
    let _ = state.visible_diff_window(DrawBudget::Full);
    let initial = state.sidebar.selected();
    let diff_before = state.unstaged.cursor.scroll;

    // Cursor over the diff (col 50), Ctrl held.
    let mouse = make_mouse_mods(
        crossterm::event::MouseEventKind::ScrollDown,
        50,
        5,
        crossterm::event::KeyModifiers::CONTROL,
    );
    crate::cli::browse::files::handle_mouse(&mut state, mouse, 18);

    assert!(
        state.sidebar.selected() > initial,
        "ctrl+scroll should move the sidebar selection"
    );
    assert_eq!(
        state.unstaged.cursor.scroll, diff_before,
        "ctrl+scroll should not scroll the diff"
    );
}
