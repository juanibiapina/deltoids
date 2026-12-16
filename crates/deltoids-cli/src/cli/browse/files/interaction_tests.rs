use super::model::FileBody;
use super::review_tests::{fake_jev, wait_for_review};
use super::test_support::*;
use super::*;
use crate::cli::browse::comments::LineSide;
use crate::sidebar::display_path;
use ratatui::{Terminal, backend::TestBackend};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn fixture(paths: &[&str]) -> (TempDir, TestRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    for path in paths {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "original\n").unwrap();
    }
    stage_all(&repo);
    commit_index(&repo, "initial");
    (dir, repo)
}

fn live(dir: &Path) -> FilesMode {
    live_in(dir, Backend::Git)
}

fn live_in(dir: &Path, backend: Backend) -> FilesMode {
    let vcs = Vcs::discover_at(dir).unwrap().with_backend(backend);
    // Keep content resolution independent of the process cwd shared by parallel tests.
    let raw = TestRepo::open(dir);
    for status in vcs.repo().working_tree_snapshot().unwrap().stages {
        for path in status.paths {
            if let Ok(bytes) = fs::read(dir.join(path)) {
                raw.blob(&bytes);
            }
        }
    }
    let (input, model) = FilesMode::try_model(&vcs).unwrap();
    FilesMode::new(model, input, Some(vcs), &theme(), 80)
}

fn finish(mode: &mut FilesMode) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while mode.action_job.is_some() {
        mode.background(true);
        assert!(Instant::now() < deadline, "action did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn refresh(mode: &mut FilesMode) {
    assert!(
        mode.take_refresh_request(),
        "action must explicitly request a refresh"
    );
    mode.reload(
        Viewport {
            height: 20,
            diff_width: 80,
        },
        &theme(),
    )
    .unwrap();
}

#[test]
fn sidebar_a_stages_outside_the_selected_directory_and_refreshes_without_notifications() {
    let (dir, _) = fixture(&["src/a.txt", "src/nested/b.txt", "other.txt"]);
    for path in ["src/a.txt", "src/nested/b.txt", "other.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    let before: Vec<_> = mode
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert!(Mode::reserves_key(&mode, KeyCode::Char('a')));
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    crate::cli::browse::panel::Panel::focus_main(&mut mode, true);
    assert_eq!(mode.focus, Focus::Diff);
    finish(&mut mode);
    refresh(&mut mode);
    for path in ["src/a.txt", "src/nested/b.txt", "other.txt"] {
        assert!(mode.model.stages[path].is_staged());
        assert!(!mode.model.stages[path].is_unstaged());
    }
    assert_eq!(
        mode.sidebar.selected_directory_path().as_deref(),
        Some("src/")
    );
    assert_eq!(mode.shown(), Column::Staged);
    assert_eq!(mode.focus, Focus::Diff);
    let after: Vec<_> = mode
        .visible_window(Column::Staged, DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert_eq!(after, before);
    assert!(!Mode::reserves_key(&mode, KeyCode::Char('a')));
    crate::cli::browse::panel::Panel::focus_main(&mut mode, false);
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    finish(&mut mode);
    refresh(&mut mode);
    for path in ["src/a.txt", "src/nested/b.txt", "other.txt"] {
        assert!(!mode.model.stages[path].is_staged());
        assert!(mode.model.stages[path].is_unstaged());
        assert_eq!(
            fs::read_to_string(dir.path().join(path)).unwrap(),
            "edited\n"
        );
    }
    let repo = TestRepo::open(dir.path());
    assert_eq!(repo.git(&["write-tree"]), repo.rev("HEAD^{tree}"));
}

#[test]
fn sidebar_a_uses_fresh_status_even_when_the_sidebar_is_empty() {
    let (dir, _) = fixture(&["a.txt"]);
    let mut mode = live(dir.path());
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    crate::cli::browse::panel::Panel::focus_main(&mut mode, false);
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    finish(&mut mode);
    refresh(&mut mode);
    let repo = TestRepo::open(dir.path());
    assert_eq!(repo.show(":a.txt"), b"edited\n");
}

#[test]
fn sidebar_space_then_space_toggles_staging_without_watcher_events() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    let before: Vec<_> = mode
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    refresh(&mut mode);
    let after: Vec<_> = mode
        .visible_window(Column::Staged, DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert_eq!(after, before, "the staged pane shows the same diff");
    assert_eq!(mode.shown(), Column::Staged);
    let status = mode.model.stages["a.txt"];
    assert!(status.is_staged() && !status.is_unstaged());
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert_eq!(repo.show(":a.txt"), b"original\n");
    assert!(mode.model.stages["a.txt"].is_unstaged());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn directory_space_keeps_the_directory_selected_and_toggles_all_descendants() {
    let (dir, _) = fixture(&["src/a.txt", "src/nested/b.txt", "other.txt"]);
    fs::write(dir.path().join("src/a.txt"), "edited\n").unwrap();
    fs::write(dir.path().join("src/nested/b.txt"), "edited\n").unwrap();
    fs::write(dir.path().join("other.txt"), "keep\n").unwrap();
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert_eq!(
        mode.sidebar.selected_directory_path().as_deref(),
        Some("src/")
    );
    for path in ["src/a.txt", "src/nested/b.txt"] {
        assert!(mode.model.stages[path].is_staged());
    }
    assert!(!mode.model.stages["other.txt"].is_staged());
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    refresh(&mut mode);
    for path in ["src/a.txt", "src/nested/b.txt"] {
        assert!(!mode.model.stages[path].is_staged());
    }
}

#[test]
fn repeated_action_keys_do_not_queue_extra_mutations_and_navigation_stays_available() {
    let (dir, _) = fixture(&["a.txt", "b.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    fs::write(dir.path().join("b.txt"), "other\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    assert!(mode.captures_text_input());
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    assert_eq!(
        mode.command_target().unwrap().path.file_name().unwrap(),
        "b.txt"
    );
    finish(&mut mode);
    refresh(&mut mode);
    assert!(mode.model.stages["a.txt"].is_staged());
    assert!(!mode.model.stages["b.txt"].is_staged());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn unstaged_d_requires_confirmation_and_selects_the_next_surviving_file() {
    let (dir, _) = fixture(&["a.txt", "b.txt", "c.txt"]);
    for path in ["a.txt", "b.txt", "c.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    mode.sidebar.select_file_index(1, 20);
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    assert!(mode.captures_text_input());
    assert_eq!(
        fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "edited\n"
    );
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    assert!(matches!(mode.input, InputState::Normal));
    refresh(&mut mode);
    assert_eq!(
        mode.command_target().unwrap().path.file_name().unwrap(),
        "c.txt"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn a_check_that_answers_after_the_menu_reopened_leaves_it_unavailable() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);

    let mut terminal = Terminal::new(TestBackend::new(110, 25)).unwrap();
    terminal
        .draw(|frame| {
            mode.draw(
                frame,
                Rect::new(0, 0, 30, 25),
                Rect::new(30, 0, 80, 25),
                &theme(),
                DrawBudget::Full,
            )
        })
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("A Git action is already running"));

    for _ in 0..5 {
        Mode::handle_key(&mut mode, KeyCode::Char('k'), 20);
    }
    for _ in 0..5 {
        Mode::handle_key(&mut mode, KeyCode::Enter, 20);
        Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    }
    assert!(mode.action_job.is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn staged_d_opens_a_cancellable_menu_and_enter_discards_the_last_file() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "staged\n").unwrap();
    stage_all(&repo);
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    assert!(mode.captures_text_input());
    let mut terminal = Terminal::new(TestBackend::new(110, 25)).unwrap();
    terminal
        .draw(|frame| {
            mode.draw(
                frame,
                Rect::new(0, 0, 30, 25),
                Rect::new(30, 0, 80, 25),
                &theme(),
                DrawBudget::Full,
            )
        })
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("Discard all changes"));
    assert!(text.contains("Cancel"));
    assert!(text.contains("Discard unstaged changes"));
    let cells = terminal.backend().buffer().content();
    for (label, crossed_out) in [
        ("Discard all changes", false),
        ("Discard unstaged changes", true),
        ("Cancel", false),
    ] {
        let start = cells
            .windows(label.len())
            .position(|window| window.iter().map(|cell| cell.symbol()).collect::<String>() == label)
            .unwrap();
        for cell in &cells[start..start + label.len()] {
            assert_eq!(
                cell.modifier
                    .contains(ratatui::style::Modifier::CROSSED_OUT),
                crossed_out,
                "{label}"
            );
        }
    }
    Mode::handle_key(&mut mode, KeyCode::Down, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    assert!(!mode.captures_text_input());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "staged\n"
    );
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert!(mode.model.files.is_empty());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn cancelled_net_diff_stays_selectable_and_can_discard_only_unstaged_content() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "staged\n").unwrap();
    stage_all(&repo);
    fs::write(dir.path().join("a.txt"), "original\n").unwrap();
    let mut mode = live(dir.path());
    assert!(mode.last_input.all().is_empty());
    assert_eq!(mode.model.files.len(), 1);
    assert!(matches!(mode.model.bodies[0], FileBody::StatusOnly));
    let text = |lines: Vec<ratatui::text::Line<'static>>| {
        lines.iter().map(line_text).collect::<Vec<_>>().join("\n")
    };
    let staged = text(mode.visible_window(Column::Staged, DrawBudget::Full));
    let unstaged = text(mode.visible_window(Column::Unstaged, DrawBudget::Full));
    assert!(staged.contains("staged") && staged.contains("original"));
    assert!(unstaged.contains("staged") && unstaged.contains("original"));
    assert!(!staged.contains("cancel out"));
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Down, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "staged\n"
    );
    assert!(mode.model.stages["a.txt"].is_staged());
    assert!(!mode.model.stages["a.txt"].is_unstaged());
}

#[test]
fn chained_rename_has_one_actionable_row_at_its_final_name() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::rename(dir.path().join("a.txt"), dir.path().join("middle.txt")).unwrap();
    stage_all(&repo);
    fs::rename(dir.path().join("middle.txt"), dir.path().join("final.txt")).unwrap();
    let mut mode = live(dir.path());
    assert_eq!(
        mode.model.files.len(),
        1,
        "paths: {:?}\n{}",
        mode.model
            .files
            .iter()
            .map(|f| display_path(&f.file))
            .collect::<Vec<_>>(),
        mode.last_input.all()
    );
    assert!(mode.model.stages["final.txt"].is_staged());
    assert!(mode.model.stages["final.txt"].is_unstaged());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert!(mode.model.files.is_empty());
    assert!(dir.path().join("a.txt").exists());
    assert!(!dir.path().join("final.txt").exists());
}

#[test]
fn several_chained_renames_remain_actionable_in_one_directory() {
    let names = ["a.txt", "b.txt", "c.txt"];
    let (dir, repo) = fixture(&names);
    for name in names {
        fs::write(dir.path().join(name), format!("original {name}\n")).unwrap();
    }
    stage_all(&repo);
    commit_index(&repo, "distinct contents");
    fs::create_dir(dir.path().join("middle")).unwrap();
    fs::create_dir(dir.path().join("final")).unwrap();
    for name in names {
        fs::rename(dir.path().join(name), dir.path().join("middle").join(name)).unwrap();
    }
    stage_all(&repo);
    for name in names {
        fs::rename(
            dir.path().join("middle").join(name),
            dir.path().join("final").join(name),
        )
        .unwrap();
    }
    let mut mode = live(dir.path());
    assert_eq!(mode.model.files.len(), names.len());
    for name in names {
        assert!(
            mode.model
                .files
                .iter()
                .any(|file| display_path(&file.file) == format!("final/{name}"))
        );
    }
    assert!(mode.sidebar.select_directory_path("final/", 20));
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert!(mode.model.files.is_empty());
    for name in names {
        assert_eq!(
            fs::read_to_string(dir.path().join(name)).unwrap(),
            format!("original {name}\n")
        );
        assert!(!dir.path().join("final").join(name).exists());
    }
}

#[test]
fn no_repo_and_diff_focus_cannot_mutate_the_repository() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    let vcs = mode.vcs.take();
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    assert!(mode.action_job.is_none());
    assert!(mode.status.as_deref().unwrap().contains("working tree"));
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    mode.vcs = vcs;
    crate::cli::browse::panel::Panel::focus_main(&mut mode, true);
    Mode::handle_key(&mut mode, KeyCode::Char('a'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    assert!(mode.action_job.is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn empty_and_externally_cleaned_selections_show_disabled_menus() {
    let (dir, _) = fixture(&["a.txt"]);
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    assert!(mode.action_job.is_none());
    assert!(mode.captures_text_input());
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    fs::write(dir.path().join("a.txt"), "original\n").unwrap();
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    assert!(mode.captures_text_input());
    Mode::handle_key(&mut mode, KeyCode::Up, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
}

#[test]
fn cancelling_preparation_does_not_reopen_the_menu_or_write() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    assert!(mode.captures_text_input());
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    finish(&mut mode);
    assert!(!mode.captures_text_input());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(repo.show(":a.txt"), b"original\n");
}

#[test]
fn reopening_during_preparation_cannot_receive_the_cancelled_decision() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Up, 20);
    Mode::handle_key(&mut mode, KeyCode::Up, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn unstaged_menu_cancel_preserves_content_and_unstaged_choice_restores_it() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Down, 20);
    Mode::handle_key(&mut mode, KeyCode::Down, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    assert!(!mode.captures_text_input());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Down, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    finish(&mut mode);
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn missing_repository_and_failed_preparation_leave_discard_disabled() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    mode.vcs = None;
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
    Mode::handle_key(&mut mode, KeyCode::Esc, 20);

    let mut mode = live(dir.path());
    fs::remove_dir_all(dir.path().join(".git")).unwrap();
    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Up, 20);
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    assert!(mode.captures_text_input());
    assert!(mode.action_job.is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
#[ignore = "manual Space latency probe"]
fn space_latency_probe() {
    let paths: Vec<_> = (0..12).map(|index| format!("file{index:02}.rs")).collect();
    let names: Vec<_> = paths.iter().map(String::as_str).collect();
    let (dir, repo) = fixture(&names);
    let content: String = (0..500)
        .map(|index| format!("fn item_{index}() {{ let value = 2; }}\n"))
        .collect();
    for path in &paths {
        fs::write(dir.path().join(path), &content).unwrap();
    }
    repo.blob(content.as_bytes());
    let mut mode = live(dir.path());
    let start = Instant::now();
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    let action = start.elapsed();
    let refresh_start = Instant::now();
    refresh(&mut mode);
    eprintln!(
        "Space action={action:?}, staging refresh={:?}",
        refresh_start.elapsed()
    );
    assert!(mode.model.stages[&paths[0]].is_staged());
}

#[test]
#[ignore = "manual content reload latency probe"]
fn files_content_reload_probe() {
    let paths: Vec<_> = (0..12).map(|index| format!("file{index:02}.rs")).collect();
    let names: Vec<_> = paths.iter().map(String::as_str).collect();
    let (dir, repo) = fixture(&names);
    let content: String = (0..500)
        .map(|index| format!("fn item_{index}() {{ let value = 2; }}\n"))
        .collect();
    for path in &paths {
        fs::write(dir.path().join(path), &content).unwrap();
    }
    let mut mode = live(dir.path());
    let edited = content.replacen("value = 2", "value = 3", 1);
    fs::write(dir.path().join(&paths[0]), &edited).unwrap();
    repo.blob(edited.as_bytes());
    let start = Instant::now();
    assert!(
        mode.reload(
            Viewport {
                height: 20,
                diff_width: 80,
            },
            &theme()
        )
        .unwrap()
    );
    eprintln!(
        "One edited file among twelve 500-function Rust files: content reload={:?}",
        start.elapsed()
    );
}

#[test]
fn hidden_completion_retains_its_refresh_request() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    let deadline = Instant::now() + Duration::from_secs(10);
    while mode.action_job.is_some() {
        mode.background(false);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    refresh(&mut mode);
    assert!(mode.model.stages["a.txt"].is_staged());
}

fn screen(mode: &mut FilesMode, budget: DrawBudget) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(121, 24)).unwrap();
    term.draw(|frame| {
        Mode::draw(
            mode,
            frame,
            Rect::new(0, 0, 30, 24),
            Rect::new(30, 0, 91, 24),
            &theme(),
            budget,
        );
    })
    .unwrap();
    let buffer = term.backend().buffer();
    (0..24)
        .map(|y| (0..121).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

fn settle(mode: &mut FilesMode) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        screen(mode, DrawBudget::Full);
        mode.background(true);
        if !mode.staged.cache.pending() && !mode.unstaged.cache.pending() {
            return screen(mode, DrawBudget::Full);
        }
        assert!(Instant::now() < deadline, "render did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn numbered(lines: usize) -> String {
    (1..=lines).map(|n| format!("line {n}\n")).collect()
}

/// `a.txt` with a staged edit on line 2 and an unstaged edit on line 11,
/// plus `b.txt` with an unstaged edit only.
fn dual_fixture() -> (TempDir, TestRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.txt"), numbered(12)).unwrap();
    fs::write(dir.path().join("b.txt"), "b\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    fs::write(
        dir.path().join("a.txt"),
        numbered(12).replace("line 2\n", "line 2 staged\n"),
    )
    .unwrap();
    stage_all(&repo);
    fs::write(
        dir.path().join("a.txt"),
        numbered(12)
            .replace("line 2\n", "line 2 staged\n")
            .replace("line 11\n", "line 11 unstaged\n"),
    )
    .unwrap();
    fs::write(dir.path().join("b.txt"), "b unstaged\n").unwrap();
    (dir, repo)
}

fn select_file(mode: &mut FilesMode, path: &str) {
    let index = mode
        .model
        .files
        .iter()
        .position(|file| display_path(&file.file) == path)
        .unwrap();
    mode.sidebar.select_file_index(index, 20);
    mode.snap_diff_to_selected_file();
}

#[test]
fn a_directory_overview_counts_the_shown_column_and_s_switches_it() {
    let (dir, repo) = fixture(&["src/a.txt", "src/b.txt"]);
    fs::write(dir.path().join("src/a.txt"), "staged\n").unwrap();
    stage_all(&repo);
    fs::write(dir.path().join("src/a.txt"), "staged\nunstaged\n").unwrap();
    fs::write(dir.path().join("src/b.txt"), "changed\n").unwrap();
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    mode.snap_diff_to_selected_file();

    let rows = settle(&mut mode);
    assert!(
        rows[0].contains(" src/ · Staged - Unstaged "),
        "{}",
        rows[0]
    );
    let body = rows.join("\n");
    assert!(body.contains("2 files changed  +2 -1"), "{body}");

    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    let body = settle(&mut mode).join("\n");
    assert!(body.contains("1 file changed  +1 -1"), "{body}");
}

#[test]
fn a_file_with_both_columns_shows_one_and_s_switches_to_the_other() {
    let (dir, _repo) = dual_fixture();
    let mut mode = live(dir.path());
    select_file(&mut mode, "a.txt");
    let rows = settle(&mut mode);
    assert!(
        rows[0].contains(" a.txt · Staged - Unstaged "),
        "{}",
        rows[0]
    );
    let body = rows.join("\n");
    assert!(body.contains("line 11 unstaged"), "unstaged is the default");
    assert!(!body.contains("line 2 staged"));

    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    assert_eq!(mode.shown(), Column::Staged);
    let body = settle(&mut mode).join("\n");
    assert!(body.contains("line 2 staged"));
    assert!(!body.contains("line 11 unstaged"));

    // A file with one kind of change shows it, and the choice sticks for
    // the next file that has both.
    select_file(&mut mode, "b.txt");
    let rows = settle(&mut mode);
    assert!(rows[0].contains(" b.txt "), "{}", rows[0]);
    assert!(!rows[0].contains("Staged"), "{}", rows[0]);
    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    assert_eq!(mode.shown(), Column::Unstaged, "s needs both columns");
    select_file(&mut mode, "a.txt");
    assert_eq!(mode.shown(), Column::Staged);
}

#[test]
fn staging_more_of_a_file_that_keeps_both_columns_rebuilds_both_panes() {
    let (dir, repo) = dual_fixture();
    let worktree = fs::read_to_string(dir.path().join("a.txt")).unwrap();
    let with_middle = worktree.replace("line 6\n", "line 6 middle\n");
    fs::write(dir.path().join("a.txt"), &with_middle).unwrap();
    let mut mode = live(dir.path());
    select_file(&mut mode, "a.txt");
    assert!(
        !mode
            .visible_window(Column::Staged, DrawBudget::Full)
            .iter()
            .any(|line| line_text(line).contains("line 6 middle"))
    );

    // Stage line 6 too, as `git add -p` would; the net diff is unchanged.
    let index_text = numbered(12)
        .replace("line 2\n", "line 2 staged\n")
        .replace("line 6\n", "line 6 middle\n");
    let blob = repo.blob(index_text.as_bytes());
    repo.set_index("a.txt", &blob);

    mode.reload(
        Viewport {
            height: 20,
            diff_width: 80,
        },
        &theme(),
    )
    .unwrap();
    assert!(mode.model.stages["a.txt"].is_staged());
    assert!(mode.model.stages["a.txt"].is_unstaged());
    let staged: Vec<_> = mode
        .visible_window(Column::Staged, DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert!(staged.iter().any(|line| line.contains("line 6 middle")));
    let unstaged: Vec<_> = mode
        .visible_window(Column::Unstaged, DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    assert!(!unstaged.iter().any(|line| line.contains("+line 6")));
}

/// Put `column`'s cursor on the first diff line whose anchor matches.
fn comment_on(mode: &mut FilesMode, column: Column, side: LineSide, line: usize, note: &str) {
    mode.visible_window(column, DrawBudget::Full);
    let row = mode
        .pane(column)
        .rows()
        .iter()
        .position(|row| {
            row.place.is_some()
                && row
                    .anchor
                    .as_ref()
                    .is_some_and(|anchor| anchor.side == side && anchor.line == line)
        })
        .expect("the anchored line is on screen");
    mode.focus = Focus::Diff;
    mode.pane_mut(column).select_row(row);
    Mode::handle_key(mode, KeyCode::Char('c'), 20);
    for ch in note.chars() {
        Mode::handle_key(mode, KeyCode::Char(ch), 20);
    }
    Mode::handle_key(mode, KeyCode::Enter, 20);
}

#[test]
fn comments_number_lines_by_the_version_each_pane_shows() {
    let (dir, _repo) = dual_fixture();
    let worktree = numbered(12)
        .replace("line 2\n", "line 2 again\n")
        .replace("line 11\n", "line 11 unstaged\n");
    fs::write(dir.path().join("a.txt"), worktree).unwrap();
    let mut mode = live(dir.path());
    select_file(&mut mode, "a.txt");

    // Line 2 is changed in both panes: staged adds index line 2, and the
    // unstaged pane removes that same index line and adds worktree line 2.
    comment_on(&mut mode, Column::Staged, LineSide::Index, 2, "index note");
    comment_on(
        &mut mode,
        Column::Unstaged,
        LineSide::New,
        2,
        "worktree note",
    );

    let index_line = CommentAnchor {
        path: "a.txt".to_string(),
        side: LineSide::Index,
        line: 2,
    };
    let worktree_line = CommentAnchor {
        side: LineSide::New,
        ..index_line.clone()
    };
    assert_eq!(mode.comments.note(&index_line), Some("index note"));
    assert_eq!(mode.comments.note(&worktree_line), Some("worktree note"));

    let text = |mode: &mut FilesMode, column| {
        mode.visible_window(column, DrawBudget::Full)
            .iter()
            .map(line_text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let staged = text(&mut mode, Column::Staged);
    let unstaged = text(&mut mode, Column::Unstaged);
    assert!(staged.contains("index note") && !staged.contains("worktree note"));
    assert!(unstaged.contains("index note") && unstaged.contains("worktree note"));
}

#[test]
fn a_comment_follows_its_file_into_the_staged_pane() {
    let (dir, _repo) = dual_fixture();
    let mut mode = live(dir.path());
    select_file(&mut mode, "b.txt");
    comment_on(&mut mode, Column::Unstaged, LineSide::New, 1, "keep me");
    crate::cli::browse::panel::Panel::focus_main(&mut mode, false);
    Mode::handle_key(&mut mode, KeyCode::Char(' '), 20);
    finish(&mut mode);
    refresh(&mut mode);
    assert_eq!(mode.shown(), Column::Staged);
    assert!(
        mode.visible_window(Column::Staged, DrawBudget::Full)
            .iter()
            .any(|line| line_text(line).contains("keep me"))
    );
}

#[test]
fn switching_columns_keeps_each_ones_render_and_scroll() {
    let (dir, _repo) = dual_fixture();
    let mut mode = live(dir.path());
    select_file(&mut mode, "a.txt");
    settle(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Char('J'), 20);
    let unstaged_scroll = mode.unstaged.cursor.scroll;
    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    settle(&mut mode);
    assert_eq!(
        mode.staged.cursor.scroll, 0,
        "J scrolled only the shown column"
    );
    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    let rows = screen(&mut mode, DrawBudget::Fast);
    assert!(
        !rows.iter().any(|row| row.contains("Rendering")),
        "{}",
        rows.join("\n")
    );
    assert_eq!(mode.unstaged.cursor.scroll, unstaged_scroll);
}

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

fn write_and_store(dir: &Path, path: &str, text: &str) {
    fs::write(dir.join(path), text).unwrap();
    TestRepo::open(dir).blob(text.as_bytes());
}

fn reload_now(mode: &mut FilesMode) {
    mode.reload(
        Viewport {
            height: 20,
            diff_width: 80,
        },
        &theme(),
    )
    .unwrap();
}

fn window_text(mode: &mut FilesMode) -> String {
    mode.visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn cursor_text(mode: &mut FilesMode) -> String {
    mode.visible_diff_window(DrawBudget::Full);
    line_text(&mode.unstaged.rows()[mode.unstaged.cursor.row].line)
}

#[test]
fn z_expands_the_hunk_under_the_cursor_and_keeps_it_until_the_file_changes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.rs"), COUNTER).unwrap();
    fs::write(dir.path().join("b.txt"), "original\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    write_and_store(dir.path(), "a.rs", &COUNTER.replace("+= 1", "+= 2"));
    let mut mode = live(dir.path());
    crate::cli::browse::panel::Panel::focus_main(&mut mode, true);
    while !cursor_text(&mut mode).contains("+= 2") {
        Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    }
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));

    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);
    assert!(window_text(&mut mode).contains("Counter { value: 0 }"));
    assert!(cursor_text(&mut mode).contains("+= 2"));

    Mode::handle_key(&mut mode, KeyCode::Char('x'), 20);
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));
    assert!(cursor_text(&mut mode).contains("+= 2"));
    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);

    write_and_store(dir.path(), "b.txt", "edited\n");
    reload_now(&mut mode);
    assert!(window_text(&mut mode).contains("Counter { value: 0 }"));
    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);
    assert!(window_text(&mut mode).contains("struct Counter {"));

    write_and_store(dir.path(), "a.rs", &COUNTER.replace("+= 1", "+= 3"));
    reload_now(&mut mode);
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));
}

/// [`COUNTER`] with a third method, edited in `increment` and `reset`:
/// two hunks whose next level, the `impl`, shows `new`'s body.
const TWO_HUNKS: &str = "struct Counter {
    value: i32,
}

impl Counter {
    fn new() -> Self {
        Counter { value: 0 }
    }

    fn increment(&mut self) {
        self.value += 1;
    }

    fn reset(&mut self) {
        self.value = 0;
    }
}
";

fn two_hunk_fixture(paths: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    for path in paths {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, TWO_HUNKS).unwrap();
    }
    stage_all(&repo);
    commit_index(&repo, "initial");
    let edited = TWO_HUNKS
        .replace("+= 1", "+= 2")
        .replace("self.value = 0;", "self.value = -1;");
    for path in paths {
        write_and_store(dir.path(), path, &edited);
    }
    dir
}

#[test]
fn sidebar_z_and_x_expand_and_shrink_every_hunk_of_the_selected_file() {
    let dir = two_hunk_fixture(&["a.rs"]);
    let mut mode = live(dir.path());
    assert_eq!(mode.focus, Focus::Sidebar);
    assert_eq!(window_text(&mut mode).matches("╮").count(), 2);
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));

    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);
    assert!(window_text(&mut mode).contains("Counter { value: 0 }"));
    assert!(!window_text(&mut mode).contains("struct Counter {"));

    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);
    assert!(window_text(&mut mode).contains("struct Counter {"));

    Mode::handle_key(&mut mode, KeyCode::Char('x'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('x'), 20);
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));
    assert_eq!(window_text(&mut mode).matches("╮").count(), 2);
}

#[test]
fn sidebar_z_on_a_directory_expands_every_file_under_it() {
    let dir = two_hunk_fixture(&["src/a.rs", "src/b.rs", "other.rs"]);
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    mode.snap_diff_to_selected_file();

    Mode::handle_key(&mut mode, KeyCode::Char('z'), 20);
    for path in ["src/a.rs", "src/b.rs"] {
        select_file(&mut mode, path);
        assert!(
            window_text(&mut mode).contains("Counter { value: 0 }"),
            "{path} expanded"
        );
    }

    select_file(&mut mode, "other.rs");
    assert!(!window_text(&mut mode).contains("Counter { value: 0 }"));
}

#[test]
fn sidebar_z_keeps_the_diff_scroll() {
    let dir = two_hunk_fixture(&["a.rs"]);
    let mut mode = live(dir.path());
    window_text(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Char('J'), 5);
    let scroll = mode.unstaged.cursor.scroll;
    assert!(scroll > 0);

    Mode::handle_key(&mut mode, KeyCode::Char('z'), 5);
    assert!(window_text(&mut mode).contains("Counter { value: 0 }"));
    assert_eq!(mode.unstaged.cursor.scroll, scroll);
}

fn long_function(lines: usize, changed: Option<usize>) -> String {
    let mut text = String::from("fn long() {\n");
    for n in 1..=lines {
        if Some(n) == changed {
            text.push_str(&format!("    let v{n} = {n} * 2;\n"));
        } else {
            text.push_str(&format!("    let v{n} = {n};\n"));
        }
    }
    text.push_str("}\n");
    text
}

fn diff_body(screen: &[String]) -> Vec<String> {
    screen
        .iter()
        .map(|row| row.chars().skip(31).collect::<String>())
        .collect()
}

#[test]
fn a_visited_file_opens_with_its_first_change_on_screen() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.rs"), long_function(40, None)).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    write_and_store(dir.path(), "a.rs", &long_function(40, Some(36)));
    let mut mode = live(dir.path());

    let body = diff_body(&settle(&mut mode));
    assert!(
        body.iter().any(|row| row.contains("let v36 = 36 * 2;")),
        "{}",
        body.join("\n")
    );
    assert!(cursor_text(&mut mode).contains("let v36 = 36;"));
}

fn edited_txt(changed: &[usize]) -> String {
    (1..=100)
        .map(|n| {
            if changed.contains(&n) {
                format!("line {n} edited\n")
            } else {
                format!("line {n}\n")
            }
        })
        .collect()
}

fn txt_repo(changed: &[usize]) -> (TempDir, TestRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.txt"), numbered(100)).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    write_and_store(dir.path(), "a.txt", &edited_txt(changed));
    (dir, repo)
}

#[test]
fn a_visited_file_taller_than_the_screen_opens_at_its_first_hunk() {
    let (dir, _repo) = txt_repo(&[10, 60]);
    let mut mode = live(dir.path());

    let body = diff_body(&settle(&mut mode));
    assert!(body[2].starts_with("──╮"), "{}", body.join("\n"));
    assert!(body[3].starts_with("7 │"), "{}", body.join("\n"));
}

#[test]
fn a_long_symlink_turned_into_a_file_opens_with_its_note_on_screen() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("target.txt"), "target\n").unwrap();
    std::os::unix::fs::symlink("target.txt", dir.path().join("f.txt")).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    fs::remove_file(dir.path().join("f.txt")).unwrap();
    fs::write(dir.path().join("f.txt"), numbered(60)).unwrap();
    let mut mode = live(dir.path());

    let body = diff_body(&settle(&mut mode));
    let row = |text: &str| body.iter().position(|row| row.contains(text));
    let note = row("type change: symlink \u{2192} regular file");
    let target = row("target.txt \u{2192}");
    let content = row("line 1 ");
    assert!(
        note.is_some() && note < target && target < content,
        "{}",
        body.join("\n")
    );
    let (_, anchor) = mode.unstaged.cursor_line().unwrap();
    assert_eq!((anchor.path.as_str(), anchor.line), ("f.txt", 1));
}

#[test]
fn a_visited_file_that_fits_keeps_its_header() {
    let (dir, _repo) = txt_repo(&[10]);
    let mut mode = live(dir.path());

    let rows = settle(&mut mode);
    assert_eq!(mode.unstaged.cursor.scroll, 0, "{}", rows.join("\n"));
    assert!(rows[0].contains(" a.txt "), "{}", rows[0]);
}

#[test]
fn each_staging_column_opens_at_its_own_first_change() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.rs"), long_function(40, None)).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    let staged = long_function(40, Some(36));
    fs::write(dir.path().join("a.rs"), &staged).unwrap();
    stage_all(&repo);
    write_and_store(
        dir.path(),
        "a.rs",
        &staged.replace("let v38 = 38;", "let v38 = 38 * 2;"),
    );
    let mut mode = live(dir.path());

    let body = settle(&mut mode).join("\n");
    assert!(body.contains("let v38 = 38 * 2;"), "{body}");

    Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    let body = settle(&mut mode).join("\n");
    assert!(body.contains("let v36 = 36 * 2;"), "{body}");
}

#[test]
fn scrolling_before_the_file_renders_cancels_the_landing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.rs"), long_function(40, None)).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    write_and_store(dir.path(), "a.rs", &long_function(40, Some(36)));
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('K'), 20);

    let rows = settle(&mut mode);
    assert_eq!(mode.unstaged.cursor.scroll, 0, "{}", rows.join("\n"));
    assert!(rows[0].contains(" a.rs "), "{}", rows[0]);
}

#[test]
fn hidden_low_value_files_stay_hidden_across_a_reload() {
    let (dir, _) = fixture(&["CHANGELOG.md", "src/a.txt", "tests/a.txt"]);
    for path in ["CHANGELOG.md", "tests/a.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    mode.review = super::review::Review::with_sender(fake_jev("src/a.txt"));
    mode.start_review();
    wait_for_review(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Char('f'), 20);

    fs::write(dir.path().join("src/a.txt"), "edited\n").unwrap();
    mode.reload(
        Viewport {
            height: 20,
            diff_width: 80,
        },
        &theme(),
    )
    .unwrap();
    wait_for_review(&mut mode);

    let shown: Vec<_> = mode
        .sidebar
        .display_order()
        .iter()
        .map(|&index| display_path(&mode.model.files[index].file).to_string())
        .collect();
    assert_eq!(shown, ["CHANGELOG.md", "src/a.txt"]);
}

#[test]
fn gitbutler_mode_shows_one_uncommitted_column_and_one_discard() {
    let (dir, repo) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "staged\n").unwrap();
    stage_all(&repo);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live_in(dir.path(), Backend::GitButler);
    let after = settle(&mut mode).join("\n");
    assert!(
        after.lines().next().unwrap_or_default().contains(" a.txt "),
        "{after}"
    );
    assert!(!after.contains("Staged"), "{after}");

    Mode::handle_key(&mut mode, KeyCode::Char('d'), 20);
    finish(&mut mode);
    let menu = screen(&mut mode, DrawBudget::Full).join("\n");
    assert!(menu.contains("Discard all changes"), "{menu}");
    assert!(!menu.contains("Discard unstaged changes"), "{menu}");
}

#[test]
fn titles_say_when_f_hides_low_value_changes() {
    let (dir, _) = fixture(&["src/a.txt"]);
    fs::write(dir.path().join("src/a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    let top = |mode: &mut FilesMode| screen(mode, DrawBudget::Full)[0].clone();
    let flags = |top: &str| {
        let sidebar: String = top.chars().take(30).collect();
        let diff: String = top.chars().skip(30).collect();
        (sidebar.contains('\u{f0b0}'), diff.contains('\u{f0b0}'))
    };
    assert_eq!(flags(&top(&mut mode)), (false, false), "{}", top(&mut mode));

    Mode::handle_key(&mut mode, KeyCode::Char('f'), 20);
    assert_eq!(flags(&top(&mut mode)), (true, true), "{}", top(&mut mode));

    Mode::handle_key(&mut mode, KeyCode::Char('f'), 20);
    assert_eq!(flags(&top(&mut mode)), (false, false), "{}", top(&mut mode));
}

#[test]
fn custom_commands_can_take_shift_f() {
    let (dir, _) = fixture(&["a.txt"]);
    let mode = live(dir.path());
    assert!(Mode::reserves_key(&mode, KeyCode::Char('f')));
    assert!(!Mode::reserves_key(&mode, KeyCode::Char('F')));
}

fn shown_paths(mode: &FilesMode) -> Vec<String> {
    mode.sidebar
        .display_order()
        .iter()
        .map(|&index| display_path(&mode.model.files[index].file).to_string())
        .collect()
}

fn side_title(mode: &mut FilesMode) -> String {
    screen(mode, DrawBudget::Full)[0].chars().take(30).collect()
}

#[test]
fn v_hides_the_selected_file_and_the_title_counts_it() {
    let (dir, _) = fixture(&["a.txt", "b.txt"]);
    for path in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    assert!(!side_title(&mut mode).contains("✓"));

    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);

    assert_eq!(shown_paths(&mode), ["b.txt"]);
    assert_eq!(mode.selected_file(), Some("b.txt"));
    assert!(
        side_title(&mut mode).contains("✓ 1"),
        "{}",
        side_title(&mut mode)
    );
}

#[test]
fn v_on_a_directory_marks_its_files_and_v_on_the_rest_unmarks_them() {
    let (dir, _) = fixture(&["src/a.txt", "src/b.txt", "z.txt"]);
    for path in ["src/a.txt", "src/b.txt", "z.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);
    assert_eq!(shown_paths(&mode), ["z.txt"]);

    Mode::handle_key(&mut mode, KeyCode::Char('V'), 20);
    assert_eq!(shown_paths(&mode), ["src/a.txt", "src/b.txt", "z.txt"]);
    assert!(mode.sidebar.select_directory_path("src/", 20));
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('V'), 20);
    assert_eq!(shown_paths(&mode), ["src/a.txt", "src/b.txt", "z.txt"]);
}

#[test]
fn shift_v_shows_reviewed_files_with_a_check() {
    let (dir, _) = fixture(&["a.txt", "b.txt"]);
    for path in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('V'), 20);

    assert_eq!(shown_paths(&mode), ["a.txt", "b.txt"]);
    let rows = screen(&mut mode, DrawBudget::Full);
    let row = |name: &str| {
        rows.iter()
            .map(|row| row.chars().take(30).collect::<String>())
            .find(|row| row.contains(name))
            .unwrap()
    };
    assert!(row("a.txt").contains('✓'), "{}", row("a.txt"));
    assert!(!row("b.txt").contains('✓'), "{}", row("b.txt"));
    assert!(!side_title(&mut mode).contains('✓'), "nothing is hidden");

    Mode::handle_key(&mut mode, KeyCode::Char('V'), 20);
    assert_eq!(shown_paths(&mode), ["b.txt"]);
}

#[test]
fn staging_keeps_a_reviewed_file_hidden_and_an_edit_brings_it_back() {
    let (dir, _) = fixture(&["a.txt", "b.txt"]);
    for path in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);
    let viewport = Viewport {
        height: 20,
        diff_width: 80,
    };

    TestRepo::open(dir.path()).git(&["add", "a.txt"]);
    mode.reload(viewport, &theme()).unwrap();
    assert!(mode.model.stages["a.txt"].is_staged());
    assert_eq!(shown_paths(&mode), ["b.txt"]);

    fs::write(dir.path().join("a.txt"), "edited again\n").unwrap();
    mode.reload(viewport, &theme()).unwrap();
    assert_eq!(shown_paths(&mode), ["a.txt", "b.txt"]);
    Mode::handle_key(&mut mode, KeyCode::Char('V'), 20);
    let rows = screen(&mut mode, DrawBudget::Full).join("\n");
    assert!(!rows.contains('✓'), "the mark is gone: {rows}");
}

#[test]
fn reviewing_every_file_says_so_instead_of_no_changes() {
    let (dir, _) = fixture(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);

    assert_eq!(mode.section_note(), Some("(all reviewed)"));
    assert!(!mode.is_clean());
    let rows = screen(&mut mode, DrawBudget::Full).join("\n");
    assert!(rows.contains("All files reviewed."), "{rows}");
    assert!(!rows.contains("No local changes."), "{rows}");
}

#[test]
fn y_copies_a_comment_on_a_reviewed_file_as_current() {
    let (dir, _) = fixture(&["a.txt", "b.txt"]);
    for path in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(path), "edited\n").unwrap();
    }
    let mut mode = live(dir.path());
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    settle(&mut mode);
    Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    Mode::handle_key(&mut mode, KeyCode::Char('c'), 20);
    for c in "looks fine".chars() {
        Mode::handle_key(&mut mode, KeyCode::Char(c), 20);
    }
    Mode::handle_key(&mut mode, KeyCode::Enter, 20);
    Mode::handle_key(&mut mode, KeyCode::Char('v'), 20);
    assert_eq!(shown_paths(&mode), ["b.txt"]);

    let AppCommand::CopyToClipboard(text) = Mode::handle_key(&mut mode, KeyCode::Char('y'), 20)
    else {
        panic!("y copies");
    };
    assert!(text.contains("a.txt:1\n"), "{text}");
    assert!(text.contains("looks fine"), "{text}");
    assert!(!text.contains("(outdated)"), "{text}");
}

#[test]
fn custom_commands_cannot_take_v_or_shift_v() {
    let (dir, _) = fixture(&["a.txt"]);
    let mode = live(dir.path());
    assert!(Mode::reserves_key(&mode, KeyCode::Char('v')));
    assert!(Mode::reserves_key(&mode, KeyCode::Char('V')));
}

#[test]
fn an_absent_index_blob_lists_every_file_and_shows_why_in_its_pane() {
    let (dir, repo) = fixture(&["good.txt", "bad.txt"]);
    fs::write(dir.path().join("good.txt"), "edited\n").unwrap();
    let absent = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
    repo.git(&[
        "update-index",
        "--cacheinfo",
        &format!("100644,{absent},bad.txt"),
    ]);

    let mut mode = live(dir.path());

    assert_eq!(mode.section_note(), None);
    let mut paths: Vec<_> = mode
        .sidebar
        .display_order()
        .iter()
        .map(|&index| display_path(&mode.model.files[index].file).to_string())
        .collect();
    paths.sort();
    assert_eq!(paths, ["bad.txt", "good.txt"]);
    select_file(&mut mode, "bad.txt");
    let pane: Vec<_> = mode
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect();
    let message = format!("missing index blob {absent} for bad.txt");
    assert!(pane.iter().any(|line| line.contains(&message)), "{pane:#?}");
}

/// A repo with `paths` committed as thirty numbered lines.
fn numbered_fixture(paths: &[&str]) -> (TempDir, TestRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    for path in paths {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, numbered(30)).unwrap();
    }
    stage_all(&repo);
    commit_index(&repo, "initial");
    (dir, repo)
}

/// Thirty numbered lines with `edit` applied to its lines.
fn edited(edit: impl FnOnce(&mut Vec<String>)) -> String {
    let mut lines: Vec<String> = numbered(30).lines().map(str::to_string).collect();
    edit(&mut lines);
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// The file, relative to `dir`, and the line a custom command runs on.
fn command_target(mode: &mut FilesMode, dir: &Path) -> (String, Option<usize>) {
    crate::cli::browse::test_screen::screen(mode);
    let target = Mode::command_target(mode).expect("a command target");
    let root = dir.canonicalize().unwrap();
    let path = target.path.canonicalize().unwrap();
    let relative = path.strip_prefix(&root).unwrap();
    (relative.to_string_lossy().into_owned(), target.line)
}

/// Open the selection's diff and focus it, as `Enter` does.
fn open_diff(mode: &mut FilesMode) {
    crate::cli::browse::test_screen::screen(mode);
    Mode::handle_key(mode, KeyCode::Enter, 20);
    crate::cli::browse::test_screen::screen(mode);
}

#[test]
fn a_custom_command_runs_on_the_added_line_under_the_cursor() {
    let (dir, _) = numbered_fixture(&["a.txt"]);
    let text = edited(|lines| {
        lines
            .splice(10..10, ["new 11".into(), "new 12".into()])
            .for_each(drop)
    });
    fs::write(dir.path().join("a.txt"), text).unwrap();
    let mut mode = live(dir.path());
    open_diff(&mut mode);

    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(11))
    );
    Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(12))
    );
}

#[test]
fn a_custom_command_on_a_removed_line_runs_on_the_line_that_follows_it() {
    let (dir, _) = numbered_fixture(&["a.txt"]);
    let text = edited(|lines| lines.drain(9..11).for_each(drop));
    fs::write(dir.path().join("a.txt"), text).unwrap();
    let mut mode = live(dir.path());
    open_diff(&mut mode);

    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(10))
    );
    Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(10))
    );
}

#[test]
fn a_custom_command_on_a_removal_at_the_end_of_a_file_runs_on_the_line_above_it() {
    let (dir, _) = numbered_fixture(&["a.txt", "b.txt"]);
    fs::write(dir.path().join("a.txt"), edited(|lines| lines.truncate(28))).unwrap();
    fs::write(
        dir.path().join("b.txt"),
        edited(|lines| lines[0] = "x".into()),
    )
    .unwrap();
    let mut mode = live(dir.path());
    select_file(&mut mode, "a.txt");
    open_diff(&mut mode);

    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(28))
    );
}

#[test]
fn a_custom_command_on_a_staged_line_runs_on_its_line_in_the_working_tree() {
    let (dir, repo) = numbered_fixture(&["a.txt"]);
    let staged = edited(|lines| lines[19] = "staged 20".into());
    fs::write(dir.path().join("a.txt"), &staged).unwrap();
    stage_all(&repo);
    let worktree = format!("top 1\ntop 2\ntop 3\n{staged}");
    fs::write(dir.path().join("a.txt"), worktree).unwrap();
    let mut mode = live(dir.path());
    open_diff(&mut mode);
    if mode.shown() != Column::Staged {
        Mode::handle_key(&mut mode, KeyCode::Char('s'), 20);
    }
    assert_eq!(mode.shown(), Column::Staged);
    while mode
        .pane(Column::Staged)
        .cursor_anchor()
        .map(|anchor| (anchor.side, anchor.line))
        != Some((LineSide::Index, 20))
    {
        Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
        crate::cli::browse::test_screen::screen(&mut mode);
    }

    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), Some(23))
    );
}

#[test]
fn a_custom_command_from_the_side_panel_runs_on_the_selected_file_without_a_line() {
    let (dir, _) = numbered_fixture(&["a.txt"]);
    fs::write(
        dir.path().join("a.txt"),
        edited(|lines| lines[19] = "x".into()),
    )
    .unwrap();
    let mut mode = live(dir.path());

    assert_eq!(
        command_target(&mut mode, dir.path()),
        ("a.txt".into(), None)
    );
}

#[test]
fn a_custom_command_in_a_directory_s_diffs_runs_on_the_file_under_the_cursor() {
    let (dir, _) = numbered_fixture(&["src/a.txt", "src/b.txt"]);
    for path in ["src/a.txt", "src/b.txt"] {
        fs::write(dir.path().join(path), edited(|lines| lines[4] = "x".into())).unwrap();
    }
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    mode.focus = Focus::Diff;
    Mode::handle_key(&mut mode, KeyCode::Char('o'), 20);
    crate::cli::browse::test_screen::screen(&mut mode);

    let mut seen = Vec::new();
    for _ in 0..40 {
        seen.push(command_target(&mut mode, dir.path()));
        Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    }
    assert!(seen.contains(&("src/a.txt".into(), Some(5))), "{seen:?}");
    assert!(seen.contains(&("src/b.txt".into(), Some(5))), "{seen:?}");
}

#[test]
fn a_custom_command_on_a_summary_row_runs_where_the_row_opens() {
    let (dir, _) = fixture(&["src/a.rs", "src/b.rs"]);
    fs::write(dir.path().join("src/a.rs"), "edited\n").unwrap();
    fs::write(
        dir.path().join("src/b.rs"),
        "fn a() {\n    1\n}\n\nfn b() {\n    3\n}\n",
    )
    .unwrap();
    let mut mode = live(dir.path());
    assert!(mode.sidebar.select_directory_path("src/", 20));
    mode.focus = Focus::Diff;

    let mut seen = Vec::new();
    for _ in 0..10 {
        seen.push(command_target(&mut mode, dir.path()));
        Mode::handle_key(&mut mode, KeyCode::Char('j'), 20);
    }
    assert!(seen.contains(&("src/b.rs".into(), None)), "{seen:?}");
    assert!(seen.contains(&("src/b.rs".into(), Some(5))), "{seen:?}");
}

/// Draw until the rendered Markdown and the diff blocks are done.
fn settle_markdown(mode: &mut FilesMode) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    screen(mode, DrawBudget::Full);
    while mode.unstaged.markdown.pending() || mode.unstaged.cache.pending() {
        mode.background(true);
        screen(mode, DrawBudget::Full);
        assert!(Instant::now() < deadline, "render did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    diff_body(&screen(mode, DrawBudget::Full)).join("\n")
}

#[test]
fn a_rendered_markdown_file_opens_at_its_first_change() {
    let doc = |edit: bool| -> String {
        let code: String = (1..=60)
            .map(|n| match n {
                55 if edit => format!("code {n} edited\n"),
                _ => format!("code {n}\n"),
            })
            .collect();
        format!("# Title\n\n```\n{code}```\n")
    };
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.md"), doc(false)).unwrap();
    stage_all(&repo);
    commit_index(&repo, "initial");
    write_and_store(dir.path(), "a.md", &doc(true));
    let mut mode = live(dir.path());

    let rendered = settle_markdown(&mut mode);
    assert!(rendered.contains("code 55 edited"), "{rendered}");
}
