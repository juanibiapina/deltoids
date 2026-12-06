//! Version control for the TUI: the one place that knows a repository
//! can be a plain git repository or a GitButler workspace.
//!
//! [`Vcs`] answers every question the panels ask (the working tree's
//! changes, the branch list, a branch's commits) and hands out a
//! [`Writer`] for stage and discard. The TUI picks the [`Backend`] once,
//! at start, from the repository at the working directory: from
//! `deltoids.tui.vcs` in the local git config of that repository (global
//! and system git config do not count), else from `vcs` under `[tui]` in
//! `config.toml`.
//!
//! - Git: staged and unstaged columns, local branches, and writes through
//!   the index and the git CLI ([`git_writes`]).
//! - GitButler: one column of uncommitted changes, the workspace's
//!   branches as `but status` shows them (stacks of branches with their
//!   commits, the common base) plus the unapplied local branches,
//!   and writes through the `but` CLI ([`gitbutler`]). GitButler has no
//!   staging, so staging changes nothing there.
//!
//! Objects (blobs, commits, patches) read the same way in both, through
//! [`Vcs::repo`].

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, TryRecvError};

use deltoids::git;

mod git_writes;
mod gitbutler;
#[cfg(test)]
pub(in crate::cli::browse) mod test_support;

/// Run `command` with its output captured and `input` on stdin, or
/// none. A tool that exits before reading stdin keeps its own error: the
/// write's broken pipe is ignored.
fn output_with_input(command: &mut Command, input: Option<&str>) -> std::io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let Some(input) = input else {
        return command.stdin(Stdio::null()).output();
    };
    let mut child = command.stdin(Stdio::piped()).spawn()?;
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output()?;
    match written {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e),
        _ => Ok(output),
    }
}

/// The first non-empty line of a tool's stderr.
fn first_line(stderr: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// The mode the TUI runs a repository in: `vcs = "git"` (the default)
/// or `vcs = "gitbutler"` under `[tui]` in `config.toml`, or the same
/// value in `deltoids.tui.vcs` in the local git config of the repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::cli::browse) enum Backend {
    #[default]
    Git,
    GitButler,
}

/// How the working tree's changes split into columns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::cli::browse) enum Columns {
    /// Staged (HEAD → index) and unstaged (index → worktree).
    #[default]
    Split,
    /// One column of uncommitted changes (HEAD → worktree).
    Single,
}

/// The working tree's changes, shaped for the repository's kind.
pub(in crate::cli::browse) struct WorkingTree {
    pub(in crate::cli::browse) snapshot: git::WorkingTreeSnapshot,
    pub(in crate::cli::browse) columns: Columns,
}

/// How many commits a stacked git branch lists inline.
const INLINE_COMMITS: usize = 200;

/// The branches as `but status` draws them: stacks of branches with
/// their commits, closed by the common base, then the other branches.
/// In git the one stack is the checked-out branch, when it has a base.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::cli::browse) struct OverviewContent {
    /// Applied stacks in `but status` order; the checked-out branch in
    /// git.
    pub(in crate::cli::browse) stacks: Vec<Stack>,
    /// The common base of the stacks.
    pub(in crate::cli::browse) base: Option<Base>,
    /// The other local branches: the unapplied ones in GitButler.
    pub(in crate::cli::browse) others: Vec<Branch>,
    /// The heading over `others`.
    pub(in crate::cli::browse) others_heading: &'static str,
}

/// Branches stacked on each other, top of the stack first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct Stack {
    pub(in crate::cli::browse) branches: Vec<Branch>,
}

/// One commit of a stacked branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct StatusCommit {
    /// GitButler's CLI ID.
    pub(in crate::cli::browse) id: String,
    pub(in crate::cli::browse) commit: git::Commit,
}

/// A file that a commit changes, as `but status -f` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct CommitFile {
    /// GitButler's CLI ID of the committed file: `<commit>:<file>`.
    pub(in crate::cli::browse) id: String,
    /// The change: `A`, `M`, `D` or `R`.
    pub(in crate::cli::browse) letter: char,
    pub(in crate::cli::browse) path: String,
}

/// The files that each commit changes, by the git ID of the commit.
pub(in crate::cli::browse) type FileLists = HashMap<String, Vec<CommitFile>>;

/// The commit every applied stack rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct Base {
    pub(in crate::cli::browse) id: String,
    /// The branch the stacks merge into, shortened: `origin/main`.
    pub(in crate::cli::browse) target: Option<String>,
    /// `YYYY-MM-DD`.
    pub(in crate::cli::browse) date: String,
    pub(in crate::cli::browse) summary: String,
    /// Commits the upstream branch has past the base.
    pub(in crate::cli::browse) behind: usize,
}

impl Base {
    /// The base as a branch named after its target, whose log starts at
    /// the base commit and walks all its ancestors.
    pub(in crate::cli::browse) fn branch(&self) -> Branch {
        Branch {
            id: None,
            name: self
                .target
                .clone()
                .unwrap_or_else(|| "common base".to_string()),
            current: false,
            summary: self.summary.clone(),
            time: 0,
            commits: Vec::new(),
            truncated: false,
            pr: None,
            rev: self.id.clone(),
            base: None,
        }
    }
}

/// One branch of the branches panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct Branch {
    /// GitButler's CLI ID; `None` outside the applied stacks.
    pub(in crate::cli::browse) id: Option<String>,
    pub(in crate::cli::browse) name: String,
    /// Checked out (git) or applied (GitButler).
    pub(in crate::cli::browse) current: bool,
    /// Subject line of the tip commit.
    pub(in crate::cli::browse) summary: String,
    /// Time of the tip commit, in seconds since the epoch.
    pub(in crate::cli::browse) time: i64,
    /// The branch's own commits, newest first, when a stack lists
    /// them; empty otherwise.
    pub(in crate::cli::browse) commits: Vec<StatusCommit>,
    /// Whether the stack lists only the newest of the branch's commits.
    pub(in crate::cli::browse) truncated: bool,
    /// The lane's pull request, as the cache of `but` holds it.
    pub(in crate::cli::browse) pr: Option<PullRequest>,
    /// The ref [`Vcs::commits`] walks.
    rev: String,
    /// Where [`Vcs::commits`] stops: the workspace's base in GitButler.
    base: Option<String>,
}

/// A pull request as `but status` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct PullRequest {
    pub(in crate::cli::browse) number: u64,
    /// `None` when no check reports.
    pub(in crate::cli::browse) checks: Option<Checks>,
    pub(in crate::cli::browse) title: Option<String>,
    pub(in crate::cli::browse) url: Option<String>,
    /// The description, in Markdown.
    pub(in crate::cli::browse) body: Option<String>,
}

/// The state of a pull request's CI checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::cli::browse) enum Checks {
    Passing,
    Pending,
    Failing,
}

/// A repository the TUI reads and writes.
pub(in crate::cli::browse) struct Vcs {
    repo: git::Repo,
    but: OsString,
    backend: Backend,
    /// GitButler's workspace and the refs fingerprint it was read at.
    workspace_cache: Option<(u64, Result<OverviewContent, String>)>,
    /// The pull request of each lane read so far, by lane name, with the
    /// refs fingerprint it was read at. `None` when the read failed.
    reviews: HashMap<String, (u64, Option<gitbutler::Review>)>,
    /// The read of one lane's review in progress.
    review_read: Option<ReviewRead>,
}

/// A `but branch show` of one lane on a thread.
struct ReviewRead {
    lane: String,
    /// The refs fingerprint it was asked at.
    at: u64,
    receiver: mpsc::Receiver<Option<gitbutler::Review>>,
}

impl Vcs {
    /// The repository enclosing `path`, if any, in Git mode.
    pub(in crate::cli::browse) fn discover_at(path: &Path) -> Option<Self> {
        git::Repo::discover_at(path).map(Self::new)
    }

    /// Run in `backend`'s mode.
    pub(in crate::cli::browse) fn with_backend(mut self, backend: Backend) -> Self {
        self.backend = backend;
        self
    }

    /// Run `program` in place of the `but` found on `PATH`.
    pub(in crate::cli::browse) fn with_but(mut self, program: OsString) -> Self {
        self.but = program;
        self
    }

    fn new(repo: git::Repo) -> Self {
        Self {
            repo,
            but: OsString::from(gitbutler::BUT),
            backend: Backend::Git,
            workspace_cache: None,
            reviews: HashMap::new(),
            review_read: None,
        }
    }

    /// Object and path reads, the same in both modes.
    pub(in crate::cli::browse) fn repo(&self) -> &git::Repo {
        &self.repo
    }

    /// The working tree, or the git directory of a bare repository.
    pub(in crate::cli::browse) fn repo_dir(&self) -> PathBuf {
        self.repo
            .workdir()
            .unwrap_or(self.repo.git_dir())
            .to_path_buf()
    }

    pub(in crate::cli::browse) fn backend(&self) -> Backend {
        self.backend
    }

    /// The working tree's changes against `HEAD`.
    pub(in crate::cli::browse) fn working_tree(&self) -> Result<WorkingTree, String> {
        let snapshot = self.repo.working_tree_snapshot()?;
        Ok(match self.backend() {
            Backend::Git => WorkingTree {
                snapshot,
                columns: Columns::Split,
            },
            Backend::GitButler => WorkingTree {
                snapshot: gitbutler::uncommitted(snapshot),
                columns: Columns::Single,
            },
        })
    }

    /// What the branches section shows. GitButler's costs two `but`
    /// runs, so it is read again only after a ref moves.
    pub(in crate::cli::browse) fn overview(&mut self) -> Result<OverviewContent, String> {
        match self.backend() {
            Backend::Git => self.local_overview(),
            Backend::GitButler => self.workspace_overview(),
        }
    }

    /// The checked-out branch as a stack of its commits since its base
    /// ([`git::Repo::branch_base`]), and the other local branches below.
    /// Without a base, every local branch in one list.
    fn local_overview(&self) -> Result<OverviewContent, String> {
        let mut others: Vec<Branch> = self
            .repo
            .local_branches()?
            .into_iter()
            .map(|branch| Branch {
                id: None,
                rev: format!("refs/heads/{}", branch.name),
                name: branch.name,
                current: branch.head,
                summary: branch.summary,
                time: branch.time,
                commits: Vec::new(),
                truncated: false,
                pr: None,
                base: None,
            })
            .collect();
        let found = self.repo.branch_base().ok().flatten();
        let Some(found) = found else {
            return Ok(OverviewContent {
                others,
                others_heading: "branches",
                ..OverviewContent::default()
            });
        };
        let mut current = match others.iter().position(|branch| branch.current) {
            Some(index) => others.remove(index),
            None => self.detached_head()?,
        };
        let mut commits =
            self.repo
                .commits_after(&found.commit.id, &current.rev, INLINE_COMMITS + 1)?;
        current.truncated = commits.len() > INLINE_COMMITS;
        commits.truncate(INLINE_COMMITS);
        current.commits = commits
            .into_iter()
            .map(|commit| StatusCommit {
                id: commit.short_id.clone(),
                commit,
            })
            .collect();
        current.base = Some(found.commit.id.clone());
        Ok(OverviewContent {
            stacks: vec![Stack {
                branches: vec![current],
            }],
            base: Some(Base {
                date: date_of(found.commit.time),
                id: found.commit.id,
                target: Some(found.target),
                summary: found.commit.summary,
                behind: found.behind,
            }),
            others,
            others_heading: "branches",
        })
    }

    /// `HEAD` as a branch row, when no branch is checked out.
    fn detached_head(&self) -> Result<Branch, String> {
        let tip = self
            .repo
            .commits("HEAD", 1)?
            .into_iter()
            .next()
            .ok_or("HEAD has no commit")?;
        Ok(Branch {
            id: None,
            name: format!("HEAD detached at {}", tip.short_id),
            current: true,
            summary: tip.summary,
            time: tip.time,
            commits: Vec::new(),
            truncated: false,
            pr: None,
            rev: "HEAD".into(),
            base: None,
        })
    }

    fn workspace_overview(&mut self) -> Result<OverviewContent, String> {
        let fingerprint = self.repo.refs_fingerprint();
        let fresh = self
            .workspace_cache
            .as_ref()
            .is_some_and(|(at, _)| *at == fingerprint);
        if !fresh {
            let content = self.read_workspace();
            self.workspace_cache = Some((fingerprint, content));
        }
        let (_, content) = self.workspace_cache.as_ref().expect("filled above");
        let mut content = content.clone();
        if let Ok(content) = content.as_mut() {
            with_reviews(content, &self.reviews);
        }
        content
    }

    /// `but status` for the stacks and base, `but branch list` for the
    /// local branches outside them.
    fn read_workspace(&self) -> Result<OverviewContent, String> {
        let mut content = gitbutler::status(&self.but, &self.repo)?;
        let applied: HashSet<&str> = content
            .stacks
            .iter()
            .flat_map(|stack| &stack.branches)
            .map(|branch| branch.name.as_str())
            .collect();
        let others = gitbutler::unapplied(&self.but, &self.repo)?
            .into_iter()
            .filter(|branch| !applied.contains(branch.name.as_str()))
            .collect();
        content.others = others;
        content.others_heading = "unapplied";
        if let Some(base) = content.base.as_mut() {
            base.target = self
                .repo
                .local_config_string("gitbutler.project.targetRef")
                .map(|target| short_ref(&target));
        }
        let base = content.base.as_ref().map(|base| base.id.clone());
        let stacked = content
            .stacks
            .iter_mut()
            .flat_map(|stack| &mut stack.branches);
        for branch in stacked.chain(&mut content.others) {
            branch.base = base.clone();
        }
        Ok(content)
    }

    /// Take the review of the lane read last, once its read ends. `true`
    /// when it did: the next [`Self::overview`] shows it.
    pub(in crate::cli::browse) fn poll_reviews(&mut self) -> bool {
        let Some(read) = &self.review_read else {
            return false;
        };
        match read.receiver.try_recv() {
            Ok(review) => {
                let read = self.review_read.take().expect("matched above");
                self.reviews.insert(read.lane, (read.at, review));
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.review_read = None;
                false
            }
        }
    }

    /// Read the pull request of `branch` on a thread, unless it was read
    /// since the last ref move or is being read. One `but branch show` at
    /// a time: a read for another lane goes on, and its result is dropped.
    pub(in crate::cli::browse) fn request_review(&mut self, branch: &Branch) {
        let (Some(_), Some((at, _)), Some(workdir)) =
            (&branch.pr, &self.workspace_cache, self.repo.workdir())
        else {
            return;
        };
        let (at, lane) = (*at, branch.name.clone());
        let read = self.reviews.get(&lane).is_some_and(|(read, _)| *read == at);
        let reading = self
            .review_read
            .as_ref()
            .is_some_and(|read| read.lane == lane && read.at == at);
        if read || reading {
            return;
        }
        let (but, workdir, name) = (self.but.clone(), workdir.to_path_buf(), lane.clone());
        let (send, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(gitbutler::review(&but, &workdir, &name));
        });
        self.review_read = Some(ReviewRead { lane, at, receiver });
    }

    /// Up to `limit` commits of `branch`, newest first. In a GitButler
    /// workspace the walk stops at the workspace's base, so it lists only
    /// what the branch adds.
    pub(in crate::cli::browse) fn commits(
        &self,
        branch: &Branch,
        limit: usize,
    ) -> Result<Vec<git::Commit>, String> {
        match &branch.base {
            Some(base) => self.repo.commits_after(base, &branch.rev, limit),
            None => self.repo.commits(&branch.rev, limit),
        }
    }

    /// A read of the files of every commit in the workspace, to run on a
    /// worker thread: one `but status -f`. `None` in git mode and for a
    /// bare repository.
    pub(in crate::cli::browse) fn file_lists_reader(
        &self,
    ) -> Option<impl FnOnce() -> Result<FileLists, String> + Send + 'static> {
        let workdir = self.repo.workdir()?.to_path_buf();
        let but = self.but.clone();
        let gitbutler = self.backend == Backend::GitButler;
        gitbutler.then_some(move || gitbutler::commit_files(&but, &workdir))
    }

    /// Writes on this repository's working tree, to run on a worker
    /// thread. `None` for a bare repository.
    pub(in crate::cli::browse) fn writer(&self) -> Option<Writer> {
        let workdir = self.repo.workdir()?.to_path_buf();
        Some(Writer {
            workdir,
            but: self.but.clone(),
            backend: self.backend,
        })
    }

    /// Replace `commit`'s message (a full commit id) with `message` and
    /// rebase the commits that depend on it, without starting an editor:
    /// `but reword -F -` in a GitButler workspace, `git history reword`
    /// otherwise. On failure, the tool's first error line.
    pub(in crate::cli::browse) fn reword(&self, commit: &str, message: &str) -> Result<(), String> {
        match self.backend() {
            Backend::Git => {
                let dir = self.repo.workdir().unwrap_or_else(|| self.repo.git_dir());
                git_writes::reword(dir, commit, message)
            }
            Backend::GitButler => {
                let workdir = self
                    .repo
                    .workdir()
                    .ok_or("GitButler needs a working tree to reword")?;
                gitbutler::reword(&self.but, workdir, commit, message)
            }
        }
    }

    /// Rename the GitButler lane `branch` to `name` with `but reword`.
    /// It refuses a name that a local branch has, or a branch on the push
    /// remote: `but` accepts that name, and a plain `but push` of the
    /// lane then overwrites the remote branch. Git mode has no lanes.
    pub(in crate::cli::browse) fn rename_lane(
        &self,
        branch: &str,
        name: &str,
    ) -> Result<(), String> {
        let workdir = match self.backend() {
            Backend::Git => return Err("Only GitButler renames lanes".into()),
            Backend::GitButler => self
                .repo
                .workdir()
                .ok_or("GitButler needs a working tree to rename")?,
        };
        if self.has_ref(&format!("refs/heads/{name}")) {
            return Err(format!("The branch {name} exists. Pick another name."));
        }
        let remote = gitbutler::push_remote(&self.but, workdir)?;
        if self.has_ref(&format!("refs/remotes/{remote}/{name}")) {
            return Err(format!(
                "The remote branch {remote}/{name} exists. A push of this lane would overwrite it. Pick another name."
            ));
        }
        gitbutler::rename(&self.but, workdir, branch, name)
    }

    /// Whether the GitButler lane `branch` was pushed, its pull request,
    /// and the push remote: what a rename leaves on the remote.
    pub(in crate::cli::browse) fn lane_push(&self, branch: &str) -> Result<LanePush, String> {
        let workdir = self
            .repo
            .workdir()
            .ok_or("GitButler needs a working tree to rename")?;
        gitbutler::lane_push(&self.but, workdir, branch)
    }

    /// Whether the full ref `name` points to a commit.
    fn has_ref(&self, name: &str) -> bool {
        self.repo.commits(name, 1).is_ok()
    }

    /// Where a land of a lane goes, as `but config target` reports it.
    /// Read at each call, because `but` can set the remote of the target
    /// at any time.
    pub(in crate::cli::browse) fn land_target(&self) -> Result<LandTarget, String> {
        let workdir = self
            .repo
            .workdir()
            .ok_or("GitButler needs a working tree to land")?;
        gitbutler::target(&self.but, workdir)
    }

    /// The command that moves `commit` (a full commit id) to the top of
    /// `lane`, as a user types it.
    pub(in crate::cli::browse) fn move_command(commit: &str, lane: &str) -> String {
        let args = gitbutler::move_args(commit, lane);
        format!("{} {}", gitbutler::BUT, args.join(" "))
    }

    /// The command that stacks the lane `branch` above the lane `base`,
    /// or with no `base` takes it out of its stack, as a user types it.
    pub(in crate::cli::browse) fn move_lane_command(branch: &str, base: Option<&str>) -> String {
        let args = gitbutler::move_lane_args(branch, base);
        format!("{} {}", gitbutler::BUT, args.join(" "))
    }

    /// The command that lands `branch`, as a user types it.
    pub(in crate::cli::browse) fn land_command(branch: &str, whole_stack: bool) -> String {
        let args = gitbutler::merge_args(branch, whole_stack);
        format!("{} {}", gitbutler::BUT, args.join(" "))
    }

    /// The command that does `removal` to `target`, a lane name or a
    /// full commit id, as a user types it.
    pub(in crate::cli::browse) fn removal_command(removal: Removal, target: &str) -> String {
        let args = gitbutler::removal_args(removal, target);
        format!("{} {}", gitbutler::BUT, args.join(" "))
    }

    /// The discard menu's rows before a selection is read: this kind of
    /// repository's choices, none available yet.
    pub(in crate::cli::browse) fn discard_placeholders(vcs: Option<&Self>) -> Vec<DiscardChoice> {
        let backend = vcs.map_or(Backend::Git, Self::backend);
        DiscardKind::offered(backend)
            .iter()
            .map(|kind| kind.choice(backend, false))
            .collect()
    }
}

/// Give each lane of `content` the title and URL of its pull request
/// from `reviews`, when the numbers agree.
fn with_reviews(
    content: &mut OverviewContent,
    reviews: &HashMap<String, (u64, Option<gitbutler::Review>)>,
) {
    let lanes = content
        .stacks
        .iter_mut()
        .flat_map(|stack| &mut stack.branches);
    for lane in lanes {
        let review = reviews
            .get(&lane.name)
            .and_then(|(_, review)| review.as_ref());
        if let (Some(pr), Some(review)) = (lane.pr.as_mut(), review)
            && pr.number == review.number
        {
            pr.title.clone_from(&review.title);
            pr.url.clone_from(&review.url);
            pr.body.clone_from(&review.body);
        }
    }
}

/// `origin/main` for `refs/remotes/origin/main`.
fn short_ref(full: &str) -> String {
    full.strip_prefix("refs/remotes/")
        .or_else(|| full.strip_prefix("refs/heads/"))
        .unwrap_or(full)
        .to_string()
}

/// `YYYY-MM-DD` of `seconds` since the epoch, in UTC.
fn date_of(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// What a discard throws away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::cli::browse) enum DiscardKind {
    /// Everything since `HEAD`, staged changes included.
    All,
    /// Worktree changes only; staged changes stay.
    Unstaged,
}

impl DiscardKind {
    fn offered(backend: Backend) -> &'static [Self] {
        match backend {
            Backend::Git => &[Self::All, Self::Unstaged],
            Backend::GitButler => &[Self::All],
        }
    }

    fn choice(self, backend: Backend, available: bool) -> DiscardChoice {
        let (label, description) = match (backend, self) {
            (Backend::Git, Self::All) => (
                "Discard all changes",
                "Restore HEAD, including staged changes. Delete added files.",
            ),
            (Backend::Git, Self::Unstaged) => (
                "Discard unstaged changes",
                "Restore the index. Keep staged changes. Delete untracked files.",
            ),
            (Backend::GitButler, _) => (
                "Discard all changes",
                "Discard through GitButler. `but undo` brings them back.",
            ),
        };
        DiscardChoice {
            kind: self,
            label,
            description,
            available,
        }
    }
}

/// One row of the discard menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct DiscardChoice {
    pub(in crate::cli::browse) kind: DiscardKind,
    pub(in crate::cli::browse) label: &'static str,
    pub(in crate::cli::browse) description: &'static str,
    pub(in crate::cli::browse) available: bool,
}

/// A read selection waiting for the user to pick a discard.
#[derive(Debug)]
pub(in crate::cli::browse) struct PendingDiscard {
    targets: Vec<PathBuf>,
    state: git_writes::State,
    choices: Vec<DiscardChoice>,
}

impl PendingDiscard {
    /// The menu's subject: the one file, or how many files.
    pub(in crate::cli::browse) fn label(&self) -> String {
        self.state.label()
    }

    pub(in crate::cli::browse) fn choices(&self) -> &[DiscardChoice] {
        &self.choices
    }
}

/// The branch that a GitButler lane lands on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct LandTarget {
    /// The target branch, such as `origin/main`.
    pub(in crate::cli::browse) branch: String,
    /// The URL of the remote that a land pushes to. `None` when a land
    /// stays local.
    pub(in crate::cli::browse) remote: Option<String>,
}

/// What a rename of a GitButler lane leaves on its push remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cli::browse) struct LanePush {
    /// The remote that `but push` pushes the lane to, such as `origin`.
    pub(in crate::cli::browse) remote: String,
    /// Whether the lane was pushed. Its remote branch then keeps the old
    /// name.
    pub(in crate::cli::browse) pushed: bool,
    /// The pull request of the lane, such as `#31`.
    pub(in crate::cli::browse) pr: Option<String>,
}

/// What `d` does to a GitButler lane or commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::cli::browse) enum Removal {
    /// `but discard`: delete the lane and its commits, or drop the
    /// commit.
    Discard,
    /// `but unapply`: take the lane and its stack out of the workspace.
    Unapply,
    /// `but uncommit`: delete the lane, or the commit, and keep its
    /// changes as uncommitted changes.
    Uncommit,
}

/// Stage, discard and land on one working tree, in the mode of the [`Vcs`]
/// that handed it out.
#[derive(Debug, Clone)]
pub(in crate::cli::browse) struct Writer {
    workdir: PathBuf,
    but: OsString,
    backend: Backend,
}

impl Writer {
    #[cfg(test)]
    fn at(workdir: &Path, backend: Backend) -> Self {
        Self {
            workdir: workdir.to_path_buf(),
            but: OsString::from(gitbutler::BUT),
            backend,
        }
    }

    /// Stage the selection, or unstage it when nothing in it is unstaged.
    /// Returns the status-line message.
    pub(in crate::cli::browse) fn toggle_stage(
        &self,
        targets: Vec<PathBuf>,
    ) -> Result<String, String> {
        match self.backend {
            Backend::Git => git_writes::toggle_stage(&self.workdir, targets),
            Backend::GitButler => Ok(NO_STAGING.into()),
        }
    }

    /// [`Self::toggle_stage`] over every changed file.
    pub(in crate::cli::browse) fn toggle_stage_all(&self) -> Result<String, String> {
        match self.backend {
            Backend::Git => git_writes::toggle_stage_all(&self.workdir),
            Backend::GitButler => Ok(NO_STAGING.into()),
        }
    }

    /// Read the selection and offer the discards this repository allows.
    /// Writes nothing.
    pub(in crate::cli::browse) fn discard(
        &self,
        targets: Vec<PathBuf>,
    ) -> Result<PendingDiscard, String> {
        let state = git_writes::read_selection(&self.workdir, &targets)?;
        let choices = DiscardKind::offered(self.backend)
            .iter()
            .map(|&kind| {
                let available = match kind {
                    DiscardKind::All => !state.is_empty(),
                    DiscardKind::Unstaged => state.has_unstaged(),
                };
                kind.choice(self.backend, available)
            })
            .collect();
        Ok(PendingDiscard {
            targets,
            state,
            choices,
        })
    }

    /// Apply `kind` to a pending selection, unless the selection changed
    /// since it was read. Returns the status-line message.
    pub(in crate::cli::browse) fn complete_discard(
        &self,
        pending: PendingDiscard,
        kind: DiscardKind,
    ) -> Result<String, String> {
        if !pending
            .choices
            .iter()
            .any(|choice| choice.kind == kind && choice.available)
        {
            return Err("This discard action is unavailable".into());
        }
        if git_writes::read_selection(&self.workdir, &pending.targets)? != pending.state {
            return Err("Selection changed; press d again to review the current changes".into());
        }
        match self.backend {
            Backend::Git => {
                git_writes::discard(&self.workdir, &pending.state, kind)?;
                Ok(match kind {
                    DiscardKind::All => "Discarded all selected changes",
                    DiscardKind::Unstaged => "Discarded unstaged changes",
                }
                .into())
            }
            Backend::GitButler => {
                gitbutler::discard(&self.but, &self.workdir, &pending.state.change_paths())?;
                Ok("Discarded with GitButler (but undo brings them back)".into())
            }
        }
    }

    /// Land the GitButler lane `branch` on the target, with the lanes
    /// under it when `whole_stack`. It runs nothing when the lane is
    /// gone or its newest commit is no longer `tip` (a full commit id,
    /// `None` for no commit). Git mode has no lanes to land.
    pub(in crate::cli::browse) fn land(
        &self,
        branch: &str,
        tip: Option<&str>,
        whole_stack: bool,
    ) -> Result<(), String> {
        match self.backend {
            Backend::Git => Err("Only GitButler lands lanes".into()),
            Backend::GitButler => {
                gitbutler::land(&self.but, &self.workdir, branch, tip, whole_stack)
            }
        }
    }

    /// Move `commit` (a full commit id) to the top of the GitButler lane
    /// `lane`. It runs nothing when `but status` no longer lists the
    /// commit or the lane. Git mode has no lanes.
    pub(in crate::cli::browse) fn move_commit(
        &self,
        commit: &str,
        lane: &str,
    ) -> Result<(), String> {
        match self.backend {
            Backend::Git => Err("Only GitButler moves commits between lanes".into()),
            Backend::GitButler => gitbutler::move_commit(&self.but, &self.workdir, commit, lane),
        }
    }

    /// Stack the GitButler lane `branch` above the lane `base`, or with
    /// no `base` take it out of its stack. It runs nothing when the lane
    /// is gone or its newest commit is no longer `tip`. A move that ran
    /// can give a warning of `but`, such as a conflict it left. Git mode
    /// has no lanes.
    pub(in crate::cli::browse) fn move_lane(
        &self,
        branch: &str,
        tip: Option<&str>,
        base: Option<&str>,
    ) -> Result<Option<String>, String> {
        match self.backend {
            Backend::Git => Err("Only GitButler moves lanes".into()),
            Backend::GitButler => gitbutler::move_lane(&self.but, &self.workdir, branch, tip, base),
        }
    }

    /// Do `removal` to the GitButler lane `branch`, whose newest commit
    /// was `tip` (a full commit id, `None` for no commit). It runs
    /// nothing when the lane is gone or its newest commit changed. A
    /// removal that ran can give a warning of `but`. Git mode has no
    /// lanes.
    pub(in crate::cli::browse) fn remove_lane(
        &self,
        removal: Removal,
        branch: &str,
        tip: Option<&str>,
    ) -> Result<Option<String>, String> {
        match self.backend {
            Backend::Git => Err("Only GitButler removes lanes".into()),
            Backend::GitButler => {
                gitbutler::remove_lane(&self.but, &self.workdir, removal, branch, tip)
            }
        }
    }

    /// Do `removal` to `commit` (a full commit id) of a GitButler lane.
    /// It runs nothing when no lane holds the commit. A removal that ran
    /// can give a warning of `but`, such as a conflict it left. Git mode
    /// has no lanes.
    pub(in crate::cli::browse) fn remove_commit(
        &self,
        removal: Removal,
        commit: &str,
    ) -> Result<Option<String>, String> {
        match self.backend {
            Backend::Git => Err("Only GitButler removes commits of lanes".into()),
            Backend::GitButler => {
                gitbutler::remove_commit(&self.but, &self.workdir, removal, commit)
            }
        }
    }
}

const NO_STAGING: &str = "GitButler has no staging; changes stay uncommitted";

#[cfg(test)]
mod tests;
