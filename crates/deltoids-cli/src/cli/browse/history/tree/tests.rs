use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::{Paragraph, Widget};

use super::*;
use crate::cli::browse::vcs::test_support::branch;

const NOW: i64 = 1_000_000;

fn content() -> OverviewContent {
    let commit = git::Commit {
        id: "ba53cbb5d02a88c42ed0fba5bb94092e594eeaad".into(),
        short_id: "ba53cbb".into(),
        summary: "top".into(),
        message: "top".into(),
        author: "t".into(),
        email: "t@t".into(),
        time: NOW,
    };
    let mut top = branch("top-feature");
    top.id = Some("to".into());
    top.commits = vec![StatusCommit {
        id: "swuu".into(),
        commit,
    }];
    OverviewContent {
        stacks: vec![Stack {
            branches: vec![top],
        }],
        others_heading: "unapplied",
        base: Some(Base {
            id: "3917b63b1afceb59f7c748f6bfe40c5c8bceeb93".into(),
            target: Some("origin/main".into()),
            date: "2026-10-14".into(),
            summary: "init".into(),
            behind: 2,
        }),
        others: Vec::new(),
    }
}

fn fg_of(line: &Line<'_>, text: &str) -> Option<Color> {
    line.spans.iter().find(|s| s.content == text)?.style.fg
}

#[test]
fn the_base_closes_the_stacks_under_the_upstream_lag() {
    let tree = Tree::new(content(), None);

    let lines: Vec<String> = tree
        .lines(NOW, &Theme::default())
        .iter()
        .map(Line::to_string)
        .collect();

    assert_eq!(
        lines[lines.len() - 2..],
        [
            "┊ origin/main +2",
            "┴ 3917b63 (common base, origin/main) 2026-10-14 init"
        ]
    );
    assert!(tree.is_selectable(lines.len() - 1));
}

#[test]
fn the_base_keeps_its_own_key_beside_a_branch_named_like_its_target() {
    let mut content = content();
    content.others = vec![branch("origin/main")];
    let tree = Tree::new(content, None);
    let base = (0..tree.len())
        .find(|&row| tree.key(row) == Some(Key::Base))
        .expect("the base row has a key");

    assert_eq!(tree.find(&Key::Base), Some(base));
    assert!(
        tree.find(&Key::Branch("origin/main".into()))
            .is_some_and(|row| row != base)
    );
}

#[test]
fn no_upstream_row_without_lag() {
    let mut content = content();
    content.base.as_mut().unwrap().behind = 0;

    let lines = Tree::new(content, None).lines(NOW, &Theme::default());

    assert!(!lines.iter().any(|line| line.to_string().contains("+0")));
}

/// [`content`] with `pr` on its lane `top-feature`.
fn content_with(pr: PullRequest) -> OverviewContent {
    let mut content = content();
    content.stacks[0].branches[0].pr = Some(pr);
    content
}

#[test]
fn each_ci_state_ends_the_lane_with_its_mark_in_its_color() {
    let theme = Theme {
        status_added: (2, 2, 2),
        status_deleted: (3, 3, 3),
        muted: (5, 5, 5),
        ..Theme::default()
    };
    let rgb = |(r, g, b)| Some(Color::Rgb(r, g, b));
    let marks = [
        (Checks::Passing, "✓", theme.status_added),
        (Checks::Failing, "✗", theme.status_deleted),
        (Checks::Pending, "…", theme.muted),
    ];

    for (checks, mark, color) in marks {
        let pr = PullRequest {
            number: 31,
            checks: Some(checks),
            title: None,
            url: None,
            body: None,
        };
        let lines = Tree::new(content_with(pr), None).lines(NOW, &theme);

        let row = &lines[0];
        assert_eq!(
            row.to_string(),
            format!("┊╭┄ to [top-feature] #31 {mark}"),
            "{checks:?}"
        );
        assert_eq!(fg_of(row, mark), rgb(color), "{checks:?}");
    }
}

/// A passing pull request #31 titled `title`.
fn titled(title: &str) -> PullRequest {
    PullRequest {
        number: 31,
        checks: Some(Checks::Passing),
        title: Some(title.into()),
        url: Some("https://github.com/o/r/pull/31".into()),
        body: None,
    }
}

#[test]
fn a_lane_row_shows_the_pull_request_number_in_bold_and_leaves_the_title_off() {
    let lines = Tree::new(content_with(titled("Fix it")), None).lines(NOW, &Theme::default());

    let row = &lines[0];
    assert_eq!(row.to_string(), "┊╭┄ to [top-feature] #31 ✓");
    let bold: Vec<&str> = row
        .spans
        .iter()
        .filter(|span| span.style.add_modifier.contains(Modifier::BOLD))
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(bold, ["to", "31"]);
}

#[test]
fn a_narrow_sidebar_clips_the_badge_before_the_lane_name() {
    let lines = Tree::new(content_with(titled("Fix it")), None).lines(NOW, &Theme::default());
    let clipped = |width| {
        let area = Rect::new(0, 0, width, 1);
        let mut buffer = Buffer::empty(area);
        Paragraph::new(vec![lines[0].clone()]).render(area, &mut buffer);
        (0..width)
            .map(|x| buffer[(x, 0)].symbol())
            .collect::<String>()
    };

    assert_eq!(clipped(26), "┊╭┄ to [top-feature] #31 ✓");
    assert_eq!(clipped(24), "┊╭┄ to [top-feature] #31");
    assert_eq!(clipped(20), "┊╭┄ to [top-feature]");
}

#[test]
fn the_main_view_title_of_a_lane_reads_like_its_badge() {
    let theme = Theme {
        status_added: (2, 2, 2),
        ..Theme::default()
    };

    let title = pr_title(&titled("Fix it"), 40, &theme);

    assert_eq!(title.to_string(), "#31 ✓: Fix it");
    let bold: Vec<&str> = title
        .spans
        .iter()
        .filter(|span| span.style.add_modifier.contains(Modifier::BOLD))
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(bold, ["31"]);
    assert_eq!(fg_of(&title, "✓"), Some(Color::Rgb(2, 2, 2)));
}

#[test]
fn a_narrow_main_view_cuts_the_pull_request_title_with_an_ellipsis() {
    let title = pr_title(&titled("Fix the bug"), 13, &Theme::default());

    assert_eq!(title.to_string(), "#31 ✓: Fix t…");
}

#[test]
fn colors_come_from_the_theme() {
    let theme = Theme {
        separator: (1, 1, 1),
        status_added: (2, 2, 2),
        status_typechange: (4, 4, 4),
        ..Theme::default()
    };
    let lines = Tree::new(content(), None).lines(NOW, &theme);
    let rgb = |(r, g, b)| Some(Color::Rgb(r, g, b));

    assert_eq!(fg_of(&lines[0], "to"), rgb(theme.separator));
    assert_eq!(fg_of(&lines[0], "top-feature"), rgb(theme.status_added));
    assert_eq!(fg_of(&lines[1], "swuu"), rgb(theme.status_typechange));
}

/// A commit that `but status` lists as `id`, with the git ID `sha`.
fn status_commit(id: &str, sha: &str, summary: &str) -> StatusCommit {
    StatusCommit {
        id: id.into(),
        commit: git::Commit {
            id: sha.into(),
            short_id: sha.into(),
            summary: summary.into(),
            message: summary.into(),
            author: "t".into(),
            email: "t@t".into(),
            time: NOW,
        },
    }
}

/// The lanes of `but-status-stacks.json`: `empty`, then `top-feature`
/// on `base-feature`, then `side` with two commits.
fn stacks() -> OverviewContent {
    let lane = |name: &str, id: &str, commits: Vec<StatusCommit>| {
        let mut lane = branch(name);
        lane.id = Some(id.into());
        lane.commits = commits;
        lane
    };
    let stack = |branches| Stack { branches };
    OverviewContent {
        stacks: vec![
            stack(vec![lane("empty", "em", Vec::new())]),
            stack(vec![
                lane(
                    "top-feature",
                    "to",
                    vec![status_commit("swuu", "c-top", "top")],
                ),
                lane(
                    "base-feature",
                    "as",
                    vec![status_commit("wzuu", "c-base", "base")],
                ),
            ]),
            stack(vec![lane(
                "side",
                "si",
                vec![
                    status_commit("wtux", "c-wtux", "unpushed"),
                    status_commit("sqlz", "c-sqlz", "after push"),
                ],
            )]),
        ],
        others_heading: "unapplied",
        base: None,
        others: Vec::new(),
    }
}

/// The file list of each commit, by its git ID.
fn file_lists(lists: &[(&str, &[&str])]) -> FileLists {
    lists
        .iter()
        .map(|(sha, paths)| {
            let files = paths.iter().map(|path| CommitFile {
                id: format!("{sha}:{path}"),
                letter: 'M',
                path: path.to_string(),
            });
            (sha.to_string(), files.collect())
        })
        .collect()
}

fn file_key(sha: &str, path: &str) -> Key {
    Key::File {
        commit: sha.into(),
        path: path.into(),
    }
}

/// The keys of the rows that can be selected, top to bottom.
fn keys(tree: &Tree) -> Vec<Key> {
    (0..tree.len()).filter_map(|row| tree.key(row)).collect()
}

#[test]
fn with_the_files_shown_each_commit_lists_its_files_below_it_and_a_lane_none() {
    let files = file_lists(&[
        ("c-top", &["a.rs", "b.rs"]),
        ("c-base", &["c.rs"]),
        ("c-wtux", &["d.rs"]),
        ("c-sqlz", &["e.rs"]),
    ]);

    let tree = Tree::new(stacks(), Some(&files));

    assert_eq!(
        keys(&tree),
        [
            Key::Branch("empty".into()),
            Key::Branch("top-feature".into()),
            Key::Commit("c-top".into()),
            file_key("c-top", "a.rs"),
            file_key("c-top", "b.rs"),
            Key::Branch("base-feature".into()),
            Key::Commit("c-base".into()),
            file_key("c-base", "c.rs"),
            Key::Branch("side".into()),
            Key::Commit("c-wtux".into()),
            file_key("c-wtux", "d.rs"),
            Key::Commit("c-sqlz".into()),
            file_key("c-sqlz", "e.rs"),
        ]
    );
}

#[test]
fn each_change_letter_takes_the_theme_color_of_its_change_as_in_the_changes_tree() {
    let theme = Theme {
        status_added: (2, 2, 2),
        status_modified: (3, 3, 3),
        status_typechange: (4, 4, 4),
        status_deleted: (5, 5, 5),
        status_partial: (6, 6, 6),
        ..Theme::default()
    };
    let file = |letter, path: &str| CommitFile {
        id: format!("c-top:{path}"),
        letter,
        path: path.to_string(),
    };
    let list = vec![
        file('A', "a.rs"),
        file('M', "m.rs"),
        file('D', "d.rs"),
        file('R', "r.rs"),
    ];
    let files = FileLists::from([("c-top".to_string(), list)]);
    let tree = Tree::new(stacks(), Some(&files));
    let lines = tree.lines(NOW, &theme);
    let rgb = |(r, g, b)| Some(Color::Rgb(r, g, b));
    let line = |path: &str| &lines[tree.find(&file_key("c-top", path)).unwrap()];

    assert_eq!(fg_of(line("a.rs"), "A"), rgb(theme.status_added));
    assert_eq!(fg_of(line("m.rs"), "M"), rgb(theme.status_modified));
    assert_eq!(fg_of(line("d.rs"), "D"), rgb(theme.status_deleted));
    assert_eq!(fg_of(line("r.rs"), "R"), rgb(theme.status_partial));
}

#[test]
fn a_file_id_takes_the_color_of_a_commit_id() {
    let theme = Theme {
        status_typechange: (4, 4, 4),
        ..Theme::default()
    };
    let files = file_lists(&[("c-top", &["a.rs"])]);
    let tree = Tree::new(stacks(), Some(&files));
    let lines = tree.lines(NOW, &theme);
    let row = tree.find(&file_key("c-top", "a.rs")).unwrap();

    let color = fg_of(&lines[row], "c-top:a.rs");

    assert_eq!(color, Some(Color::Rgb(4, 4, 4)));
}

#[test]
fn a_commit_whose_files_have_not_come_shows_one_loading_row() {
    let files = file_lists(&[("c-top", &["a.rs"])]);
    let tree = Tree::new(stacks(), Some(&files));
    let base = tree.find(&Key::Commit("c-base".into())).unwrap();

    let lines = tree.lines(NOW, &Theme::default());

    assert!(lines[base + 1].to_string().ends_with("Loading…"));
    assert!(!tree.is_selectable(base + 1));
    assert_eq!(lines[base + 2].to_string(), "├╯");
}

#[test]
fn a_commit_lists_twenty_files_then_one_row_for_the_rest() {
    let paths: Vec<String> = (1..=25).map(|n| format!("f{n:02}.rs")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let files = file_lists(&[("c-base", &paths)]);
    let tree = Tree::new(stacks(), Some(&files));
    let base = tree.find(&Key::Commit("c-base".into())).unwrap();

    let lines = tree.lines(NOW, &Theme::default());

    let listed: Vec<Option<Key>> = (base + 1..=base + 21).map(|row| tree.key(row)).collect();
    let mut expected: Vec<Option<Key>> = paths[..20]
        .iter()
        .map(|path| Some(file_key("c-base", path)))
        .collect();
    expected.push(None);
    assert_eq!(listed, expected);
    assert!(lines[base + 21].to_string().ends_with("… 5 more files"));
}

#[test]
fn with_the_files_hidden_a_selected_file_finds_the_row_of_its_commit() {
    let files = file_lists(&[("c-top", &["a.rs", "b.rs"])]);
    let shown = Tree::new(stacks(), Some(&files));
    let selected = shown.key(shown.find(&file_key("c-top", "b.rs")).unwrap());

    let hidden = Tree::new(stacks(), None);

    let commit = hidden.find(&Key::Commit("c-top".into()));
    assert_eq!(hidden.find(&selected.unwrap()), commit);
}

#[test]
fn a_rebuilt_tree_with_the_same_files_keeps_each_row_and_selection() {
    let files = file_lists(&[("c-top", &["a.rs", "b.rs"]), ("c-wtux", &["d.rs"])]);
    let before = Tree::new(stacks(), Some(&files));

    let after = Tree::new(stacks(), Some(&files));

    let theme = Theme::default();
    assert_eq!(after.lines(NOW, &theme), before.lines(NOW, &theme));
    for row in (0..before.len()).filter(|&row| before.is_selectable(row)) {
        let key = before.key(row).unwrap();
        assert_eq!(after.find(&key), Some(row), "{key:?}");
    }
}

#[test]
fn with_the_files_hidden_the_rows_are_those_of_but_status() {
    let tree = Tree::new(stacks(), None);

    let lines: Vec<String> = tree
        .lines(NOW, &Theme::default())
        .iter()
        .map(Line::to_string)
        .collect();

    assert_eq!(
        lines,
        [
            "┊╭┄ em [empty] (no commits)",
            "├╯",
            "┊",
            "┊╭┄ to [top-feature]",
            "┊●   swuu top",
            "┊│",
            "┊├┄ as [base-feature]",
            "┊●   wzuu base",
            "├╯",
            "┊",
            "┊╭┄ si [side]",
            "┊●   wtux unpushed",
            "┊●   sqlz after push",
            "├╯",
            "┊",
        ]
    );
}
