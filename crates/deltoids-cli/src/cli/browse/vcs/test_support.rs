//! A `but` stand-in for tests that drive a GitButler workspace.

use std::fs;
use std::path::{Path, PathBuf};

use super::Branch;
#[cfg(unix)]
use crate::test_stub::stub_program;

pub(in crate::cli::browse) const FIXTURES: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/src/cli/browse/vcs/fixtures");

/// A current branch named `name` with no CLI ID and no listed commits.
pub(in crate::cli::browse) fn branch(name: &str) -> Branch {
    Branch {
        id: None,
        name: name.to_string(),
        current: true,
        summary: String::new(),
        time: 0,
        commits: Vec::new(),
        truncated: false,
        pr: None,
        base: None,
        rev: format!("refs/heads/{name}"),
    }
}

/// Record a GitButler target in the repository's config at `dir`, as
/// `but` does when it adopts a repository. `HEAD` stays where it is.
pub(in crate::cli::browse) fn adopt(dir: &Path) {
    crate::test_git::TestRepo::open(dir).git(&[
        "config",
        "gitbutler.project.targetRef",
        "refs/remotes/origin/main",
    ]);
}

/// A recorded fixture's path.
pub(in crate::cli::browse) fn fixture(name: &str) -> PathBuf {
    Path::new(FIXTURES).join(name)
}

/// A `but` stand-in in `dir` that logs each command line to `but.log`,
/// answers `status` with the JSON at `status`, and `branch list` with
/// the recorded branch list. `reword` saves its stdin to
/// `reword-message`, and fails with a JSON error when the message
/// starts with `fail`. `discard` fails when `dir` holds a file
/// `discard-error`, printing it to stderr. `branch delete <name>`
/// deletes `refs/heads/<name>` when it exists, as the real command
/// does. A `discard` that succeeds copies `dir`'s file
/// `status-after-discard`, when there is one, over `status`, as a real
/// discard changes what `but status` shows. `config target` answers
/// with `dir`'s file `target.json`. A `merge` fails when `dir` holds a
/// file `merge-error`, printing it to stderr. Else it waits while `dir`
/// holds a file `merge-hold`, for five seconds at most, and then copies
/// `dir`'s file `status-after-run`, when there is one, over `status`. A
/// `move` fails when `dir` holds a file `move-error`, printing it to
/// stderr. Else it copies `status-after-run` as a `merge` does. It then
/// prints `dir`'s file `warning`, when there is one, to stderr, as `but`
/// warns of a conflict that it left.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_but(dir: &Path, status: &Path) -> PathBuf {
    stub_program(&dir.join("but"), &but_body(dir, status))
}

/// The shell body of [`stub_but`]'s stand-in.
#[cfg(unix)]
fn but_body(dir: &Path, status: &Path) -> String {
    format!(
        "workdir=\"$2\"\nshift 3\necho \"$*\" >> '{log}'\nwarn() {{ if [ -f '{warning}' ]; then cat '{warning}' >&2; fi; }}\ncase \"$1\" in\n  status) cat '{status}' ;;\n  branch)\n    if [ \"$2\" = delete ]; then git -C \"$workdir\" update-ref -d \"refs/heads/$3\" 2>/dev/null; exit 0; fi\n    cat '{branches}' ;;\n  reword)\n    cat > '{message}'\n    case \"$(cat '{message}')\" in\n      fail*) echo '{{\"message\":\"cannot reword this commit\"}}'; exit 1 ;;\n    esac ;;\n  discard)\n    if [ -f '{discard_error}' ]; then cat '{discard_error}' >&2; exit 1; fi\n    if [ -f '{after}' ]; then cp '{after}' '{status}'; fi ;;\n  config) if [ \"$2\" = target ]; then cat '{target}'; fi ;;\n  merge)\n    if [ -f '{merge_error}' ]; then cat '{merge_error}' >&2; exit 1; fi\n    n=0; while [ -f '{merge_hold}' ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n + 1)); done\n    if [ -f '{after_run}' ]; then cp '{after_run}' '{status}'; fi ;;\n  move)\n    if [ -f '{move_error}' ]; then cat '{move_error}' >&2; exit 1; fi\n    if [ -f '{after_run}' ]; then cp '{after_run}' '{status}'; fi\n    warn ;;\nesac\n",
        log = dir.join("but.log").display(),
        target = dir.join("target.json").display(),
        merge_error = dir.join("merge-error").display(),
        merge_hold = dir.join("merge-hold").display(),
        move_error = dir.join("move-error").display(),
        warning = dir.join("warning").display(),
        after_run = dir.join("status-after-run").display(),
        message = dir.join("reword-message").display(),
        discard_error = dir.join("discard-error").display(),
        after = dir.join("status-after-discard").display(),
        status = status.display(),
        branches = fixture("but-branch-list.json").display(),
    )
}

/// [`stub_but`], with `branch show <lane> --review` answered from the
/// JSON that `reviews` gives for that lane. A lane `reviews` lacks
/// fails with a JSON error. The stand-in logs each call as before.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_but_reviewing(
    dir: &Path,
    status: &Path,
    reviews: &[(&str, &Path)],
) -> PathBuf {
    let inner = stub_program(&dir.join("but-inner"), &but_body(dir, status));
    let lanes: String = reviews
        .iter()
        .map(|(lane, json)| format!("    {lane}) cat '{}' ;;\n", json.display()))
        .collect();
    stub_program(
        &dir.join("but"),
        &format!(
            "if [ \"$4 $5\" = 'branch show' ]; then\n  '{inner}' \"$@\" > /dev/null\n  case \"$6\" in\n{lanes}    *) echo '{{\"message\":\"no review\"}}'; exit 1 ;;\n  esac\n  exit\nfi\nexec '{inner}' \"$@\"\n",
            inner = inner.display(),
        ),
    )
}

/// The command lines the stand-in in `dir` ran, in order.
pub(in crate::cli::browse) fn but_log(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("but.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}
