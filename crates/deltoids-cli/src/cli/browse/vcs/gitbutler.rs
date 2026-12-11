//! The GitButler adapter. Reads the workspace through `deltoids::git`
//! like the git adapter, and asks the `but` CLI (its `--json` output) for everything
//! GitButler owns: the workspace `but status` shows, which branches
//! exist outside it, and the IDs its writes take.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use deltoids::git::{self, FileStageStatus, StageChange, WorkingTreeSnapshot};
use serde::Deserialize;

use super::{
    Base, Branch, Checks, CommitFile, FileLists, OverviewContent, PullRequest, Stack, StatusCommit,
};

/// The `but` executable `Vcs` runs, looked up on `PATH`.
pub(super) const BUT: &str = "but";

/// The working tree as GitButler shows it: one column of uncommitted
/// changes against `HEAD`, each file's change taken against `HEAD` too.
pub(super) fn uncommitted(snapshot: WorkingTreeSnapshot) -> WorkingTreeSnapshot {
    let stages = snapshot
        .stages
        .into_iter()
        .map(|status| FileStageStatus {
            unstaged: Some(net_change(status.staged, status.unstaged)),
            staged: None,
            ..status
        })
        .collect();
    WorkingTreeSnapshot {
        patch: snapshot.patch,
        staged_patch: String::new(),
        unstaged_patch: String::new(),
        stages,
        unreadable: snapshot.unreadable,
    }
}

/// A file's change from `HEAD` to the worktree, from its two git status
/// columns. A file `HEAD` lacks is added, unless the worktree lacks it
/// too: GitButler lists that leftover index entry as removed.
fn net_change(staged: Option<StageChange>, unstaged: Option<StageChange>) -> StageChange {
    use StageChange::{Added, Deleted, Modified, Renamed, TypeChanged, Untracked};
    let new_file = staged == Some(Added) || matches!(unstaged, Some(Untracked | Added));
    let either = |change| staged == Some(change) || unstaged == Some(change);
    match (staged, unstaged) {
        (Some(Deleted), Some(Untracked | Added)) => Modified,
        _ if new_file && unstaged == Some(Deleted) => Deleted,
        _ if new_file => Added,
        _ if either(Renamed) => Renamed,
        _ if either(Deleted) => Deleted,
        _ if either(TypeChanged) => TypeChanged,
        _ => Modified,
    }
}

#[derive(Deserialize)]
struct BranchList {
    #[serde(default)]
    branches: Vec<ListedBranch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedBranch {
    name: String,
    /// Whether a local branch exists; `false` for one only on a remote.
    #[serde(default = "local")]
    has_local: bool,
    /// Milliseconds since the epoch.
    #[serde(default)]
    last_commit_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    #[serde(default)]
    uncommitted_changes: Vec<UncommittedChange>,
    #[serde(default)]
    stacks: Vec<StatusStack>,
    #[serde(default)]
    merge_base: Option<StatusCommitJson>,
    #[serde(default)]
    upstream_state: Option<UpstreamState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UncommittedChange {
    cli_id: String,
    file_path: String,
}

#[derive(Deserialize)]
struct StatusStack {
    #[serde(default)]
    branches: Vec<StatusBranch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusBranch {
    cli_id: String,
    name: String,
    #[serde(default)]
    commits: Vec<StatusCommitJson>,
    /// The pull request as `but` shows it: `(#31)`. This and `ci` take
    /// any JSON value. Another shape of `reviewId` loses the pull request,
    /// and another shape of `ci` loses only the CI state.
    #[serde(default)]
    review_id: serde_json::Value,
    /// A [`Ci`] when the branch has a pull request.
    #[serde(default)]
    ci: serde_json::Value,
}

/// The CI checks of a pull request, by title.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ci {
    #[serde(default)]
    pending_check_titles: Vec<String>,
    #[serde(default)]
    passing_check_titles: Vec<String>,
    #[serde(default)]
    failing_check_titles: Vec<String>,
}

impl Ci {
    /// A failing check outweighs a pending one, and a pending check a
    /// passing one. `None` when no check reports.
    fn checks(&self) -> Option<Checks> {
        if !self.failing_check_titles.is_empty() {
            Some(Checks::Failing)
        } else if !self.pending_check_titles.is_empty() {
            Some(Checks::Pending)
        } else if !self.passing_check_titles.is_empty() {
            Some(Checks::Passing)
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusCommitJson {
    #[serde(default)]
    cli_id: String,
    commit_id: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    author_name: String,
    #[serde(default)]
    author_email: String,
    /// The files of the commit, which only `but status -f` lists. Plain
    /// `but status` gives `null`.
    #[serde(default)]
    changes: Option<Vec<CommittedChange>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommittedChange {
    cli_id: String,
    file_path: String,
    change_type: String,
}

impl CommittedChange {
    fn file(self) -> CommitFile {
        let letter = match self.change_type.as_str() {
            "added" => 'A',
            "removed" => 'D',
            "renamed" => 'R',
            _ => 'M',
        };
        CommitFile {
            id: self.cli_id,
            letter,
            path: self.file_path,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpstreamState {
    #[serde(default)]
    behind: usize,
}

/// The workspace's branches as `but status` shows them: the applied
/// stacks with each branch's own commits, and the common base. `others`
/// is left empty.
pub(super) fn status(program: &OsStr, repo: &git::Repo) -> Result<OverviewContent, String> {
    let workdir = repo.workdir().ok_or("GitButler needs a working tree")?;
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    let stacks = status
        .stacks
        .into_iter()
        .map(|stack| Stack {
            branches: stack
                .branches
                .into_iter()
                .map(|branch| stacked(repo, branch))
                .collect(),
        })
        .collect();
    let behind = status.upstream_state.map_or(0, |state| state.behind);
    let base = status.merge_base.map(|commit| Base {
        id: commit.commit_id.clone(),
        target: None,
        date: commit.created_at.get(..10).unwrap_or_default().to_string(),
        summary: first_line(&commit.message),
        behind,
    });
    Ok(OverviewContent {
        stacks,
        base,
        others: Vec::new(),
        others_heading: "unapplied",
    })
}

/// The files of each commit in the workspace, by its git ID, as one
/// `but status -f` lists them.
pub(super) fn commit_files(program: &OsStr, workdir: &Path) -> Result<FileLists, String> {
    let status: Status = parse(&run(program, workdir, &["status", "-f"])?)?;
    Ok(status
        .stacks
        .into_iter()
        .flat_map(|stack| stack.branches)
        .flat_map(|branch| branch.commits)
        .map(|commit| {
            let files = commit.changes.into_iter().flatten();
            let files = files.map(CommittedChange::file);
            (commit.commit_id, files.collect())
        })
        .collect())
}

/// GitButler's local branches outside the workspace, in the order `but`
/// lists them. Branches that exist only on a remote are left out.
pub(super) fn unapplied(program: &OsStr, repo: &git::Repo) -> Result<Vec<Branch>, String> {
    let workdir = repo.workdir().ok_or("GitButler needs a working tree")?;
    let list: BranchList = parse(&run(program, workdir, &["branch", "list"])?)?;
    Ok(list
        .branches
        .into_iter()
        .filter(|branch| branch.has_local)
        .map(|branch| {
            let time = branch.last_commit_at.map(|ms| ms / 1000);
            row(repo, branch.name, time, false)
        })
        .collect())
}

/// An applied branch with the commits `but status` lists for it.
fn stacked(repo: &git::Repo, branch: StatusBranch) -> Branch {
    let checks = serde_json::from_value::<Ci>(branch.ci)
        .ok()
        .and_then(|ci| ci.checks());
    let pr = branch
        .review_id
        .as_str()
        .and_then(pr_number)
        .map(|number| PullRequest {
            number,
            checks,
            title: None,
            url: None,
            body: None,
        });
    let commits: Vec<StatusCommit> = branch.commits.into_iter().map(commit).collect();
    let mut row = match commits.first() {
        Some(tip) => Branch {
            id: None,
            rev: format!("refs/heads/{}", branch.name),
            name: branch.name,
            current: true,
            summary: tip.commit.summary.clone(),
            time: tip.commit.time,
            commits: Vec::new(),
            truncated: false,
            pr: None,
            base: None,
        },
        None => row(repo, branch.name, None, true),
    };
    row.id = Some(branch.cli_id);
    row.commits = commits;
    row.pr = pr;
    row
}

/// The number of the pull request a `reviewId` such as `(#31)` names.
fn pr_number(review_id: &str) -> Option<u64> {
    let digits = review_id.strip_prefix("(#")?.strip_suffix(')')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

#[derive(Deserialize)]
struct BranchShow {
    #[serde(default)]
    reviews: Vec<Review>,
}

/// A pull request as `but branch show --review` gives it.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Review {
    pub(super) number: u64,
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) url: Option<String>,
    #[serde(default)]
    pub(super) body: Option<String>,
}

/// The pull request of `lane`, from `but branch show <lane> --review`.
/// `None` when the read fails or names no pull request.
pub(super) fn review(program: &OsStr, workdir: &Path, lane: &str) -> Option<Review> {
    let json = run(program, workdir, &["branch", "show", lane, "--review"]).ok()?;
    let shown: BranchShow = parse(&json).ok()?;
    shown.reviews.into_iter().next()
}

fn commit(json: StatusCommitJson) -> StatusCommit {
    StatusCommit {
        id: json.cli_id,
        commit: git::Commit {
            short_id: short_id(&json.commit_id),
            id: json.commit_id,
            summary: first_line(&json.message),
            time: parse_time(&json.created_at).unwrap_or(0),
            message: json.message,
            author: json.author_name,
            email: json.author_email,
        },
    }
}

fn row(repo: &git::Repo, name: String, time: Option<i64>, current: bool) -> Branch {
    let rev = format!("refs/heads/{name}");
    let tip = repo
        .commits(&rev, 1)
        .ok()
        .and_then(|commits| commits.into_iter().next());
    Branch {
        id: None,
        summary: tip.as_ref().map(|c| c.summary.clone()).unwrap_or_default(),
        time: time.or(tip.map(|c| c.time)).unwrap_or(0),
        name,
        current,
        commits: Vec::new(),
        truncated: false,
        pr: None,
        rev,
        base: None,
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(7).collect()
}

fn first_line(message: &str) -> String {
    message
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_string()
}

/// Seconds since the epoch of a timestamp `but` writes:
/// `2026-10-13T14:28:17+00:00`, with optional fractional seconds, a `Z`
/// zone, or the `2026-10-13 14:28:17 +0200` form.
fn parse_time(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let zone = text
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit())
        .trim();
    let offset = match zone {
        "" | "Z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
            let hours = digits.get(..2)?.parse::<i64>().ok()?;
            let minutes = digits.get(2..4).unwrap_or("0").parse::<i64>().ok()?;
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Days from 1970-01-01 to a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Discard every change in `changes` (each one's paths, rename sources
/// included) with one `but discard`, so `but undo` reverts it at once.
/// Fails without writing when GitButler does not list one of them.
pub(super) fn discard(
    program: &OsStr,
    workdir: &Path,
    changes: &[Vec<PathBuf>],
) -> Result<(), String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    let mut ids = BTreeSet::new();
    for paths in changes {
        let id = status
            .uncommitted_changes
            .iter()
            .find(|change| {
                paths
                    .iter()
                    .any(|path| Path::new(&change.file_path) == path)
            })
            .ok_or_else(|| {
                let shown = paths
                    .last()
                    .map_or(String::new(), |p| p.display().to_string());
                format!("GitButler does not list {shown} as uncommitted")
            })?;
        ids.insert(id.cli_id.as_str());
    }
    if ids.is_empty() {
        return Ok(());
    }
    let args: Vec<&str> = std::iter::once("discard").chain(ids).collect();
    run(program, workdir, &args).map(drop)
}

fn local() -> bool {
    true
}

fn parse<T: for<'de> Deserialize<'de>>(json: &str) -> Result<T, String> {
    serde_json::from_str(json).map_err(|e| format!("Unexpected output from but: {e}"))
}

/// Replace `commit`'s message with `message`, read by `but` from stdin.
/// `-F -` over `-m`, which clap may reject when the message starts
/// with `-`.
pub(super) fn reword(
    program: &OsStr,
    workdir: &Path,
    commit: &str,
    message: &str,
) -> Result<(), String> {
    run_with_input(
        program,
        workdir,
        &["reword", commit, "-F", "-"],
        Some(message),
    )
    .map(drop)
}

/// Rename the lane `branch` to `name`, read by `but` from stdin, as
/// [`reword`] does for a message. A failure gives the whole message of
/// `but`.
pub(super) fn rename(
    program: &OsStr,
    workdir: &Path,
    branch: &str,
    name: &str,
) -> Result<(), String> {
    let args = ["reword", branch, "-F", "-"];
    run_telling_all(program, workdir, &args, Some(name)).map(drop)
}

/// The arguments of the `but merge` that lands `branch` on the target,
/// with the lanes under it when `whole_stack`. `--yes` because the user
/// confirmed it: without a terminal, `but` refuses a land that pushes.
pub(super) fn merge_args(branch: &str, whole_stack: bool) -> Vec<&str> {
    let mut args = vec!["merge", branch, "--yes"];
    if whole_stack {
        args.push("--whole-stack");
    }
    args
}

/// The arguments of the `but move` that puts `commit` on top of `lane`.
pub(super) fn move_args<'a>(commit: &'a str, lane: &'a str) -> Vec<&'a str> {
    vec!["move", commit, "-b", lane]
}

/// The arguments of the `but move` that stacks the lane `branch` above
/// the lane `base`, or with no `base` takes it out of its stack.
pub(super) fn move_lane_args<'a>(branch: &'a str, base: Option<&'a str>) -> Vec<&'a str> {
    match base {
        Some(base) => vec!["move", branch, "--above", base],
        None => vec!["move", branch, "--unstack"],
    }
}

/// The arguments of the `but` command that does `removal` to `target`,
/// a lane name or a full commit id. Never without a target: a bare
/// `but discard` discards every uncommitted change.
pub(super) fn removal_args(removal: super::Removal, target: &str) -> Vec<&str> {
    let verb = match removal {
        super::Removal::Discard => "discard",
        super::Removal::Unapply => "unapply",
        super::Removal::Uncommit => "uncommit",
    };
    vec![verb, target]
}

/// Move `commit` (a full commit id) to the top of `lane` with
/// [`move_args`], once `but status` lists both. Else it runs nothing,
/// because `but` would make a new lane for a `lane` that is gone.
pub(super) fn move_commit(
    program: &OsStr,
    workdir: &Path,
    commit: &str,
    lane: &str,
) -> Result<(), String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    listed_commit(&status, commit)?;
    listed_lane(&status, lane)?;
    run_telling_all(program, workdir, &move_args(commit, lane), None).map(drop)
}

/// Move the lane `branch` with [`move_lane_args`], once `but status`
/// shows that its newest commit is still `tip`, or that it still has no
/// commit. Else it runs nothing. `but` refuses what it cannot do, and
/// its whole message is the error. A move that leaves a conflict still
/// succeeds, and gives the `warning:` lines of `but`.
pub(super) fn move_lane(
    program: &OsStr,
    workdir: &Path,
    branch: &str,
    tip: Option<&str>,
    base: Option<&str>,
) -> Result<Option<String>, String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    unchanged_lane(&status, branch, tip, 'm')?;
    run_with_warnings(program, workdir, &move_lane_args(branch, base))
}

/// Do `removal` to the lane `branch` with [`removal_args`], once
/// `but status` shows that its newest commit is still `tip`, or that it
/// still has no commit. Else it runs nothing. A removal that ran gives
/// the `warning:` lines of `but`.
pub(super) fn remove_lane(
    program: &OsStr,
    workdir: &Path,
    removal: super::Removal,
    branch: &str,
    tip: Option<&str>,
) -> Result<Option<String>, String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    unchanged_lane(&status, branch, tip, 'd')?;
    run_with_warnings(program, workdir, &removal_args(removal, branch))
}

/// Do `removal` to `commit` (a full commit id) with [`removal_args`],
/// once `but status` shows the commit in a lane. Else it runs nothing.
/// A removal that ran gives the `warning:` lines of `but`, such as a
/// conflict it left.
pub(super) fn remove_commit(
    program: &OsStr,
    workdir: &Path,
    removal: super::Removal,
    commit: &str,
) -> Result<Option<String>, String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    listed_commit(&status, commit)?;
    run_with_warnings(program, workdir, &removal_args(removal, commit))
}

/// Check that `status` lists the lane `branch` with `tip` as its newest
/// commit, or with no commit when `tip` is `None`. Else the error says
/// that nothing ran, and to press `key` again for a lane that changed.
fn unchanged_lane(
    status: &Status,
    branch: &str,
    tip: Option<&str>,
    key: char,
) -> Result<(), String> {
    let lane = listed_lane(status, branch)?;
    if lane.commits.first().map(|commit| commit.commit_id.as_str()) != tip {
        return Err(format!(
            "The lane {branch} changed since the popup opened. Nothing ran. Press {key} again."
        ));
    }
    Ok(())
}

/// The lane `branch` as `status` lists it. Else the error says that
/// nothing ran.
fn listed_lane<'a>(status: &'a Status, branch: &str) -> Result<&'a StatusBranch, String> {
    status
        .stacks
        .iter()
        .flat_map(|stack| &stack.branches)
        .find(|lane| lane.name == branch)
        .ok_or_else(|| format!("but status no longer lists the lane {branch}. Nothing ran."))
}

/// Check that `status` lists `commit`, a full commit id, in a lane.
/// Else the error says that nothing ran.
fn listed_commit(status: &Status, commit: &str) -> Result<(), String> {
    let listed = status
        .stacks
        .iter()
        .flat_map(|stack| &stack.branches)
        .flat_map(|lane| &lane.commits)
        .any(|listed| listed.commit_id == commit);
    if !listed {
        let short = short_id(commit);
        return Err(format!(
            "but status no longer lists the commit {short}. Nothing ran."
        ));
    }
    Ok(())
}

/// Run `but -C <workdir> --json <args>`. A failed exit gives the whole
/// message of `but`, as [`whole_failure`] reads it, and a failed start
/// gives the error of [`spawn`]. A success gives the `warning:` lines
/// of stderr, as [`warnings`] reads them.
fn run_with_warnings(
    program: &OsStr,
    workdir: &Path,
    args: &[&str],
) -> Result<Option<String>, String> {
    let output = spawn(program, workdir, args, None)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(whole_failure(
            &String::from_utf8_lossy(&output.stdout),
            &stderr,
        ));
    }
    Ok(warnings(&stderr))
}

/// The `warning:` lines of `stderr`, one line each, or `None` when it
/// has none.
fn warnings(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("warning:"))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Land `branch` on the target with [`merge_args`], once `but status`
/// shows that its newest commit is still `tip`, or that it still has no
/// commit. Else it runs nothing. `but` refuses what cannot land, and its
/// whole message is the error.
pub(super) fn land(
    program: &OsStr,
    workdir: &Path,
    branch: &str,
    tip: Option<&str>,
    whole_stack: bool,
) -> Result<(), String> {
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    unchanged_lane(&status, branch, tip, 'm')?;
    run_telling_all(program, workdir, &merge_args(branch, whole_stack), None).map(drop)
}

/// The target branch from `but config target`, and the URL of its
/// remote. A target with no remote lands locally.
pub(super) fn target(program: &OsStr, workdir: &Path) -> Result<super::LandTarget, String> {
    #[derive(Deserialize)]
    struct Target {
        branch: String,
        #[serde(default)]
        remote_url: Option<String>,
    }
    let target: Target = parse(&run(program, workdir, &["config", "target"])?)?;
    Ok(super::LandTarget {
        branch: target.branch,
        remote: target.remote_url,
    })
}

/// The remote that `but push` pushes the lanes to, from
/// `but config push-remote`.
pub(super) fn push_remote(program: &OsStr, workdir: &Path) -> Result<String, String> {
    #[derive(Deserialize)]
    struct PushRemote {
        push_remote: String,
    }
    let remote: PushRemote = parse(&run(program, workdir, &["config", "push-remote"])?)?;
    Ok(remote.push_remote)
}

/// Whether `but status` reports the lane `branch` as pushed, and its
/// pull request, with the push remote.
pub(super) fn lane_push(
    program: &OsStr,
    workdir: &Path,
    branch: &str,
) -> Result<super::LanePush, String> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default)]
        stacks: Vec<Stack>,
    }
    #[derive(Deserialize)]
    struct Stack {
        #[serde(default)]
        branches: Vec<Lane>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Lane {
        name: String,
        #[serde(default)]
        branch_status: String,
        /// Such as `(#31)`. Any JSON value, so another shape loses only
        /// the pull request.
        #[serde(default)]
        review_id: serde_json::Value,
    }
    let status: Status = parse(&run(program, workdir, &["status"])?)?;
    let lane = status
        .stacks
        .into_iter()
        .flat_map(|stack| stack.branches)
        .find(|lane| lane.name == branch)
        .ok_or_else(|| format!("but status does not list {branch}"))?;
    Ok(super::LanePush {
        remote: push_remote(program, workdir)?,
        pushed: lane.branch_status != "completelyUnpushed",
        pr: lane
            .review_id
            .as_str()
            .map(|id| id.trim_matches(['(', ')']).to_string()),
    })
}

/// Run `but -C <workdir> --json <args>` and return its stdout.
fn run(program: &OsStr, workdir: &Path, args: &[&str]) -> Result<String, String> {
    run_with_input(program, workdir, args, None)
}

/// [`run`], with `input` on stdin when given.
fn run_with_input(
    program: &OsStr,
    workdir: &Path,
    args: &[&str],
    input: Option<&str>,
) -> Result<String, String> {
    let output = spawn(program, workdir, args, input)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    Err(failure(&stdout, &String::from_utf8_lossy(&output.stderr)))
}

/// [`run_with_input`], but a failure gives the whole message of `but`,
/// as [`whole_failure`] reads it.
fn run_telling_all(
    program: &OsStr,
    workdir: &Path,
    args: &[&str],
    input: Option<&str>,
) -> Result<String, String> {
    let output = spawn(program, workdir, args, input)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    Err(whole_failure(
        &stdout,
        &String::from_utf8_lossy(&output.stderr),
    ))
}

/// The whole message of a failed `but` run: each non-empty line of
/// stderr, one line each. `but` writes the error, a hint and details on
/// lines of their own. With nothing on stderr, [`failure`] gives it.
fn whole_failure(stdout: &str, stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return failure(stdout, stderr);
    }
    lines.join("\n")
}

/// Run `but -C <workdir> --json <args>` to its end, with `input` on
/// stdin when given. It fails when `but` cannot start, when the write to
/// stdin fails, or when the wait for its output fails. A failed exit
/// status is not an error here.
fn spawn(
    program: &OsStr,
    workdir: &Path,
    args: &[&str],
    input: Option<&str>,
) -> Result<std::process::Output, String> {
    let mut command = Command::new(program);
    command.arg("-C").arg(workdir).arg("--json").args(args);
    super::output_with_input(&mut command, input).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "GitButler CLI (but) not found".to_string(),
        _ => format!("Could not run but: {e}"),
    })
}

/// The message of a failed `but` run: its JSON error, or else the first
/// line of stderr.
fn failure(stdout: &str, stderr: &str) -> String {
    #[derive(Deserialize)]
    struct Failure {
        message: String,
    }
    if let Ok(failure) = serde_json::from_str::<Failure>(stdout) {
        return failure.message;
    }
    super::first_line(stderr.as_bytes()).map_or_else(
        || "but failed".to_string(),
        |line| line.trim_start_matches("Error: ").to_string(),
    )
}

#[cfg(test)]
mod tests;
