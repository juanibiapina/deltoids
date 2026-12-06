use super::*;
use crate::sidebar::test_support::*;
use deltoids::parse::FileDiff;
use deltoids::render_tui::rgb_to_color;

#[test]
fn navigation_highlights_only_the_selected_row() {
    let diffs = [fd("a/one.rs"), fd("a/two.rs"), fd("b/three.rs")];
    let files: Vec<_> = diffs
        .iter()
        .map(|file| SidebarFile {
            file,
            added: 2,
            deleted: 1,
            stage: None,
        })
        .collect();
    let theme = theme();
    let mut sidebar = Sidebar::build_with_icons(&files, &theme, IconMode::Off);
    for target in [sidebar.row_count() - 1, 0, 2, 1] {
        sidebar.set_selected(target, 2);
        for (index, line) in sidebar.rows().iter().enumerate() {
            let expected =
                (index == target).then(|| deltoids::render_tui::rgb_to_color(theme.selection_bg));
            assert!(line.spans.iter().all(|span| span.style.bg == expected));
        }
    }
}

#[test]
fn staging_refresh_matches_a_fresh_sidebar_and_preserves_navigation_and_totals() {
    let diffs = [fd("a/src/one.rs"), fd("a/tests/two.rs"), fd("b/three.rs")];
    let unstaged = Some(StageStatus {
        staged: None,
        unstaged: Some(ChangeKind::Modified),
    });
    let mut files: Vec<_> = diffs
        .iter()
        .map(|file| SidebarFile {
            file,
            added: 7,
            deleted: 3,
            stage: unstaged,
        })
        .collect();
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert!(sidebar.select_directory_path("a/", 2));
    let position = (sidebar.selected(), sidebar.scroll());
    let totals = sidebar.totals();
    files[0].stage = Some(StageStatus {
        staged: Some(ChangeKind::Modified),
        unstaged: None,
    });
    sidebar.update_staging(&files.iter().map(|file| file.stage).collect::<Vec<_>>());
    let mut expected = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert!(expected.select_directory_path("a/", 2));
    assert_eq!(sidebar.rows(), expected.rows());
    assert_eq!((sidebar.selected(), sidebar.scroll()), position);
    assert_eq!(sidebar.totals(), totals);
}

#[test]
fn build_selects_first_file_skipping_dir_header() {
    let a = fd("src/a.rs");
    let files = vec![SidebarFile {
        file: &a,
        added: 0,
        deleted: 0,
        stage: None,
    }];
    let sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    // rows: src/ , a.rs — selected should be 1
    assert_eq!(sidebar.selected(), 1);
    assert_eq!(sidebar.selected_file_index(), Some(0));
}

#[test]
fn move_down_advances_one_row_including_dirs() {
    // Layout:
    //   crates/                      row 0 dir
    //     deltoids/src/              row 1 dir
    //       lib.rs                   row 2 file
    //     deltoids-cli/src/          row 3 dir
    //       lib.rs                   row 4 file
    let a = fd("crates/deltoids/src/lib.rs");
    let b = fd("crates/deltoids-cli/src/lib.rs");
    let files = vec![
        SidebarFile {
            file: &a,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &b,
            added: 0,
            deleted: 0,
            stage: None,
        },
    ];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    // Initial selection still lands on the first file row, so the
    // diff has something useful to snap to on startup.
    let first = sidebar.selected();
    assert!(
        !sidebar.selected_directory_path().is_some(),
        "initial selection must be a file row"
    );
    // From the first file, moving up walks back into directory
    // headers one row at a time.
    sidebar.move_up(20);
    assert_eq!(sidebar.selected(), first - 1);
    assert!(
        sidebar.selected_directory_path().is_some(),
        "move_up from a file should land on its parent dir row"
    );
    // Moving down again returns to the file.
    sidebar.move_down(20);
    assert_eq!(sidebar.selected(), first);
    assert!(!sidebar.selected_directory_path().is_some());
}

#[test]
fn move_down_at_last_file_is_noop() {
    let a = fd("a.rs");
    let files = vec![SidebarFile {
        file: &a,
        added: 0,
        deleted: 0,
        stage: None,
    }];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    let before = sidebar.selected();
    sidebar.move_down(20);
    assert_eq!(sidebar.selected(), before);
}

#[test]
fn move_up_with_no_dirs_above_is_noop() {
    // Top-level file: there's no row above row 0, so move_up has
    // nowhere to go.
    let a = fd("a.rs");
    let files = vec![SidebarFile {
        file: &a,
        added: 0,
        deleted: 0,
        stage: None,
    }];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    let before = sidebar.selected();
    sidebar.move_up(20);
    assert_eq!(sidebar.selected(), before);
}

#[test]
fn top_jumps_to_first_row_and_bottom_jumps_to_last() {
    let a = fd("a/x.rs");
    let b = fd("b/y.rs");
    let c = fd("c/z.rs");
    let files = vec![
        SidebarFile {
            file: &a,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &b,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &c,
            added: 0,
            deleted: 0,
            stage: None,
        },
    ];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.bottom(20);
    // Last row is the last file (c/z.rs file), since each dir is
    // followed by its single file leaf.
    assert_eq!(sidebar.selected(), sidebar.row_count() - 1);
    assert!(!sidebar.selected_directory_path().is_some());
    sidebar.top(20);
    // First row is the first directory header.
    assert_eq!(sidebar.selected(), 0);
    assert!(sidebar.selected_directory_path().is_some());
}

#[test]
fn nearest_file_index_on_dir_returns_first_file_in_subtree() {
    // Layout: src/{a.rs,b.rs}, top-level z.rs.
    // Rows (mixed): src/ ; src/a.rs ; src/b.rs ; z.rs.
    let a = fd("src/a.rs");
    let b = fd("src/b.rs");
    let c = fd("z.rs");
    let files = vec![
        SidebarFile {
            file: &a,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &b,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &c,
            added: 0,
            deleted: 0,
            stage: None,
        },
    ];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    // Land on the src/ header.
    sidebar.top(20);
    assert!(sidebar.selected_directory_path().is_some());
    // nearest_file_index points at src/a.rs (input index 0).
    assert_eq!(sidebar.nearest_file_index(), Some(0));
    // Move down to a.rs; nearest is itself.
    sidebar.move_down(20);
    assert_eq!(sidebar.nearest_file_index(), Some(0));
    // Then b.rs.
    sidebar.move_down(20);
    assert_eq!(sidebar.nearest_file_index(), Some(1));
    // Then z.rs (top-level file).
    sidebar.move_down(20);
    assert_eq!(sidebar.nearest_file_index(), Some(2));
}

#[test]
fn selected_file_index_returns_none_on_dir_row() {
    let a = fd("src/a.rs");
    let files = vec![SidebarFile {
        file: &a,
        added: 0,
        deleted: 0,
        stage: None,
    }];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.top(20);
    assert!(sidebar.selected_directory_path().is_some());
    assert_eq!(sidebar.selected_file_index(), None);
    // nearest_file_index still finds the file under it.
    assert_eq!(sidebar.nearest_file_index(), Some(0));
}

#[test]
fn selection_range_for_file_is_single_element() {
    // src/a.rs only; initial selection is the file row.
    let a = fd("src/a.rs");
    let files = vec![SidebarFile {
        file: &a,
        added: 0,
        deleted: 0,
        stage: None,
    }];
    let sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert!(!sidebar.selected_directory_path().is_some());
    // The file's display position is 0 — the only file.
    assert_eq!(sidebar.selection_display_range(), Some(0..1));
}

#[test]
fn selection_range_dir_covers_subtree_files() {
    // Layout:
    //   src/                     (dir 0)
    //     a.rs                   (file 0)
    //     b.rs                   (file 1)
    //   util/                    (dir 2)
    //     c.rs                   (file 2)
    let a = fd("src/a.rs");
    let b = fd("src/b.rs");
    let c = fd("util/c.rs");
    let files = vec![
        SidebarFile {
            file: &a,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &b,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &c,
            added: 0,
            deleted: 0,
            stage: None,
        },
    ];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    // Land on src/.
    sidebar.top(20);
    assert!(sidebar.selected_directory_path().is_some());
    assert_eq!(sidebar.selection_display_range(), Some(0..2));

    // Step onto a.rs — single-element range.
    sidebar.move_down(20);
    assert!(!sidebar.selected_directory_path().is_some());
    assert_eq!(sidebar.selection_display_range(), Some(0..1));

    // Step onto b.rs — single-element range with shifted start.
    sidebar.move_down(20);
    assert_eq!(sidebar.selection_display_range(), Some(1..2));

    // Land on util/ (dir 2 in row order, after src/, a.rs, b.rs).
    sidebar.move_down(20); // util/
    assert!(sidebar.selected_directory_path().is_some());
    assert_eq!(sidebar.selection_display_range(), Some(2..3));
}

#[test]
fn selection_range_dir_covers_nested_subtrees() {
    // Layout (from earlier example, multiple subdirs under crates/):
    //   crates/                          depth 0
    //     deltoids/                      depth 1
    //       src/                         depth 2
    //         lib.rs                     depth 3 (file 0 in display)
    //     deltoids-cli/                  depth 1
    //       src/                         depth 2
    //         lib.rs                     depth 3 (file 1 in display)
    let a = fd("crates/deltoids/src/lib.rs");
    let b = fd("crates/deltoids-cli/src/lib.rs");
    let files = vec![
        SidebarFile {
            file: &a,
            added: 0,
            deleted: 0,
            stage: None,
        },
        SidebarFile {
            file: &b,
            added: 0,
            deleted: 0,
            stage: None,
        },
    ];
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    // Land on crates/ (row 0). Subtree includes both files.
    sidebar.top(20);
    assert_eq!(sidebar.selection_display_range(), Some(0..2));

    // Move to deltoids/ (depth 1). Subtree includes only lib.rs (file 0).
    sidebar.move_down(20);
    assert!(sidebar.selected_directory_path().is_some());
    assert_eq!(sidebar.selection_display_range(), Some(0..1));
}

#[test]
fn page_down_advances_by_viewport_rows() {
    // 8 top-level files, viewport 3. From the initial selection
    // (row 0), page_down(3) should land on row 3, then row 6, then
    // clamp at the last row (7).
    let owned: Vec<FileDiff> = (0..8).map(|i| fd(&format!("f{i}.rs"))).collect();
    let files: Vec<_> = owned
        .iter()
        .map(|f| SidebarFile {
            file: f,
            added: 0,
            deleted: 0,
            stage: None,
        })
        .collect();
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert_eq!(sidebar.selected(), 0);
    sidebar.page_down(3);
    assert_eq!(sidebar.selected(), 3);
    sidebar.page_down(3);
    assert_eq!(sidebar.selected(), 6);
    sidebar.page_down(3);
    assert_eq!(sidebar.selected(), 7);
    sidebar.page_up(3);
    assert_eq!(sidebar.selected(), 4);
}

#[test]
fn scroll_keeps_selection_in_view_on_move_down() {
    // 8 files, viewport 3.  Moving down past row 3 should bump scroll.
    let owned: Vec<FileDiff> = (0..8).map(|i| fd(&format!("f{i}.rs"))).collect();
    let files: Vec<_> = owned
        .iter()
        .map(|f| SidebarFile {
            file: f,
            added: 0,
            deleted: 0,
            stage: None,
        })
        .collect();
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert_eq!(sidebar.scroll(), 0);
    for _ in 0..7 {
        sidebar.move_down(3);
    }
    // Selected must be visible: scroll <= selected < scroll + 3.
    let s = sidebar.selected();
    let scroll = sidebar.scroll();
    assert!(
        scroll <= s && s < scroll + 3,
        "selection {s} not in viewport [{scroll}, {})",
        scroll + 3
    );
}

fn plain_files(diffs: &[FileDiff]) -> Vec<SidebarFile<'_>> {
    diffs
        .iter()
        .map(|file| SidebarFile {
            file,
            added: 0,
            deleted: 0,
            stage: None,
        })
        .collect()
}

fn texts(sidebar: &Sidebar) -> Vec<String> {
    sidebar.rows().iter().map(line_text).collect()
}

#[test]
fn folding_a_directory_hides_its_subtree_until_unfolded() {
    let diffs = [fd("src/a.rs"), fd("src/b.rs"), fd("z.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.top(20);

    assert!(sidebar.toggle_selected_dir(20));
    assert_eq!(texts(&sidebar), ["▶ src/", "M z.rs"]);
    assert_eq!(sidebar.row_count(), 2);
    assert!(sidebar.selected_directory_path().is_some());

    assert!(sidebar.toggle_selected_dir(20));
    assert_eq!(sidebar.row_count(), 4);
    assert_eq!(line_text(&sidebar.rows()[0]), "▼ src/");
}

#[test]
fn clicking_a_directory_arrow_folds_and_unfolds_it() {
    let diffs = [fd("src/a.rs"), fd("src/lib/b.rs"), fd("src/lib/c.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert_eq!(texts(&sidebar)[2], "  ▼ lib/");

    assert!(sidebar.click(2, 3, 20));
    assert_eq!(texts(&sidebar), ["▼ src/", "  M a.rs", "  ▶ lib/"]);

    assert!(sidebar.click(0, 0, 20));
    assert_eq!(texts(&sidebar), ["▶ src/"]);
    assert!(sidebar.click(0, 1, 20));
    assert_eq!(texts(&sidebar), ["▼ src/", "  M a.rs", "  ▶ lib/"]);
}

#[test]
fn clicking_off_the_arrow_only_selects_the_row() {
    let diffs = [fd("src/lib/b.rs"), fd("src/a.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    let rows = sidebar.row_count();

    assert!(sidebar.click(1, 1, 20));
    assert_eq!(sidebar.selected(), 1);
    assert_eq!(sidebar.row_count(), rows);
    assert!(sidebar.click(0, 2, 20));
    assert_eq!(sidebar.selected(), 0);
    assert_eq!(sidebar.row_count(), rows);
    let file = sidebar.row_count() - 1;
    assert!(sidebar.click(file, 2, 20));
    assert_eq!(sidebar.selected(), file);
    assert_eq!(sidebar.row_count(), rows);
    assert!(!sidebar.click(rows, 0, 20));
    assert_eq!(sidebar.selected(), file);
}

#[test]
fn folded_directory_is_skipped_by_navigation_but_selects_its_whole_subtree() {
    let diffs = [fd("a.rs"), fd("src/b.rs"), fd("src/c.rs"), fd("z.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    let order = sidebar.display_order();
    sidebar.move_down(20);
    sidebar.toggle_selected_dir(20);

    assert_eq!(sidebar.selection_display_range(), Some(1..3));
    assert_eq!(sidebar.display_order(), order);
    sidebar.move_down(20);
    assert_eq!(sidebar.selected_file_index(), Some(3));
    sidebar.bottom(20);
    assert_eq!(sidebar.selected(), 2);
    sidebar.move_up(20);
    assert_eq!(sidebar.selected_directory_path().as_deref(), Some("src/"));
}

#[test]
fn nested_fold_survives_folding_and_unfolding_its_parent() {
    let diffs = [fd("src/a.rs"), fd("src/lib/b.rs"), fd("src/lib/c.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    assert!(sidebar.select_directory_path("src/lib/", 20));
    sidebar.toggle_selected_dir(20);
    sidebar.top(20);
    sidebar.toggle_selected_dir(20);
    assert_eq!(texts(&sidebar), ["▶ src/"]);

    sidebar.toggle_selected_dir(20);
    assert_eq!(texts(&sidebar), ["▼ src/", "  M a.rs", "  ▶ lib/"]);
}

#[test]
fn selecting_a_hidden_file_selects_its_folded_directory() {
    let diffs = [fd("src/a.rs"), fd("src/b.rs"), fd("z.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.top(20);
    sidebar.toggle_selected_dir(20);
    sidebar.bottom(20);

    assert!(sidebar.select_file_index(1, 20));
    assert_eq!(sidebar.selected_directory_path().as_deref(), Some("src/"));
}

#[test]
fn rebuilt_sidebar_keeps_folds_for_directories_that_still_exist() {
    let before = [fd("src/a.rs"), fd("tests/b.rs"), fd("z.rs")];
    let mut sidebar = Sidebar::build_with_icons(&plain_files(&before), &theme(), IconMode::Off);
    sidebar.top(20);
    sidebar.toggle_selected_dir(20);
    sidebar.move_down(20);
    sidebar.toggle_selected_dir(20);

    let after = [fd("src/a.rs"), fd("src/c.rs"), fd("z.rs")];
    let mut rebuilt = Sidebar::build_with_icons(&plain_files(&after), &theme(), IconMode::Off);
    rebuilt.apply_folds(sidebar.folds(), 20);

    assert_eq!(texts(&rebuilt), ["▶ src/", "M z.rs"]);
    assert!(rebuilt.selected_directory_path().is_some());
    assert_eq!(rebuilt.folds(), Folds(BTreeSet::from(["src/".to_string()])));
}

fn counted_files(diffs: &[FileDiff]) -> Vec<SidebarFile<'_>> {
    diffs
        .iter()
        .map(|file| SidebarFile {
            file,
            added: 3,
            deleted: 1,
            stage: None,
        })
        .collect()
}

fn note(tag: &'static str, level: u8, low: bool) -> Option<RowNote> {
    Some(RowNote { tag, level, low })
}

fn note_texts(sidebar: &Sidebar) -> Vec<Option<String>> {
    sidebar
        .row_notes()
        .iter()
        .map(|note| note.as_ref().map(line_text))
        .collect()
}

#[test]
fn notes_render_apart_from_the_row_with_one_dot() {
    let diffs = [fd("src/a.rs"), fd("src/b.rs"), fd("src/c.rs"), fd("z.rs")];
    let files = counted_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.move_down(20);
    let selected = sidebar.selected();

    sidebar.update_notes(&[
        note("core", 2, false),
        note("test", 1, true),
        note("imports", 0, true),
        None,
    ]);

    assert_eq!(
        texts(&sidebar),
        [
            "▼ src/",
            "  M a.rs +3 -1",
            "  M b.rs +3 -1",
            "  M c.rs +3 -1",
            "M z.rs +3 -1"
        ]
    );
    assert_eq!(
        note_texts(&sidebar),
        [
            None,
            Some("core ●".to_string()),
            Some("test ●".to_string()),
            Some("imports  ".to_string()),
            None
        ]
    );
    assert_eq!(sidebar.selected(), selected);
}

#[test]
fn the_dot_color_shows_the_level_while_tags_stay_muted() {
    let diffs = [fd("a.rs"), fd("b.rs"), fd("c.rs")];
    let files = counted_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);

    sidebar.update_notes(&[
        note("refactor", 0, false),
        note("core", 1, false),
        note("test", 2, true),
    ]);

    let notes = sidebar.row_notes();
    let style = |row: usize, text: &str| {
        notes[row]
            .as_ref()
            .unwrap()
            .spans
            .iter()
            .find(|span| span.content == text)
            .unwrap_or_else(|| panic!("no span {text:?} in row {row}"))
            .style
            .fg
    };
    let muted = Some(rgb_to_color(theme().muted));
    assert!(
        notes[0]
            .as_ref()
            .unwrap()
            .spans
            .iter()
            .all(|span| span.content != "●")
    );
    assert_eq!(style(1, "●"), Some(rgb_to_color(theme().status_partial)));
    assert_eq!(style(2, "●"), Some(rgb_to_color(theme().status_deleted)));
    for (row, tag) in [(0, "refactor"), (1, "core"), (2, "test")] {
        assert_eq!(style(row, tag), muted);
    }
    let name = |row: usize, text: &str| {
        sidebar.rows()[row]
            .spans
            .iter()
            .find(|span| span.content == text)
            .unwrap()
            .style
            .fg
    };
    assert_ne!(name(1, "b.rs"), muted);
    assert_eq!(name(2, "c.rs"), muted);
}

#[test]
fn hidden_files_and_folders_left_empty_drop_out_of_the_tree() {
    let diffs = [
        fd("src/a.rs"),
        fd("tests/a.rs"),
        fd("src/b_test.rs"),
        fd("z.rs"),
    ];
    let files = plain_files(&diffs);

    let sidebar =
        Sidebar::build_hiding(&files, &theme(), IconMode::Off, &[false, true, true, false]);

    assert_eq!(texts(&sidebar), ["▼ src/", "  M a.rs", "M z.rs"]);
    assert_eq!(sidebar.display_order(), [0, 3]);
}

#[test]
fn empty_files_produces_empty_sidebar() {
    let sidebar = Sidebar::build_with_icons(&[], &theme(), IconMode::Off);
    assert_eq!(sidebar.row_count(), 0);
    assert!(sidebar.rows().is_empty());
    assert_eq!(sidebar.selected_file_index(), None);
}

#[test]
fn reveal_selected_scrolls_a_shrunken_pane_to_the_selection() {
    let diffs = [fd("a.txt"), fd("b.txt"), fd("c.txt"), fd("d.txt")];
    let files: Vec<_> = diffs
        .iter()
        .map(|file| SidebarFile {
            file,
            added: 1,
            deleted: 0,
            stage: None,
        })
        .collect();
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.bottom(10);
    assert_eq!(sidebar.scroll(), 0);

    sidebar.reveal_selected(2);

    assert_eq!(sidebar.scroll(), sidebar.selected() - 1);
}

fn commit_root() -> Root {
    Root::Commit {
        subject: "fit the help row".to_string(),
    }
}

#[test]
fn a_root_row_tops_the_tree_selected_and_selects_no_files() {
    let diffs = [fd("src/a.rs"), fd("b.rs")];
    let files = plain_files(&diffs);
    let plain = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);

    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.set_root(commit_root());

    assert_eq!(
        texts(&sidebar),
        ["fit the help row", "", "M b.rs", "▼ src/", "  M a.rs"]
    );
    assert_eq!(sidebar.selected(), 0);
    assert_eq!(sidebar.rule_position(), Some(1));
    assert!(sidebar.root_selected());
    assert_eq!(sidebar.selection_display_range(), None);
    assert_eq!(sidebar.nearest_file_index(), None);
    assert_eq!(sidebar.selected_directory_path(), None);
    assert_eq!(sidebar.display_order(), plain.display_order());
    assert_eq!(sidebar.totals(), plain.totals());
}

#[test]
fn below_the_root_row_the_tree_selects_as_without_it() {
    let diffs = [fd("src/a.rs"), fd("src/c.rs"), fd("b.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.set_root(commit_root());

    sidebar.move_down(20);
    assert!(!sidebar.root_selected());
    assert_eq!(sidebar.selected_file_index(), Some(2));
    assert_eq!(sidebar.selection_display_range(), Some(0..1));

    sidebar.move_down(20);
    assert_eq!(sidebar.selected_directory_path().as_deref(), Some("src/"));
    assert_eq!(sidebar.selection_display_range(), Some(1..3));
    assert!(sidebar.toggle_selected_dir(20));
    assert_eq!(
        texts(&sidebar),
        ["fit the help row", "", "M b.rs", "▶ src/"]
    );

    sidebar.top(20);
    assert!(sidebar.root_selected());
    assert!(!sidebar.toggle_selected_dir(20));
}

#[test]
fn the_rule_under_the_root_row_is_never_selected() {
    let diffs = [fd("a.rs"), fd("b.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.set_root(commit_root());

    sidebar.move_down(20);
    assert_eq!(sidebar.selected_file_index(), Some(0));
    sidebar.move_up(20);
    assert!(sidebar.root_selected());
    assert!(!sidebar.click(1, 0, 20));
    assert!(sidebar.root_selected());
    sidebar.bottom(20);
    sidebar.page_up(1);
    assert_eq!(sidebar.selected_file_index(), Some(0));
    sidebar.page_up(1);
    assert!(sidebar.root_selected());
}

#[test]
fn a_rebuilt_sidebar_keeps_its_root_row() {
    let diffs = [fd("a.rs"), fd("b.rs")];
    let files = plain_files(&diffs);
    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
    sidebar.set_root(commit_root());

    let rebuilt = sidebar.rebuilt(&files, &[true, false]);

    assert_eq!(texts(&rebuilt), ["fit the help row", "", "M b.rs"]);
    assert!(rebuilt.root_selected());
}

#[test]
fn a_branch_root_row_counts_its_commits() {
    let diffs = [fd("a.rs")];
    let files = plain_files(&diffs);
    let build = |commits| {
        let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::Off);
        sidebar.set_root(Root::Branch {
            name: "upper".to_string(),
            commits,
        });
        line_text(&sidebar.rows()[0])
    };

    assert_eq!(build(1), "upper · 1 commit");
    assert_eq!(build(3), "upper · 3 commits");
}

#[test]
fn with_icons_the_root_row_leads_with_its_glyph() {
    let diffs = [fd("a.rs")];
    let files = plain_files(&diffs);

    let mut sidebar = Sidebar::build_with_icons(&files, &theme(), IconMode::On);
    sidebar.set_root(commit_root());

    let text = line_text(&sidebar.rows()[0]);
    let glyph = text.strip_suffix(" fit the help row").unwrap();
    assert_eq!(glyph.chars().count(), 1, "{text}");
}
