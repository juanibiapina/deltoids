//! A `but` stand-in for tests that drive a GitButler workspace.

use std::fs;
use std::path::{Path, PathBuf};

use super::Branch;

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
/// starts with `fail`.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_but(dir: &Path, status: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let log = dir.join("but.log");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nshift 3\necho \"$*\" >> '{log}'\ncase \"$1\" in\n  status) cat '{status}' ;;\n  branch) cat '{branches}' ;;\n  reword)\n    cat > '{message}'\n    case \"$(cat '{message}')\" in\n      fail*) echo '{{\"message\":\"cannot reword this commit\"}}'; exit 1 ;;\n    esac ;;\nesac\n",
            log = log.display(),
            message = dir.join("reword-message").display(),
            status = status.display(),
            branches = fixture("but-branch-list.json").display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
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
    use std::os::unix::fs::PermissionsExt;
    let script = stub_but(dir, status);
    let inner = dir.join("but-inner");
    fs::rename(&script, &inner).unwrap();
    let lanes: String = reviews
        .iter()
        .map(|(lane, json)| format!("    {lane}) cat '{}' ;;\n", json.display()))
        .collect();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ \"$4 $5\" = 'branch show' ]; then\n  '{inner}' \"$@\" > /dev/null\n  case \"$6\" in\n{lanes}    *) echo '{{\"message\":\"no review\"}}'; exit 1 ;;\n  esac\n  exit\nfi\nexec '{inner}' \"$@\"\n",
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// The command lines the stand-in in `dir` ran, in order.
pub(in crate::cli::browse) fn but_log(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("but.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Wrap the [`stub_but`] stand-in in `dir` so that it answers
/// `config target` with a target on `origin/main`. Its remote is
/// `remote_url`, or none for a local target. A `merge` fails with the
/// text of `merge-error` in `dir` on stderr when that file exists, and a
/// `move` with the text of `move-error`. A `move` that succeeds writes
/// the text of `move-warning` on stderr when that file exists. Each
/// other command goes to the stand-in, which logs its arguments and
/// exits 0 with no output. So does a `move` with no `move-warning`
/// file, as `but --json` does on success.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_land(dir: &Path, remote_url: Option<&str>) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let inner = dir.join("but-inner");
    let target = dir.join("target.json");
    fs::rename(&script, &inner).unwrap();
    let json = serde_json::json!({
        "branch": "origin/main",
        "remote_url": remote_url,
        "sha": "0000000000000000000000000000000000000000",
    });
    fs::write(&target, json.to_string()).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$4\" in\n  config)\n    shift 3\n    echo \"$*\" >> '{log}'\n    cat '{target}' ;;\n  merge)\n    [ -f '{error}' ] || exec '{inner}' \"$@\"\n    shift 3\n    echo \"$*\" >> '{log}'\n    cat '{error}' >&2\n    exit 1 ;;\n  move)\n    [ -f '{move_error}' ] || {{ [ -f '{move_warning}' ] && cat '{move_warning}' >&2; exec '{inner}' \"$@\"; }}\n    shift 3\n    echo \"$*\" >> '{log}'\n    cat '{move_error}' >&2\n    exit 1 ;;\n  *) exec '{inner}' \"$@\" ;;\nesac\n",
            log = dir.join("but.log").display(),
            target = target.display(),
            error = dir.join("merge-error").display(),
            move_error = dir.join("move-error").display(),
            move_warning = dir.join("move-warning").display(),
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Wrap the [`stub_but`] stand-in in `dir` so that it answers
/// `config push-remote` with `remote`. A `reword` fails with the text
/// of `rename-error` in `dir` on stderr when that file exists. Each
/// other command goes to the stand-in, so a `reword` logs its arguments
/// and saves its stdin.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_rename(dir: &Path, remote: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let inner = dir.join("but-before-rename");
    fs::rename(&script, &inner).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$4\" in\n  config)\n    shift 3\n    echo \"$*\" >> '{log}'\n    echo '{{\"push_remote\":\"{remote}\",\"explicit\":false}}' ;;\n  reword)\n    [ -f '{error}' ] || exec '{inner}' \"$@\"\n    shift 3\n    echo \"$*\" >> '{log}'\n    cat '{error}' >&2\n    exit 1 ;;\n  *) exec '{inner}' \"$@\" ;;\nesac\n",
            log = dir.join("but.log").display(),
            error = dir.join("rename-error").display(),
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Wrap the `but` stand-in in `dir` so that a `discard`, an `unapply`
/// or an `uncommit` fails with the text of `remove-error` in `dir` on
/// stderr when that file exists. Else it runs the shell script
/// `remove-after` and writes the text of `remove-warning` on stderr,
/// each when its file exists. Then it goes to the stand-in, which logs
/// its arguments and exits 0 with no output. Each other command goes to
/// the stand-in too.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_remove(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let inner = dir.join("but-before-remove");
    fs::rename(&script, &inner).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$4\" in\n  discard|unapply|uncommit)\n    [ -f '{error}' ] || {{ [ -f '{after}' ] && sh '{after}'; [ -f '{warning}' ] && cat '{warning}' >&2; exec '{inner}' \"$@\"; }}\n    shift 3\n    echo \"$*\" >> '{log}'\n    cat '{error}' >&2\n    exit 1 ;;\n  *) exec '{inner}' \"$@\" ;;\nesac\n",
            log = dir.join("but.log").display(),
            error = dir.join("remove-error").display(),
            warning = dir.join("remove-warning").display(),
            after = dir.join("remove-after").display(),
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Wrap the `but` stand-in in `dir` so that a `merge` or a `move` that
/// succeeds then runs the shell script `run-after` in `dir`, when that
/// file exists. Each other command goes to the stand-in as before.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_after_run(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let inner = dir.join("but-before-run-after");
    fs::rename(&script, &inner).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$4\" in\n  merge|move)\n    '{inner}' \"$@\" || exit\n    [ ! -f '{after}' ] || sh '{after}' ;;\n  *) exec '{inner}' \"$@\" ;;\nesac\n",
            after = dir.join("run-after").display(),
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A stand-in for `open` or `xdg-open` in `dir`. Each run adds a line
/// to `opened.log` with each argument in brackets, such as `[url]`.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_opener(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("opener");
    let log = dir.join("opened.log");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n{{ printf '[%s]' \"$@\"; echo; }} >> '{}'\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// A stand-in for `open` or `xdg-open` in `dir` that writes `stderr`
/// to stderr and exits with `status`.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_opener_exiting(dir: &Path, stderr: &str, status: u8) -> PathBuf {
    stub_opener_running(dir, stderr, "", status)
}

/// [`stub_opener_exiting`] that first starts a child that keeps its
/// stderr for 8 seconds, as `xdg-open` can start a browser.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_opener_leaving_a_child(dir: &Path, stderr: &str) -> PathBuf {
    stub_opener_running(dir, stderr, "sleep 8 &\n", 1)
}

/// [`stub_opener_exiting`] with status 1, after a wait of one second.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_opener_failing_late(dir: &Path, stderr: &str) -> PathBuf {
    stub_opener_running(dir, stderr, "sleep 1\n", 1)
}

/// An opener stand-in in `dir` that writes `stderr` to stderr, runs the
/// shell lines `then`, adds a line to `opened.log` as it ends (see
/// [`opened`]), and exits with `status`.
#[cfg(unix)]
fn stub_opener_running(dir: &Path, stderr: &str, then: &str, status: u8) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("opener");
    let text = dir.join("opener-stderr");
    fs::write(&text, stderr).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat '{}' >&2\n{then}echo ended >> '{}'\nexit {status}\n",
            text.display(),
            dir.join("opened.log").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// The lines of the opener stand-in in `dir`, once `count` lines are
/// there or 5 seconds passed.
#[cfg(unix)]
pub(in crate::cli::browse) fn opened(dir: &Path, count: usize) -> Vec<String> {
    let start = std::time::Instant::now();
    loop {
        let lines: Vec<String> = fs::read_to_string(dir.join("opened.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        if lines.len() >= count || start.elapsed() > std::time::Duration::from_secs(5) {
            return lines;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Wrap the `but` stand-in in `dir` so that `status -f` fails while the
/// file `fail-file-reads` exists in `dir`. Each other command goes to
/// the stand-in as before.
#[cfg(unix)]
pub(in crate::cli::browse) fn stub_failing_file_reads(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("but");
    let inner = dir.join("but-before-file-reads");
    fs::rename(&script, &inner).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ \"$4 $5\" = 'status -f' ] && [ -f '{fail}' ]; then\n  echo 'Error: the workspace is busy' >&2\n  exit 1\nfi\nexec '{inner}' \"$@\"\n",
            fail = dir.join("fail-file-reads").display(),
            inner = inner.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}
