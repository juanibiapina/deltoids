use super::model::ResolvedFile;
use super::test_support::*;
use super::*;

fn sidebar_paths(state: &FilesMode) -> Vec<String> {
    state
        .sidebar
        .display_order()
        .iter()
        .map(|&index| display_path(&state.model.files[index].file).to_string())
        .collect()
}

fn sidebar_texts(state: &FilesMode) -> Vec<String> {
    state.sidebar.rows().iter().map(line_text).collect()
}

fn four_files() -> FilesMode {
    make_state(&[
        resolved("CHANGELOG.md"),
        resolved("Cargo.lock"),
        resolved("src/a.rs"),
        resolved("tests/a.rs"),
    ])
}

/// A stand-in for Jev: hunks of `core_path` are critical core code,
/// hunks under `tests/` are routine tests, and every other hunk is a
/// routine refactor.
pub(super) fn fake_jev(core_path: &'static str) -> review::Sender {
    std::sync::Arc::new(move |post: deltoids_jev::Post<'_>| {
        let body: serde_json::Value = serde_json::from_str(post.body).unwrap();
        let mut answers = serde_json::Map::new();
        for (id, hunk) in body["state"]["hunks"].as_object().unwrap() {
            let file = hunk["file"].as_str().unwrap();
            let (role, attention) = if file == core_path {
                ("core", 2.0)
            } else if file.starts_with("tests/") {
                ("test", 1.0)
            } else {
                ("refactor", 1.0)
            };
            answers.insert(
                format!("role_{id}"),
                serde_json::json!({ "choice": role, "confidence": 0.9 }),
            );
            answers.insert(
                format!("attention_{id}"),
                serde_json::json!({
                    "score": attention,
                    "probabilities": { "2": (attention - 1.0_f64).max(0.0) },
                }),
            );
            answers.insert(format!("breaking_{id}"), serde_json::json!({ "noul": 0.0 }));
        }
        Ok(deltoids_jev::Reply {
            status: 200,
            body: serde_json::json!({ "answers": answers }).to_string(),
        })
    })
}

fn failing_jev() -> review::Sender {
    std::sync::Arc::new(|_: deltoids_jev::Post<'_>| {
        Ok(deltoids_jev::Reply {
            status: 401,
            body: String::new(),
        })
    })
}

pub(super) fn wait_for_review(state: &mut FilesMode) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.review.pending() {
        state.background(true);
        assert!(Instant::now() < deadline, "review job did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn with_jev(files: &[ResolvedFile], sender: review::Sender) -> FilesMode {
    let mut state = make_state(files);
    state.review = review::Review::with_sender(sender);
    state.start_review();
    state
}

#[test]
fn jev_tags_rows_without_moving_the_tree() {
    let files = [resolved("a/x.rs"), resolved("b/y.rs")];
    let tree = sidebar_paths(&make_state(&files));

    let mut state = with_jev(&files, fake_jev("b/y.rs"));
    wait_for_review(&mut state);

    assert_eq!(sidebar_paths(&state), tree);
    assert_eq!(
        sidebar_texts(&state),
        ["▼ a/", "  M x.rs +1 -1", "▼ b/", "  M y.rs +1 -1"]
    );
    let notes: Vec<Option<String>> = state
        .sidebar
        .row_notes()
        .iter()
        .map(|note| note.as_ref().map(line_text))
        .collect();
    assert_eq!(
        notes,
        [
            None,
            Some("refactor ●".to_string()),
            None,
            Some("core ●".to_string())
        ]
    );
}

#[test]
fn without_jev_rows_keep_their_line_counts_and_carry_no_tags() {
    let state = four_files();

    assert_eq!(
        sidebar_texts(&state),
        [
            "M CHANGELOG.md +1 -1",
            "M Cargo.lock +1 -1",
            "▼ src/",
            "  M a.rs +1 -1",
            "▼ tests/",
            "  M a.rs +1 -1"
        ]
    );
    assert!(state.sidebar.row_notes().iter().all(Option::is_none));
}

#[test]
fn a_failed_jev_call_leaves_the_rows_untagged() {
    let mut state = with_jev(
        &[resolved("src/a.rs"), resolved("tests/a.rs")],
        failing_jev(),
    );
    wait_for_review(&mut state);

    assert_eq!(
        state.status.as_deref(),
        Some("Jev unavailable: Jev rejected the API key")
    );
    assert!(sidebar_texts(&state).contains(&"  M a.rs +1 -1".to_string()));
}

#[test]
fn lockfiles_are_tagged_without_asking_jev() {
    let state = four_files_with_jev();

    let lockfile_row = state
        .sidebar
        .rows()
        .iter()
        .position(|row| line_text(row).contains("Cargo.lock"))
        .unwrap();
    let note = state.sidebar.row_notes()[lockfile_row]
        .as_ref()
        .map(line_text);

    assert_eq!(note.as_deref(), Some("lockfile  "));
}

fn four_files_with_jev() -> FilesMode {
    let mut state = with_jev(
        &[
            resolved("CHANGELOG.md"),
            resolved("Cargo.lock"),
            resolved("src/a.rs"),
            resolved("tests/a.rs"),
        ],
        fake_jev("src/a.rs"),
    );
    wait_for_review(&mut state);
    state
}

#[test]
fn f_hides_low_value_files_and_brings_them_back() {
    let mut state = four_files_with_jev();
    let all = sidebar_paths(&state);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    assert_eq!(sidebar_paths(&state), ["CHANGELOG.md", "src/a.rs"]);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    assert_eq!(sidebar_paths(&state), all);
}

#[test]
fn f_hides_nothing_without_jev() {
    let mut state = four_files();
    let all = sidebar_paths(&state);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);

    assert_eq!(sidebar_paths(&state), all);
}

/// `src/a.txt` with an import hunk near the top and a core hunk near
/// the bottom, judged by a Jev that calls `use` lines imports.
fn import_and_core_hunks() -> FilesMode {
    let before: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    let after = before
        .replace("line 2\n", "use b;\n")
        .replace("line 35\n", "core change\n");
    let file = ResolvedFile {
        file: file_diff("src/a.txt"),
        before,
        after,
    };
    let jev: review::Sender = std::sync::Arc::new(|post: deltoids_jev::Post<'_>| {
        let body: serde_json::Value = serde_json::from_str(post.body).unwrap();
        let mut answers = serde_json::Map::new();
        for (id, hunk) in body["state"]["hunks"].as_object().unwrap() {
            let diff = hunk["diff"].as_str().unwrap();
            let (role, attention) = if diff.contains("+use ") {
                ("imports", 0.0)
            } else {
                ("core", 1.0)
            };
            answers.insert(
                format!("role_{id}"),
                serde_json::json!({ "choice": role, "confidence": 0.9 }),
            );
            answers.insert(
                format!("attention_{id}"),
                serde_json::json!({
                    "score": attention,
                    "probabilities": { "2": (attention - 1.0_f64).max(0.0) },
                }),
            );
            answers.insert(format!("breaking_{id}"), serde_json::json!({ "noul": 0.0 }));
        }
        Ok(deltoids_jev::Reply {
            status: 200,
            body: serde_json::json!({ "answers": answers }).to_string(),
        })
    });
    let mut state = with_jev(&[file], jev);
    wait_for_review(&mut state);
    state
}

fn diff_texts(state: &mut FilesMode) -> Vec<String> {
    state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .collect()
}

#[test]
fn f_collapses_low_value_hunks_and_brings_them_back() {
    let mut state = import_and_core_hunks();
    let all = diff_texts(&mut state);
    assert!(all.iter().any(|text| text.contains("use b;")), "{all:#?}");

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    let hidden = diff_texts(&mut state);
    assert!(
        !hidden.iter().any(|text| text.contains("use b;")),
        "{hidden:#?}"
    );
    assert!(
        hidden.contains(&"imports hunk hidden".to_string()),
        "{hidden:#?}"
    );
    assert!(
        hidden.iter().any(|text| text.contains("core change")),
        "{hidden:#?}"
    );
    let marker = hidden
        .iter()
        .position(|text| text == "imports hunk hidden")
        .unwrap();
    assert!(
        hidden[marker - 2].starts_with("1 │") && hidden[marker - 2].ends_with("imports  "),
        "{hidden:#?}"
    );

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    assert_eq!(diff_texts(&mut state), all);
}

#[test]
fn f_hides_low_value_files_and_hunks_together() {
    let mut state = import_and_core_hunks();
    let all_paths = sidebar_paths(&state);
    let all_diff = diff_texts(&mut state);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    assert_eq!(sidebar_paths(&state), ["src/a.txt"]);
    let hidden = diff_texts(&mut state);
    assert!(
        hidden.contains(&"imports hunk hidden".to_string()),
        "{hidden:#?}"
    );

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    assert_eq!(sidebar_paths(&state), all_paths);
    assert_eq!(diff_texts(&mut state), all_diff);
}

#[test]
fn f_hides_nothing_in_the_diff_without_jev() {
    let mut state = four_files();
    let all = diff_texts(&mut state);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);

    assert_eq!(diff_texts(&mut state), all);
}

#[test]
fn hiding_the_hunk_under_the_cursor_moves_the_cursor_to_a_shown_line() {
    let mut state = import_and_core_hunks();
    diff_texts(&mut state);
    let row = state
        .unstaged
        .rows()
        .iter()
        .position(|row| row.place.as_ref().is_some_and(|place| place.hunk == 0))
        .unwrap();
    state.unstaged.select_row(row);

    Mode::handle_key(&mut state, KeyCode::Char('f'), 20);
    diff_texts(&mut state);

    let (place, _) = state.unstaged.cursor_line().unwrap();
    assert_eq!(place.hunk, 1);
}

fn hunk_header_texts(state: &mut FilesMode) -> Vec<String> {
    state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .map(line_text)
        .filter(|text| text.contains('│'))
        .collect()
}

#[test]
fn hunk_headers_show_the_role_and_an_attention_dot_at_the_right_edge() {
    let mut state = make_state(&[resolved("src/a.rs")]);
    let before = hunk_header_texts(&mut state);
    state.review = review::Review::with_sender(fake_jev("src/a.rs"));
    state.start_review();
    wait_for_review(&mut state);

    assert!(
        before.iter().all(|text| !text.contains("core")),
        "{before:?}"
    );
    let headers = hunk_header_texts(&mut state);
    let width = state.unstaged.cached_width;
    let header = headers
        .iter()
        .find(|text| text.ends_with(" core ●"))
        .unwrap_or_else(|| panic!("{headers:?}"));
    assert!(header.starts_with("1 │  "), "{header:?}");
    assert_eq!(
        unicode_width::UnicodeWidthStr::width(header.as_str()),
        width
    );
    let spans: Vec<_> = state
        .visible_diff_window(DrawBudget::Full)
        .iter()
        .flat_map(|line| line.spans.clone())
        .collect();
    let tag = spans.iter().find(|span| span.content == "core").unwrap();
    assert_eq!(tag.style.fg, None);
    let dot = spans.iter().find(|span| span.content == "●").unwrap();
    assert_eq!(
        dot.style.fg,
        Some(deltoids::render_tui::rgb_to_color(theme().status_deleted))
    );
}

/// A repository with two commits, the second editing `src/a.rs`, and
/// the id of each.
fn two_commits() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = crate::test_git::TestRepo::init(dir.path());
    let mut ids = Vec::new();
    for text in ["fn a() {}\n", "fn a() { b() }\n"] {
        let blob = repo.blob(text.as_bytes());
        repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},src/a.rs"),
        ]);
        ids.push(repo.commit("edit"));
    }
    let second = ids.pop().unwrap();
    let first = ids.pop().unwrap();
    (dir, first, second)
}

/// Review `snapshot` with a Jev stand-in that counts its requests, and
/// wait for the view and its judgments.
fn snapshot_view(
    dir: &std::path::Path,
    snapshot: Snapshot,
) -> (
    SnapshotPanel,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let sent = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = sent.clone();
    let jev = fake_jev("src/a.rs");
    let sender: review::Sender = std::sync::Arc::new(move |post: deltoids_jev::Post<'_>| {
        counter.fetch_add(1, Ordering::SeqCst);
        jev(post)
    });
    let review = review::Review::with_sender(sender);
    let mut panel = SnapshotPanel::new(dir.to_path_buf(), snapshot, Some(review));
    let deadline = Instant::now() + Duration::from_secs(5);
    while panel.view().is_none() {
        panel.adopt(&Theme::default());
        assert!(Instant::now() < deadline, "snapshot did not build");
        std::thread::sleep(Duration::from_millis(1));
    }
    wait_for_review(panel.view().unwrap());
    (panel, sent)
}

#[test]
fn a_branch_review_asks_jev_about_its_hunks() {
    let (dir, _, second) = two_commits();
    let snapshot = Snapshot::Branch {
        name: "feature".to_string(),
        base: format!("{second}^"),
        tip: second,
        commits: Vec::new(),
    };

    let (mut panel, sent) = snapshot_view(dir.path(), snapshot);
    let view = panel.view().unwrap();

    assert!(sent.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert_eq!(view.label, "Review feature");
    assert!(view.read_only);
    assert_eq!(sidebar_paths(view), ["src/a.rs"]);
    let notes: Vec<String> = view
        .sidebar
        .row_notes()
        .iter()
        .flatten()
        .map(line_text)
        .collect();
    assert_eq!(notes, ["core ●"]);
}

fn second_commit(dir: &std::path::Path, id: &str) -> Snapshot {
    let repo = deltoids::git::Repo::discover_at(dir).unwrap();
    Snapshot::Commit(repo.commits(id, 1).unwrap().remove(0))
}

#[test]
fn a_commit_review_asks_jev_about_its_hunks() {
    let (dir, _, second) = two_commits();

    let (mut panel, sent) = snapshot_view(dir.path(), second_commit(dir.path(), &second));
    let view = panel.view().unwrap();

    assert!(sent.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert!(view.label.starts_with("Commit "));
}

#[test]
fn a_build_adopted_mid_frame_asks_for_one_more_frame() {
    use crate::cli::browse::panel::Panel;
    let (dir, _, second) = two_commits();
    let mut panel =
        SnapshotPanel::preview(dir.path().to_path_buf(), second_commit(dir.path(), &second));
    let deadline = Instant::now() + Duration::from_secs(5);
    while panel.background(true).pending {
        assert!(Instant::now() < deadline, "snapshot did not build");
        std::thread::sleep(Duration::from_millis(1));
    }

    // The side half drew `Loading…`; the main half adopts the build.
    panel.adopt(&Theme::default());

    assert!(panel.background(true).changed);
}

#[test]
fn a_commit_review_points_custom_commands_at_the_working_tree_file() {
    use crate::cli::browse::panel::Panel;
    let (dir, _, second) = two_commits();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "fn a() { b() }\n").unwrap();
    let workdir = dir.path().canonicalize().unwrap();
    for repo_dir in [dir.path().to_path_buf(), dir.path().join(".git")] {
        let mut panel = SnapshotPanel::preview(repo_dir, second_commit(dir.path(), &second));
        let deadline = Instant::now() + Duration::from_secs(5);
        while panel.view().is_none() {
            panel.adopt(&Theme::default());
            assert!(Instant::now() < deadline, "snapshot did not build");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(panel.command_target(), None, "the commit row names no file");

        panel.handle_key(KeyCode::Char('j'), 20);

        let path = panel.command_target().expect("a file is selected").path;
        assert_eq!(path.canonicalize().unwrap(), workdir.join("src/a.rs"));
    }
}

#[test]
fn a_commit_review_names_its_commit_to_custom_commands() {
    use crate::cli::browse::panel::Panel;
    let (dir, _, second) = two_commits();
    let (mut panel, _) = snapshot_view(dir.path(), second_commit(dir.path(), &second));

    panel.handle_key(KeyCode::Char('j'), 20);

    let target = panel.command_target().expect("a file is selected");
    assert_eq!(target.commit, Some(second));
}

#[test]
fn a_pull_request_review_shows_its_diff_under_its_number_and_title() {
    use crate::cli::browse::panel::Panel;
    let (dir, first, second) = two_commits();
    let repo_dir = dir.path().to_path_buf();
    let resolve: snapshot::Resolve = Box::new(move |_| {
        let snapshot = Snapshot::PullRequest {
            name: "acme/widgets#7".to_string(),
            info: crate::pull_request::PullRequestInfo {
                number: 7,
                title: "Call b".to_string(),
                author: "ada".to_string(),
                url: "https://github.com/acme/widgets/pull/7".to_string(),
                base: "main".to_string(),
                head: "ada:call-b".to_string(),
                body: "Makes `a` call `b`.".to_string(),
            },
            base: first,
            tip: second,
            commits: Vec::new(),
        };
        Ok((repo_dir, snapshot))
    });
    let review = review::Review::with_sender(fake_jev("src/a.rs"));
    let mut panel =
        SnapshotPanel::spawn("PR acme/widgets#7".to_string(), None, resolve, Some(review));
    assert_eq!(panel.label(), "PR acme/widgets#7");

    let deadline = Instant::now() + Duration::from_secs(5);
    while panel.view().is_none() {
        panel.adopt(&Theme::default());
        assert!(Instant::now() < deadline, "pull request did not build");
        std::thread::sleep(Duration::from_millis(1));
    }
    let view = panel.view().unwrap();

    assert_eq!(view.label, "PR acme/widgets#7");
    assert!(view.read_only);
    assert_eq!(sidebar_paths(view), ["src/a.rs"]);
    assert!(
        sidebar_texts(view)[0].ends_with("#7 Call b"),
        "{:?}",
        sidebar_texts(view)
    );
}

#[test]
fn a_pull_request_shows_its_description_while_its_files_load() {
    use crate::cli::browse::panel::Panel;
    let (release, released) = std::sync::mpsc::channel::<()>();
    let resolve: snapshot::Resolve = Box::new(move |shown| {
        shown(&crate::pull_request::PullRequestInfo {
            number: 7,
            title: "Call b".to_string(),
            author: "ada".to_string(),
            url: "https://github.com/acme/widgets/pull/7".to_string(),
            base: "main".to_string(),
            head: "ada:call-b".to_string(),
            body: "Why a calls b.".to_string(),
        });
        let _ = released.recv();
        Err("stopped".to_string())
    });
    let mut panel = SnapshotPanel::spawn("PR acme/widgets#7".to_string(), None, resolve, None);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !panel.background(true).changed {
        assert!(Instant::now() < deadline, "the description did not come");
        std::thread::sleep(Duration::from_millis(1));
    }

    let backend = ratatui::backend::TestBackend::new(60, 14);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let [side, main] = ratatui::layout::Layout::horizontal([
                ratatui::layout::Constraint::Length(20),
                ratatui::layout::Constraint::Fill(1),
            ])
            .areas(frame.area());
            panel.draw_side(
                frame,
                side,
                crate::cli::browse::panel::panel_title("PR"),
                true,
                &Theme::default(),
            );
            panel.draw_main(
                frame,
                main,
                false,
                &Theme::default(),
                crate::cli::browse::mode::DrawBudget::Full,
            );
        })
        .unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    release.send(()).unwrap();

    assert!(screen.contains("pull request #7"), "{screen}");
    assert!(screen.contains("Why a calls b."), "{screen}");
    assert!(screen.contains("Loading files"), "{screen}");
}
