use std::fs;
use std::path::{Path, PathBuf};

use deltoids::git::StageChange;
#[cfg(unix)]
use serde_json::{Value, json};
use tempfile::TempDir;

#[cfg(unix)]
use std::time::{Duration, Instant};

use super::super::test_support::{adopt, but_log, fixture};
#[cfg(unix)]
use super::super::test_support::{stub_but, stub_but_reviewing};
use super::super::{Backend, Base, Columns, DiscardKind, Vcs, Writer};
#[cfg(unix)]
use super::super::{Branch, Checks, PullRequest};
use crate::test_git::TestRepo;

fn commit_all(repo: &TestRepo, message: &str) {
    repo.stage_all();
    repo.commit(message);
}

/// A repository with one commit holding `files`.
fn repo_with(files: &[&str]) -> (TempDir, TestRepo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = TestRepo::init(dir.path());
    for file in files {
        fs::write(dir.path().join(file), format!("{file}\n")).unwrap();
    }
    commit_all(&repo, "initial");
    (dir, repo)
}

/// Move `HEAD` onto a GitButler workspace branch at the current commit,
/// as `but` does once it applies a second branch.
fn enter_workspace(repo: &TestRepo) {
    adopt(repo.dir());
    repo.git(&["branch", "-f", "gitbutler/workspace"]);
    repo.set_head("gitbutler/workspace");
}

/// The repository at `dir` in GitButler mode.
fn gitbutler(dir: &Path) -> Vcs {
    Vcs::discover_at(dir)
        .unwrap()
        .with_backend(Backend::GitButler)
}

fn stage(repo: &TestRepo, path: &str) {
    repo.git(&["add", "--", path]);
}

#[test]
fn a_workspace_shows_one_column_of_changes_against_head() {
    let (dir, repo) = repo_with(&["modified.txt", "renamed.txt"]);
    enter_workspace(&repo);
    fs::write(dir.path().join("modified.txt"), "edit\n").unwrap();
    fs::write(dir.path().join("untracked.txt"), "new\n").unwrap();
    fs::write(dir.path().join("staged-new.txt"), "staged\n").unwrap();
    stage(&repo, "staged-new.txt");
    fs::write(dir.path().join("staged-new.txt"), "staged then edited\n").unwrap();
    fs::write(dir.path().join("gone.txt"), "gone\n").unwrap();
    stage(&repo, "gone.txt");
    fs::remove_file(dir.path().join("gone.txt")).unwrap();
    fs::rename(dir.path().join("renamed.txt"), dir.path().join("moved.txt")).unwrap();
    repo.git(&["add", "--", "renamed.txt", "moved.txt"]);
    fs::write(dir.path().join("intent.txt"), "intent\n").unwrap();
    repo.git(&["add", "-N", "--", "intent.txt"]);

    let working = gitbutler(dir.path()).working_tree().unwrap();

    assert_eq!(working.columns, Columns::Single);
    assert!(working.snapshot.staged_patch.is_empty());
    assert!(working.snapshot.unstaged_patch.is_empty());
    let mut kinds: Vec<_> = working
        .snapshot
        .stages
        .iter()
        .map(|status| (status.path.as_str(), status.staged, status.unstaged))
        .collect();
    kinds.sort_by_key(|(path, _, _)| *path);
    assert_eq!(
        kinds,
        [
            ("gone.txt", None, Some(StageChange::Deleted)),
            ("intent.txt", None, Some(StageChange::Added)),
            ("modified.txt", None, Some(StageChange::Modified)),
            ("moved.txt", None, Some(StageChange::Renamed)),
            ("staged-new.txt", None, Some(StageChange::Added)),
            ("untracked.txt", None, Some(StageChange::Added)),
        ]
    );
}

#[cfg(unix)]
#[test]
fn git_mode_ignores_a_gitbutler_workspace() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = Vcs::discover_at(dir.path())
        .unwrap()
        .with_but(stub_but(stubs.path(), &fixture("but-status.json")).into_os_string());

    let working = vcs.working_tree().unwrap();
    let content = vcs.overview().unwrap();

    assert_eq!(working.columns, Columns::Split);
    assert_eq!(content.others_heading, "branches");
    assert!(but_log(stubs.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn gitbutler_mode_reads_a_repository_gitbutler_never_touched_through_but() {
    let (dir, _repo) = repo_with(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = stubbed(dir.path(), stubs.path(), "but-status.json");

    let working = vcs.working_tree().unwrap();
    let _ = vcs.overview();

    assert_eq!(working.columns, Columns::Single);
    assert_eq!(but_log(stubs.path()), ["status", "branch list"]);
}

#[test]
fn a_plain_repository_keeps_staged_and_unstaged_columns() {
    let (dir, _repo) = repo_with(&["a.txt"]);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let working = Vcs::discover_at(dir.path())
        .unwrap()
        .working_tree()
        .unwrap();
    assert_eq!(working.columns, Columns::Split);
}

#[test]
fn staging_in_a_workspace_leaves_the_index_alone() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let index_before = fs::read(repo.git_dir().join("index")).unwrap();
    let writer = Writer::at(dir.path(), Backend::GitButler);

    let one = writer.toggle_stage(vec![PathBuf::from("a.txt")]).unwrap();
    let all = writer.toggle_stage_all().unwrap();

    assert!(one.contains("no staging"), "{one}");
    assert!(all.contains("no staging"), "{all}");
    assert_eq!(
        fs::read(repo.git_dir().join("index")).unwrap(),
        index_before
    );
}

#[test]
fn a_workspace_offers_one_discard() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let vcs = gitbutler(dir.path());

    let placeholders = Vcs::discard_placeholders(Some(&vcs));
    let pending = Writer::at(dir.path(), Backend::GitButler)
        .discard(vec![PathBuf::from("a.txt")])
        .unwrap();

    assert_eq!(placeholders.len(), 1);
    assert!(!placeholders[0].available);
    let choices = pending.choices();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].kind, DiscardKind::All);
    assert!(choices[0].available);
    assert!(choices[0].description.contains("but undo"));
}

/// The refs `but-status-stacks.json` and `but-branch-list.json` name:
/// four applied branches, a parked local one, and one that only exists
/// on `origin`.
fn workspace_with_branches() -> (TempDir, TestRepo) {
    let (dir, repo) = repo_with(&["a.txt"]);
    for name in ["empty", "top-feature", "base-feature", "side", "parked"] {
        repo.git(&["branch", name]);
    }
    repo.git(&["remote", "add", "origin", "https://example.com/repo.git"]);
    let head = repo.rev("HEAD");
    repo.git(&["update-ref", "refs/remotes/origin/remote-only", &head]);
    enter_workspace(&repo);
    (dir, repo)
}

#[cfg(unix)]
fn stubbed(dir: &Path, stubs: &Path, status: &str) -> Vcs {
    gitbutler(dir).with_but(stub_but(stubs, &fixture(status)).into_os_string())
}

#[cfg(unix)]
#[test]
fn a_workspace_overview_holds_what_but_status_lists() {
    let (dir, _repo) = workspace_with_branches();
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = stubbed(dir.path(), stubs.path(), "but-status-stacks.json");

    let content = vcs.overview().unwrap();

    assert_eq!(content.others_heading, "unapplied");
    let stacks = &content.stacks;
    let names: Vec<Vec<(Option<&str>, &str)>> = stacks
        .iter()
        .map(|stack| {
            stack
                .branches
                .iter()
                .map(|b| (b.id.as_deref(), b.name.as_str()))
                .collect()
        })
        .collect();
    assert_eq!(
        names,
        [
            vec![(Some("em"), "empty")],
            vec![(Some("to"), "top-feature"), (Some("as"), "base-feature")],
            vec![(Some("si"), "side")],
        ]
    );
    let side = &stacks[2].branches[0];
    let commits: Vec<_> = side
        .commits
        .iter()
        .map(|c| (c.id.as_str(), c.commit.summary.as_str()))
        .collect();
    assert_eq!(
        commits,
        [
            ("wtux", "unpushed"),
            ("sqlz", "after push"),
            ("pprv", "more side"),
            ("wlrt", "side work"),
        ]
    );
    assert_eq!(side.commits[1].commit.time, 1_791_990_162);
    assert_eq!(side.summary, "unpushed");
    let empty = &stacks[0].branches[0];
    assert!(empty.commits.is_empty());
    assert_eq!(empty.summary, "initial", "an empty branch reads its tip");
    assert!(stacks.iter().flat_map(|s| &s.branches).all(|b| b.current));
    let others: Vec<_> = content.others.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(others, ["parked"]);
    assert_eq!(vcs.commits(&content.others[0], 10).unwrap().len(), 1);
    assert_eq!(
        content.base,
        Some(Base {
            id: "3917b63b1afceb59f7c748f6bfe40c5c8bceeb93".into(),
            target: Some("origin/main".into()),
            date: "2026-10-14".into(),
            summary: "init".into(),
            behind: 0,
        })
    );
}

#[cfg(unix)]
#[test]
fn the_base_carries_upstream_lag() {
    let (dir, _repo) = workspace_with_branches();
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = stubbed(dir.path(), stubs.path(), "but-status-upstream.json");

    let base = vcs.overview().unwrap().base.unwrap();

    assert_eq!(base.behind, 1);
}

/// Each applied lane's name and pull request, from a stubbed `but status`
/// that answers with `status`.
#[cfg(unix)]
fn lane_prs(status: &Path) -> Vec<(String, Option<PullRequest>)> {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = gitbutler(dir.path()).with_but(stub_but(stubs.path(), status).into_os_string());
    vcs.overview()
        .unwrap()
        .stacks
        .into_iter()
        .flat_map(|stack| stack.branches)
        .map(|branch| (branch.name, branch.pr))
        .collect()
}

#[cfg(unix)]
#[test]
fn a_lane_knows_the_pull_request_the_cache_of_but_holds() {
    let lanes = lane_prs(&fixture("but-status-review.json"));

    assert_eq!(
        lanes,
        [
            ("feat-tui-repo-config".to_string(), None),
            (
                "fix-tui-terminal-query".to_string(),
                Some(PullRequest {
                    number: 31,
                    checks: None,
                    title: None,
                    url: None,
                    body: None,
                })
            ),
        ]
    );
}

/// `but-status-review.json` with the `reviewId` and `ci` of the lane
/// `fix-tui-terminal-query` replaced, written into `dir`.
#[cfg(unix)]
fn review_status(dir: &Path, review_id: Value, ci: Value) -> PathBuf {
    let text = fs::read_to_string(fixture("but-status-review.json")).unwrap();
    let mut status: Value = serde_json::from_str(&text).unwrap();
    let lane = &mut status["stacks"][1]["branches"][0];
    assert_eq!(lane["name"], "fix-tui-terminal-query");
    lane["reviewId"] = review_id;
    lane["ci"] = ci;
    let path = dir.join("status.json");
    fs::write(&path, status.to_string()).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn the_check_titles_give_the_ci_state_of_a_pull_request() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (json!({"passingCheckTitles": ["build"]}), Checks::Passing),
        (
            json!({"pendingCheckTitles": ["lint"], "passingCheckTitles": ["build"]}),
            Checks::Pending,
        ),
        (
            json!({
                "failingCheckTitles": ["test"],
                "pendingCheckTitles": ["lint"],
                "passingCheckTitles": ["build"],
                "conclusion": "unknown"
            }),
            Checks::Failing,
        ),
    ];
    for (ci, expected) in cases {
        let status = review_status(dir.path(), json!("(#31)"), ci.clone());

        let lanes = lane_prs(&status);

        let expected = Some(PullRequest {
            number: 31,
            checks: Some(expected),
            title: None,
            url: None,
            body: None,
        });
        assert_eq!(lanes[1].1, expected, "{ci}");
    }
}

#[cfg(unix)]
#[test]
fn a_malformed_ci_keeps_the_pull_request_without_a_ci_state() {
    let dir = tempfile::tempdir().unwrap();
    for ci in [json!("green"), json!({"failingCheckTitles": "test"})] {
        let status = review_status(dir.path(), json!("(#31)"), ci.clone());

        let lanes = lane_prs(&status);

        let expected = Some(PullRequest {
            number: 31,
            checks: None,
            title: None,
            url: None,
            body: None,
        });
        assert_eq!(lanes[1].1, expected, "{ci}");
    }
}

#[cfg(unix)]
#[test]
fn a_malformed_review_id_gives_no_pull_request_and_keeps_the_lanes() {
    let dir = tempfile::tempdir().unwrap();
    let ci = json!({"passingCheckTitles": ["build"]});
    for review_id in [json!("(#abc)"), json!("#31"), json!("(#)"), json!(31)] {
        let status = review_status(dir.path(), review_id.clone(), ci.clone());

        let lanes = lane_prs(&status);

        assert_eq!(
            lanes,
            [
                ("feat-tui-repo-config".to_string(), None),
                ("fix-tui-terminal-query".to_string(), None),
            ],
            "{review_id}"
        );
    }
}

/// Ask `vcs` for the review of `branch` and poll until it arrives, for
/// at most five seconds.
#[cfg(unix)]
fn read_review(vcs: &mut Vcs, branch: &Branch) {
    vcs.request_review(branch);
    let start = Instant::now();
    while !vcs.poll_reviews() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the review never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Each applied lane's name and pull request in the workspace of
/// `but-status-review.json`, once `branch show --review` answered from
/// `reviews`.
#[cfg(unix)]
fn reviewed_lane_prs(reviews: &[(&str, &Path)]) -> Vec<(String, Option<PullRequest>)> {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let status = fixture("but-status-review.json");
    let but = stub_but_reviewing(stubs.path(), &status, reviews);
    let mut vcs = gitbutler(dir.path()).with_but(but.into_os_string());
    let with_pr = lane(&mut vcs, "fix-tui-terminal-query");
    read_review(&mut vcs, &with_pr);
    vcs.overview()
        .unwrap()
        .stacks
        .into_iter()
        .flat_map(|stack| stack.branches)
        .map(|branch| (branch.name, branch.pr))
        .collect()
}

#[cfg(unix)]
#[test]
fn a_lane_with_a_pull_request_gets_its_title_url_and_body_from_its_review() {
    let review = fixture("but-branch-show-review.json");

    let lanes = reviewed_lane_prs(&[("fix-tui-terminal-query", &review)]);

    assert_eq!(
        lanes,
        [
            ("feat-tui-repo-config".to_string(), None),
            (
                "fix-tui-terminal-query".to_string(),
                Some(PullRequest {
                    number: 31,
                    checks: None,
                    title: Some("Query the terminal color once in the TUI".into()),
                    url: Some("https://github.com/juanibiapina/deltoids/pull/31".into()),
                    body: Some(
                        "**With `mode = \"auto\"`, a second color query sends its reply in as key presses. It can open the \"Discard changes\" dialog at start.**"
                            .into()
                    ),
                })
            ),
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_failed_or_unreadable_review_keeps_the_pull_request_without_a_title() {
    let dir = tempfile::tempdir().unwrap();
    let review = dir.path().join("review.json");
    let cases = [
        (None, None),
        (Some("not json"), None),
        (Some(r#"{"reviews": []}"#), None),
        (
            Some(r#"{"reviews": [{"number": 7, "title": "Other"}]}"#),
            None,
        ),
        (
            Some(r#"{"reviews": [{"number": 31, "url": "https://x/31"}]}"#),
            Some("https://x/31"),
        ),
    ];
    for (json, url) in cases {
        let reviews: Vec<(&str, &Path)> = match json {
            Some(json) => {
                fs::write(&review, json).unwrap();
                vec![("fix-tui-terminal-query", review.as_path())]
            }
            None => Vec::new(),
        };

        let lanes = reviewed_lane_prs(&reviews);

        let expected = Some(PullRequest {
            number: 31,
            checks: None,
            title: None,
            url: url.map(str::to_string),
            body: None,
        });
        assert_eq!(lanes[1].1, expected, "{json:?}");
    }
}

/// The applied lane named `name` in `vcs`'s workspace.
#[cfg(unix)]
fn lane(vcs: &mut Vcs, name: &str) -> Branch {
    vcs.overview()
        .unwrap()
        .stacks
        .into_iter()
        .flat_map(|stack| stack.branches)
        .find(|branch| branch.name == name)
        .unwrap()
}

#[cfg(unix)]
#[test]
fn only_the_lane_asked_for_reads_its_review_once_per_ref_move() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let status = fixture("but-status-review.json");
    let review = fixture("but-branch-show-review.json");
    let reviews = [("fix-tui-terminal-query", review.as_path())];
    let but = stub_but_reviewing(stubs.path(), &status, &reviews);
    let mut vcs = gitbutler(dir.path()).with_but(but.into_os_string());
    let workspace = ["status", "branch list"];
    let show = ["branch show fix-tui-terminal-query --review"];

    let without_pr = lane(&mut vcs, "feat-tui-repo-config");
    assert_eq!(but_log(stubs.path()), workspace);
    vcs.request_review(&without_pr);
    assert_eq!(but_log(stubs.path()), workspace);

    let with_pr = lane(&mut vcs, "fix-tui-terminal-query");
    read_review(&mut vcs, &with_pr);
    vcs.request_review(&with_pr);
    assert!(!vcs.poll_reviews());
    assert_eq!(but_log(stubs.path()), [&workspace[..], &show].concat());

    repo.git(&["branch", "new-branch"]);
    let with_pr = lane(&mut vcs, "fix-tui-terminal-query");
    let title = with_pr.pr.as_ref().and_then(|pr| pr.title.as_deref());
    assert_eq!(title, Some("Query the terminal color once in the TUI"));
    read_review(&mut vcs, &with_pr);
    assert_eq!(
        but_log(stubs.path()),
        [&workspace[..], &show, &workspace, &show].concat()
    );
}

#[cfg(unix)]
#[test]
fn a_failed_review_is_not_read_again_until_a_ref_moves() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let status = fixture("but-status-review.json");
    let but = stub_but_reviewing(stubs.path(), &status, &[]);
    let mut vcs = gitbutler(dir.path()).with_but(but.into_os_string());

    let with_pr = lane(&mut vcs, "fix-tui-terminal-query");
    read_review(&mut vcs, &with_pr);
    vcs.request_review(&with_pr);
    assert!(!vcs.poll_reviews());

    let shows = but_log(stubs.path())
        .into_iter()
        .filter(|line| line.starts_with("branch show"))
        .count();
    assert_eq!(shows, 1);
}

#[cfg(unix)]
#[test]
fn the_workspace_runs_but_again_only_after_a_ref_moves() {
    let (dir, repo) = workspace_with_branches();
    let stubs = tempfile::tempdir().unwrap();
    let mut vcs = stubbed(dir.path(), stubs.path(), "but-status-stacks.json");

    let _ = vcs.overview();
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let _ = vcs.overview();
    assert_eq!(but_log(stubs.path()), ["status", "branch list"]);

    repo.git(&["branch", "new-branch"]);
    let _ = vcs.overview();
    assert_eq!(
        but_log(stubs.path()),
        ["status", "branch list", "status", "branch list"]
    );
}

#[cfg(unix)]
#[test]
fn each_committed_file_takes_the_letter_of_its_change_as_but_status_f_draws_it() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let change = |id: &str, kind: &str, path: &str| json!({"cliId": id, "filePath": path, "changeType": kind});
    let commit = json!({"cliId": "c1", "commitId": "c0ffee", "changes": [
        change("c1:aa", "added", "new.txt"),
        change("c1:bb", "modified", "edit.txt"),
        change("c1:cc", "removed", "gone.txt"),
        change("c1:dd", "renamed", "moved.txt"),
    ]});
    let lane = json!({"cliId": "la", "name": "lane", "commits": [commit]});
    let status = stubs.path().join("status.json");
    let json = json!({"stacks": [{"branches": [lane]}]});
    fs::write(&status, json.to_string()).unwrap();
    let vcs = gitbutler(dir.path()).with_but(stub_but(stubs.path(), &status).into_os_string());

    let lists = vcs.file_lists_reader().unwrap()().unwrap();

    let files: Vec<String> = lists["c0ffee"]
        .iter()
        .map(|file| format!("{} {} {}", file.id, file.letter, file.path))
        .collect();
    assert_eq!(
        files,
        [
            "c1:aa A new.txt",
            "c1:bb M edit.txt",
            "c1:cc D gone.txt",
            "c1:dd R moved.txt",
        ]
    );
}

#[test]
fn a_workspace_without_but_reports_it_in_place_of_branches() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let mut vcs = gitbutler(dir.path());
    vcs.but = "/nonexistent/but".into();

    let error = vcs.overview().unwrap_err();

    assert!(error.contains("not found"), "{error}");
}

#[test]
fn a_plain_repository_lists_local_branches() {
    let (dir, repo) = repo_with(&["a.txt"]);
    repo.git(&["branch", "other"]);
    let mut vcs = Vcs::discover_at(dir.path()).unwrap();
    vcs.but = "/nonexistent/but".into();

    let content = vcs.overview().unwrap();

    assert_eq!(content.others_heading, "branches");
    assert!(content.stacks.is_empty(), "no base, so no stack");
    assert_eq!(content.base, None);
    assert_eq!(content.others.len(), 2);
    assert!(content.others[0].current);
    assert_eq!(vcs.commits(&content.others[1], 10).unwrap().len(), 1);
}

#[test]
fn a_plain_repository_stacks_the_checked_out_branch_on_its_base() {
    let (dir, repo) = repo_with(&["a.txt"]);
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    let main = repo.git(&["branch", "--show-current"]).trim().to_string();
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    repo.git(&["checkout", "-q", "-b", "feature"]);
    fs::write(dir.path().join("f.txt"), "f\n").unwrap();
    repo.git(&["add", "f.txt"]);
    repo.git(&["commit", "-q", "-m", "feature work"]);
    let mut vcs = Vcs::discover_at(dir.path()).unwrap();

    let content = vcs.overview().unwrap();

    let [stack] = content.stacks.as_slice() else {
        panic!("one stack: {:?}", content.stacks);
    };
    let [feature] = stack.branches.as_slice() else {
        panic!("one branch");
    };
    assert_eq!(feature.name, "feature");
    let commits: Vec<_> = feature
        .commits
        .iter()
        .map(|c| c.commit.summary.as_str())
        .collect();
    assert_eq!(commits, ["feature work"]);
    assert_eq!(feature.commits[0].id.len(), 7);
    let base_row = content.base.unwrap();
    assert_eq!(base_row.id, base);
    assert_eq!(base_row.target.as_deref(), Some("origin/main"));
    let others: Vec<_> = content.others.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(others, [main.as_str()]);
}

/// The files `but-status.json` lists: `a.txt` modified, `new.txt`
/// added, and `ren.txt` renamed to `ren2.txt`.
#[cfg(unix)]
fn workspace_with_uncommitted_changes() -> TempDir {
    let (dir, repo) = repo_with(&["a.txt", "ren.txt", "kept.txt"]);
    enter_workspace(&repo);
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    fs::rename(dir.path().join("ren.txt"), dir.path().join("ren2.txt")).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn discard_in_a_workspace_runs_but_discard_with_the_selections_ids() {
    let dir = workspace_with_uncommitted_changes();
    let stubs = tempfile::tempdir().unwrap();
    let writer = Writer {
        workdir: dir.path().to_path_buf(),
        but: stub_but(stubs.path(), &fixture("but-status.json")).into_os_string(),
        backend: Backend::GitButler,
    };
    let targets = ["a.txt", "ren.txt", "ren2.txt"].map(PathBuf::from).to_vec();
    let pending = writer.discard(targets).unwrap();

    let message = writer.complete_discard(pending, DiscardKind::All).unwrap();

    assert!(message.contains("but undo"), "{message}");
    assert_eq!(but_log(stubs.path()), ["status", "discard nkns svvx"]);
}

#[cfg(unix)]
#[test]
fn discard_in_a_workspace_refuses_a_file_gitbutler_does_not_list() {
    let dir = workspace_with_uncommitted_changes();
    fs::write(dir.path().join("kept.txt"), "edit\n").unwrap();
    let stubs = tempfile::tempdir().unwrap();
    let writer = Writer {
        workdir: dir.path().to_path_buf(),
        but: stub_but(stubs.path(), &fixture("but-status.json")).into_os_string(),
        backend: Backend::GitButler,
    };
    let targets = ["a.txt", "kept.txt"].map(PathBuf::from).to_vec();
    let pending = writer.discard(targets).unwrap();

    let error = writer
        .complete_discard(pending, DiscardKind::All)
        .unwrap_err();

    assert!(error.contains("kept.txt"), "{error}");
    assert_eq!(but_log(stubs.path()), ["status"]);
}

#[cfg(unix)]
#[test]
fn a_move_that_fails_with_no_message_says_that_but_failed() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let writer = Writer {
        workdir: dir.path().to_path_buf(),
        but: stub_but(stubs.path(), &fixture("but-status.json")).into_os_string(),
        backend: Backend::GitButler,
    };
    super::super::test_support::stub_land(stubs.path(), None);
    fs::write(stubs.path().join("move-error"), "").unwrap();
    let commit = "6a4d31d41c8275d8ad225afa0b889910e1526e8f";

    let error = writer.move_commit(commit, "top-feature").unwrap_err();

    assert_eq!(error, "but failed");
}

#[cfg(unix)]
#[test]
fn a_lane_removal_reads_but_status_and_then_runs_on_the_lane_by_its_name() {
    let (dir, repo) = repo_with(&["a.txt"]);
    enter_workspace(&repo);
    let stubs = tempfile::tempdir().unwrap();
    let writer = Writer {
        workdir: dir.path().to_path_buf(),
        but: stub_but(stubs.path(), &fixture("but-status.json")).into_os_string(),
        backend: Backend::GitButler,
    };
    let tip = "6a4d31d41c8275d8ad225afa0b889910e1526e8f";

    let warning = writer
        .remove_lane(super::super::Removal::Unapply, "side", Some(tip))
        .unwrap();

    assert_eq!(warning, None);
    assert_eq!(but_log(stubs.path()), ["status", "unapply side"]);
}
