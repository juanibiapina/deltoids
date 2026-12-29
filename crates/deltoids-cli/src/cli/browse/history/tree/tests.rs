use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::{Paragraph, Widget};

use super::*;
use crate::cli::browse::vcs::CommitFile;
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
        change_id: "change".into(),
        files: Vec::new(),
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
    let tree = Tree::new(content(), &HashSet::new());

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
    let tree = Tree::new(content, &HashSet::new());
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

    let lines = Tree::new(content, &HashSet::new()).lines(NOW, &Theme::default());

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
        let lines = Tree::new(content_with(pr), &HashSet::new()).lines(NOW, &theme);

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
    let lines =
        Tree::new(content_with(titled("Fix it")), &HashSet::new()).lines(NOW, &Theme::default());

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
    let lines =
        Tree::new(content_with(titled("Fix it")), &HashSet::new()).lines(NOW, &Theme::default());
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
    let lines = Tree::new(content(), &HashSet::new()).lines(NOW, &theme);
    let rgb = |(r, g, b)| Some(Color::Rgb(r, g, b));

    assert_eq!(fg_of(&lines[0], "to"), rgb(theme.separator));
    assert_eq!(fg_of(&lines[0], "top-feature"), rgb(theme.status_added));
    assert_eq!(fg_of(&lines[1], "swuu"), rgb(theme.status_typechange));
}

/// The rows below the commit of [`content`] when it changes `paths`.
fn rows_of_files(paths: &[String]) -> Vec<String> {
    let mut content = content();
    content.stacks[0].branches[0].commits[0].files = paths
        .iter()
        .map(|path| CommitFile {
            status: FileStatus::Modified,
            path: path.clone(),
        })
        .collect();
    let mut tree = Tree::new(content, &HashSet::from(["change".to_string()]));
    tree.icons = IconMode::Off;
    let lines = tree.lines(NOW, &Theme::default());
    let rows = lines.iter().map(Line::to_string).skip(2);
    rows.take_while(|row| row != "├╯").collect()
}

#[test]
fn a_commit_draws_its_files_as_a_tree() {
    let paths = ["src/cli/a.rs", "src/cli/b.rs", "README.md"].map(String::from);

    assert_eq!(
        rows_of_files(&paths),
        [
            "┊│   M README.md",
            "┊│   src/cli/",
            "┊│     M a.rs",
            "┊│     M b.rs",
        ]
    );
}

#[test]
fn a_commit_lists_twenty_files_then_counts_the_rest() {
    let paths: Vec<String> = (10..33).map(|n| format!("{n}.rs")).collect();

    let rows = rows_of_files(&paths);

    assert_eq!(rows[19..], ["┊│   M 29.rs", "┊│   … 3 more files"]);
}
