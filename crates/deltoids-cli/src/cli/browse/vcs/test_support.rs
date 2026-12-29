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
        tip: None,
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

/// A `but` stand-in in `dir` that logs each command line to `but.log`
/// without its last `--json`, answers `status` with the JSON at
/// `status`, and `branch list` with the recorded branch list. `reword` saves its stdin to
/// `reword-message`, and fails with a JSON error when the message
/// starts with `fail`. It also fails when `dir` holds a file
/// `reword-error`, printing it to stderr. `discard` fails when `dir` holds a file
/// `discard-error`, printing it to stderr. `branch delete <name>`
/// deletes `refs/heads/<name>` when it exists, as the real command
/// does. A `discard` that succeeds copies `dir`'s file
/// `status-after-discard`, when there is one, over `status`, as a real
/// discard changes what `but status` shows. A `discard`, a
/// `branch delete`, an `uncommit`, an `unapply` or a `move` that succeeds prints
/// `dir`'s file `warning`, when there is one, to stderr, as `but` warns
/// of a conflict that it left. It also feeds `dir`'s file `conflicts`, when
/// there is one, to `git update-index --index-info`, as `but` can leave a
/// file with conflicts and no warning.
/// A `merge` refuses `--json`, as the real command does. It also fails when
/// `dir` holds a file `merge-error`, printing it to stderr.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_but(dir: &Path, status: &Path) -> PathBuf {
    stub_program(&dir.join("but"), &but_body(dir, status))
}

/// The shell body of [`stub_but`]'s stand-in.
#[cfg(unix)]
fn but_body(dir: &Path, status: &Path) -> String {
    format!(
        "workdir=\"$2\"\nshift 2\nline=\"$*\"\necho \"${{line% --json}}\" >> '{log}'\nwarn() {{\n  if [ -f '{warning}' ]; then cat '{warning}' >&2; fi\n  if [ -f '{conflicts}' ]; then git -C \"$workdir\" update-index --index-info < '{conflicts}'; fi\n}}\ncase \"$1\" in\n  status) cat '{status}' ;;\n  branch)\n    if [ \"$2\" = delete ]; then git -C \"$workdir\" update-ref -d \"refs/heads/$3\" 2>/dev/null; warn; exit 0; fi\n    cat '{branches}' ;;\n  reword)\n    if [ -f '{reword_error}' ]; then cat '{reword_error}' >&2; exit 1; fi\n    cat > '{message}'\n    case \"$(cat '{message}')\" in\n      fail*) echo '{{\"message\":\"cannot reword this commit\"}}'; exit 1 ;;\n    esac ;;\n  discard)\n    if [ -f '{discard_error}' ]; then cat '{discard_error}' >&2; exit 1; fi\n    if [ -f '{after}' ]; then cp '{after}' '{status}'; fi\n    warn ;;\n  uncommit|unapply|move) warn ;;\n  merge)\n    case \"$line\" in *--json*) echo \"error: unexpected argument '--json' found\" >&2; exit 2 ;; esac\n    if [ -f '{merge_error}' ]; then cat '{merge_error}' >&2; exit 1; fi\n    warn ;;\nesac\n",
        log = dir.join("but.log").display(),
        message = dir.join("reword-message").display(),
        reword_error = dir.join("reword-error").display(),
        merge_error = dir.join("merge-error").display(),
        discard_error = dir.join("discard-error").display(),
        after = dir.join("status-after-discard").display(),
        warning = dir.join("warning").display(),
        conflicts = dir.join("conflicts").display(),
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
            "if [ \"$3 $4\" = 'branch show' ]; then\n  '{inner}' \"$@\" > /dev/null\n  case \"$5\" in\n{lanes}    *) echo '{{\"message\":\"no review\"}}'; exit 1 ;;\n  esac\n  exit\nfi\nexec '{inner}' \"$@\"\n",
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
